//! Agent + event runtime orchestrator.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::{json, Value};
use tokio::sync::{broadcast, RwLock};
use universal_ai::{AiClient, Message, ToolCall, ToolResult};

use crate::adapter::{SinkRegistry, SinkTarget};
use crate::agent::{Agent, AgentStatus, AgentStore, RunMode};
use crate::agent_tools::AgentToolset;
use crate::audit::AuditLog;
use crate::config::RuntimeConfig;
use crate::control::ControlPlane;
use crate::eval::{Dataset, EvaluationReport, RegressionReport, TestCase, TestCaseStore, TestLab};
use crate::event::{Event, EventBus};
use crate::handler::{Action, ErrorPolicy, Handler, HandlerEngine};
use crate::ide::{
    IdeEvent, Metrics, PermissionManager, RunManager, SharedMetrics, DEFAULT_APPROVAL_TIMEOUT_SECS,
};
use crate::ids::{AgentId, HandlerId, RunId, SessionId};
use crate::lifecycle::{self, PublishContext, PublishValidationReport};
use crate::memory::AgentMemoryStore;
use crate::plugin_host::RuntimePluginHost;
use crate::rtools_adapter::register_rtools_tools;
use crate::run::{AgentRun, RunStatus, RunStepKind};
use crate::scheduler::{Schedule, Scheduler};
use crate::state::StateStore;
use crate::store::{MemoryStore, Store, SETTING_KILL_SWITCH};
use crate::tool::{BuiltinTools, ToolExecutor, ToolRegistry};
use crate::usage_bridge::{RunCost, RunUsage};
use routerai_errors::{ErrorEnvelope, Result, UnifiedError};
use routerai_plugin::{PluginFactory, PluginManifest, PluginRegistry};
use routerai_security::SecurityPolicy;
use routerai_skill::{
    ActivationContext, SkillActivation, SkillLoadLimits, SkillManifest, SkillQuery, SkillRegistry,
};

/// Builder for [`RouterRuntime`].
pub struct RuntimeBuilder {
    config: RuntimeConfig,
    store: Option<Arc<dyn Store>>,
    ai: Option<Arc<AiClient>>,
    plugins: Vec<(PluginManifest, Arc<dyn PluginFactory>)>,
    autostart_plugins: bool,
    security_policy: SecurityPolicy,
    skills: Vec<(SkillManifest, Option<PathBuf>)>,
    skill_roots: Vec<PathBuf>,
    max_concurrent_runs: usize,
    workspace_root: Option<PathBuf>,
    approval_timeout_secs: u64,
    mcp_servers: Vec<routerai_mcp::McpServerConfig>,
    mcp_test_endpoints: std::collections::HashMap<String, String>,
    mcp_unconnected: bool,
}

impl Default for RuntimeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeBuilder {
    /// Start.
    pub fn new() -> Self {
        Self {
            config: RuntimeConfig::default(),
            store: None,
            ai: None,
            plugins: Vec::new(),
            autostart_plugins: false,
            security_policy: SecurityPolicy::default(),
            skills: Vec::new(),
            skill_roots: Vec::new(),
            max_concurrent_runs: crate::ide::DEFAULT_MAX_CONCURRENT_RUNS,
            workspace_root: None,
            approval_timeout_secs: DEFAULT_APPROVAL_TIMEOUT_SECS,
            mcp_servers: Vec::new(),
            mcp_test_endpoints: std::collections::HashMap::new(),
            mcp_unconnected: false,
        }
    }

    /// Config.
    pub fn config(mut self, config: RuntimeConfig) -> Self {
        self.config = config;
        self
    }

    /// Persistence.
    pub fn store(mut self, store: Arc<dyn Store>) -> Self {
        self.store = Some(store);
        self
    }

    /// universal-ai client (optional until Phase B runs).
    pub fn ai(mut self, ai: Arc<AiClient>) -> Self {
        self.ai = Some(ai);
        self
    }

    /// Register a compiled-in plugin. It is validated and permission-checked at
    /// build time; call [`PluginRegistry::start`] or set `autostart_plugins`.
    pub fn plugin(mut self, manifest: PluginManifest, factory: Arc<dyn PluginFactory>) -> Self {
        self.plugins.push((manifest, factory));
        self
    }

    /// Start every registered plugin during build.
    pub fn autostart_plugins(mut self, on: bool) -> Self {
        self.autostart_plugins = on;
        self
    }

    /// Operator security policy applied to plugin permissions.
    pub fn security_policy(mut self, policy: SecurityPolicy) -> Self {
        self.security_policy = policy;
        self
    }

    /// Register a skill manifest (optionally backed by a directory for resources).
    pub fn skill(mut self, manifest: SkillManifest, dir: Option<PathBuf>) -> Self {
        self.skills.push((manifest, dir));
        self
    }

    /// Discover `skill.toml` files under `root` during build.
    pub fn discover_skills(mut self, root: impl Into<PathBuf>) -> Self {
        self.skill_roots.push(root.into());
        self
    }

    /// Maximum number of IDE agent runs executing concurrently (clamped to at least 1).
    pub fn max_concurrent_runs(mut self, max: usize) -> Self {
        self.max_concurrent_runs = max.max(1);
        self
    }

    /// Default workspace root for tool calls when a session is not attached to
    /// a project (the IDE coding tools resolve relative paths against it).
    pub fn workspace_root(mut self, root: Option<PathBuf>) -> Self {
        self.workspace_root = root;
        self
    }

    /// Configure one external MCP server (Streamable HTTP). Servers are
    /// connected during [`RuntimeBuilder::build`] under the runtime security
    /// policy; discovered tools (`mcp.<server>.<tool>`) join the same tool
    /// registry and permission pipeline as builtin tools. Connection failures
    /// never abort startup: inspect [`RouterRuntime::mcp_statuses`].
    pub fn mcp_server(mut self, config: routerai_mcp::McpServerConfig) -> Self {
        self.mcp_servers.push(config);
        self
    }

    /// Configure several external MCP servers.
    pub fn mcp_servers(
        mut self,
        configs: impl IntoIterator<Item = routerai_mcp::McpServerConfig>,
    ) -> Self {
        self.mcp_servers.extend(configs);
        self
    }

    /// Test hook: record configured MCP servers without connecting them; the
    /// runtime reports them as `"not connected"` / `"disabled"` in
    /// [`RouterRuntime::mcp_statuses`] and performs no network I/O. Not part
    /// of the public API.
    #[doc(hidden)]
    pub fn mcp_servers_without_connecting_for_test(
        mut self,
        configs: impl IntoIterator<Item = routerai_mcp::McpServerConfig>,
    ) -> Self {
        self.mcp_unconnected = true;
        self.mcp_servers.extend(configs);
        self
    }

    /// Test hook: route HTTP for the MCP server `id` to `endpoint` during
    /// [`RuntimeBuilder::build`] while the configured URL is still validated
    /// by the security policy before any request. Not part of the public API.
    #[doc(hidden)]
    pub fn mcp_test_endpoint(mut self, id: impl Into<String>, endpoint: impl Into<String>) -> Self {
        self.mcp_test_endpoints.insert(id.into(), endpoint.into());
        self
    }

    /// How long an approval request may wait for an operator decision before
    /// it expires (clamped to at least 1 second).
    pub fn approval_timeout_secs(mut self, secs: u64) -> Self {
        self.approval_timeout_secs = secs.max(1);
        self
    }

    /// Build runtime (registers builtin tools, plugins and skills).
    pub async fn build(self) -> Result<RouterRuntime> {
        let store = self
            .store
            .unwrap_or_else(|| Arc::new(MemoryStore::new()) as Arc<dyn Store>);
        let bus = EventBus::new(self.config.event_capacity);
        let (ide_events, _) = broadcast::channel(1024);
        // Phase 6: MCP adapter. The registry always exists (even with zero
        // servers) so servers can be added/removed at runtime through the
        // API; configured servers are connected here under the runtime
        // security policy.
        let security_policy = self.security_policy;
        let configured_mcp_servers = self.mcp_servers.clone();
        let mcp_registry = routerai_mcp::McpRegistry::new(security_policy.clone())
            .with_servers(self.mcp_servers);
        for (id, endpoint) in &self.mcp_test_endpoints {
            mcp_registry.set_test_endpoint(id, endpoint.clone()).await;
        }
        if !(self.mcp_unconnected && self.mcp_test_endpoints.is_empty()) {
            mcp_registry.connect_all().await;
        }
        let mcp = Some(Arc::new(mcp_registry));
        let handlers = HandlerEngine::new();
        let agents = AgentStore::new();
        let scheduler = Scheduler::new();
        let registry = ToolRegistry::new();
        BuiltinTools::register_all(&registry).await?;
        // Phase 4: register the rtools coding-tool catalogue (fs, git, exec,
        // terminal, code, format, lint). Each tool declares its permission.
        let rtools_registered = register_rtools_tools(&registry).await?;
        tracing::debug!(rtools_registered, "registered rtools tools");
        let sinks = SinkRegistry::new();
        let cancelled = Arc::new(RwLock::new(HashSet::<String>::new()));
        let kill_switch = Arc::new(AtomicBool::new(self.config.kill_switch));

        let plugin_host = Arc::new(RuntimePluginHost::new(
            bus.clone(),
            Arc::clone(&store),
            sinks.clone(),
            self.config.persist_events,
        ));
        let plugins = Arc::new(PluginRegistry::new(security_policy, plugin_host));
        for (manifest, factory) in self.plugins {
            plugins.register(manifest, factory).await?;
        }
        if self.autostart_plugins {
            for plugin in plugins.list().await {
                plugins.start(&plugin.manifest.id).await?;
            }
        }
        let mut tools = ToolExecutor::new(registry).with_plugins(Arc::clone(&plugins));
        // Phase 6: when MCP servers are configured, the runtime-wide executor
        // carries the registry so REST, agents and the IDE run loop all see the
        // same `mcp.*` tools through one permission-checked path.
        if let Some(registry) = &mcp {
            tools = tools.with_mcp(Arc::clone(registry));
        }

        let skills = Arc::new(SkillRegistry::new());
        for (manifest, dir) in self.skills {
            skills.register(manifest, dir).await?;
        }
        if !self.skill_roots.is_empty() {
            let discovered =
                routerai_skill::discover(&routerai_skill::DiscoveryConfig::new(self.skill_roots))
                    .await?;
            skills.register_discovered(discovered).await?;
        }

        let audit = AuditLog::new(2000).with_store(Arc::clone(&store));
        let permissions = PermissionManager::new(
            Arc::clone(&store),
            ide_events.clone(),
            audit.clone(),
            Duration::from_secs(self.approval_timeout_secs.max(1)),
        );
        let metrics: SharedMetrics = Arc::new(Metrics::new());
        #[cfg(feature = "sqlite")]
        {
            let busy_metrics = Arc::clone(&metrics);
            crate::store::sqlite::set_busy_retry_hook(move || {
                busy_metrics.record_storage_busy_retry();
            });
        }
        let rt = RouterRuntime {
            config: self.config,
            store: Arc::clone(&store),
            bus,
            ide_events,
            handlers,
            agents,
            scheduler,
            tools,
            ai: self.ai,
            cancelled,
            kill_switch,
            tests: TestCaseStore::new(),
            state: StateStore::with_store(Arc::clone(&store) as Arc<dyn Store>),
            memory: AgentMemoryStore::with_store(Arc::clone(&store) as Arc<dyn Store>),
            audit,
            sinks,
            plugins,
            skills,
            runs: RunManager::with_max_concurrent(self.max_concurrent_runs),
            workspace_root: self.workspace_root,
            permissions,
            metrics,
            mcp: mcp.clone(),
            ide_mcp: mcp,
            mcp_configured: configured_mcp_servers,
        };
        rt.hydrate_from_store().await?;
        Ok(rt)
    }
}

/// Central RouterAi runtime.
#[derive(Clone)]
pub struct RouterRuntime {
    config: RuntimeConfig,
    store: Arc<dyn Store>,
    bus: EventBus,
    ide_events: broadcast::Sender<IdeEvent>,
    handlers: HandlerEngine,
    agents: AgentStore,
    scheduler: Scheduler,
    tools: ToolExecutor,
    ai: Option<Arc<AiClient>>,
    cancelled: Arc<RwLock<HashSet<String>>>,
    kill_switch: Arc<AtomicBool>,
    tests: TestCaseStore,
    state: StateStore,
    memory: AgentMemoryStore,
    audit: AuditLog,
    sinks: SinkRegistry,
    plugins: Arc<PluginRegistry>,
    skills: Arc<SkillRegistry>,
    runs: RunManager,
    workspace_root: Option<PathBuf>,
    permissions: PermissionManager,
    metrics: SharedMetrics,
    mcp: Option<Arc<routerai_mcp::McpRegistry>>,
    /// Same registry as `mcp`, handed to the IDE run loop so the default agent
    /// is offered `mcp.*` tools and calls are executed through the universal
    /// `ToolExecutor` path (permission intersection + approval gate).
    ide_mcp: Option<Arc<routerai_mcp::McpRegistry>>,
    /// Servers passed to the builder, kept so [`RouterRuntime::mcp_statuses`]
    /// can still report configured-but-unconnected servers.
    mcp_configured: Vec<routerai_mcp::McpServerConfig>,
}

impl RouterRuntime {
    /// Builder.
    pub fn builder() -> RuntimeBuilder {
        RuntimeBuilder::new()
    }

    /// Kill switch (Arc-safe). Prefer [`Self::set_kill_switch_persisted`] from control plane.
    pub fn set_kill_switch(&self, on: bool) {
        self.kill_switch.store(on, Ordering::SeqCst);
    }

    /// Persist kill switch and update in-memory flag.
    pub async fn set_kill_switch_persisted(&self, on: bool) -> Result<()> {
        self.store
            .set_setting(SETTING_KILL_SWITCH, if on { "true" } else { "false" })
            .await?;
        self.set_kill_switch(on);
        Ok(())
    }

    /// Is kill switch on?
    pub fn kill_switch(&self) -> bool {
        self.kill_switch.load(Ordering::SeqCst)
    }

    /// Event bus.
    pub fn events(&self) -> &EventBus {
        &self.bus
    }

    /// Subscribe to live IDE events (`IdeEvent` broadcasts) for SSE streams.
    ///
    /// The broadcast is a wake-up hint only: receivers must still replay from
    /// the durable store by cursor, and handle `RecvError::Lagged` by reloading
    /// from the store rather than skipping events.
    pub fn subscribe_ide_events(&self) -> broadcast::Receiver<IdeEvent> {
        self.ide_events.subscribe()
    }

    /// Persist a new IDE event (assigning its `seq`/`session_seq` atomically in
    /// the store) and wake live SSE subscribers.
    ///
    /// The event envelope must carry a `session_id` or a `run_id`. When a
    /// `session_id` is supplied it must reference an existing session.
    pub async fn emit_ide_event(
        &self,
        event_type: &str,
        session_id: Option<SessionId>,
        run_id: Option<RunId>,
        payload: Value,
    ) -> Result<IdeEvent> {
        let mut event = IdeEvent::new(event_type, session_id, run_id, payload)?;
        self.store.append_ide_event(&mut event).await?;
        // No live subscribers is the normal case (e.g. during startup recovery).
        let _ = self.ide_events.send(event.clone());
        Ok(event)
    }

    /// Handlers.
    pub fn handlers(&self) -> &HandlerEngine {
        &self.handlers
    }

    /// Agents.
    pub fn agents(&self) -> &AgentStore {
        &self.agents
    }

    /// Tools.
    pub fn tools(&self) -> &ToolExecutor {
        &self.tools
    }

    /// Scheduler.
    pub fn scheduler(&self) -> &Scheduler {
        &self.scheduler
    }

    /// Store.
    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    /// Test case store.
    pub fn tests(&self) -> &TestCaseStore {
        &self.tests
    }

    /// Agent state store.
    pub fn state(&self) -> &StateStore {
        &self.state
    }

    /// Agent memory store.
    pub fn memory(&self) -> &AgentMemoryStore {
        &self.memory
    }

    /// Audit log.
    pub fn audit(&self) -> &AuditLog {
        &self.audit
    }

    /// Default workspace root for tool calls when a session has no project.
    pub fn workspace_root(&self) -> Option<&PathBuf> {
        self.workspace_root.as_ref()
    }

    /// Operator approval manager for gated tool calls.
    pub fn permission_manager(&self) -> &PermissionManager {
        &self.permissions
    }

    /// Outbound sink registry (webhook targets, etc.).
    pub fn sinks(&self) -> &SinkRegistry {
        &self.sinks
    }

    /// Plugin registry.
    pub fn plugins(&self) -> &Arc<PluginRegistry> {
        &self.plugins
    }

    /// Skill registry.
    pub fn skills(&self) -> &Arc<SkillRegistry> {
        &self.skills
    }

    /// IDE run manager (background streaming agent runs).
    pub fn runs(&self) -> &RunManager {
        &self.runs
    }

    /// In-process runtime metrics (shared handle).
    pub fn metrics(&self) -> &SharedMetrics {
        &self.metrics
    }

    /// Check that `dir` exists (creating it if needed) and is writable by
    /// creating and removing a small probe file. Returns the free space in
    /// bytes when the platform can report it.
    pub async fn probe_disk(dir: &std::path::Path) -> Result<u64> {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| UnifiedError::storage(format!("data dir {}: {e}", dir.display())))?;
        let probe = dir.join(format!(".health-{}", uuid::Uuid::new_v4()));
        tokio::fs::write(&probe, b"ok")
            .await
            .map_err(|e| UnifiedError::storage(format!("data dir not writable: {e}")))?;
        let _ = tokio::fs::remove_file(&probe).await;
        Ok(free_space_bytes(dir).unwrap_or(0))
    }

    /// Check every IDE subsystem for `GET /api/v1/health`.
    ///
    /// The database check runs `PRAGMA quick_check` (and rejects a schema that
    /// is newer than this binary), the migration check compares the stored
    /// schema version with [`SCHEMA_VERSION`], and the disk check verifies the
    /// data directory is writable. Any failure makes the whole report
    /// unhealthy (`ok: false`).
    pub async fn deep_health(&self, store: &dyn Store, dir: &std::path::Path) -> HealthReport {
        let now = Utc::now();
        let mut report = HealthReport {
            ok: false,
            database: DatabaseCheck {
                ok: false,
                schema_version: 0,
                detail: String::new(),
            },
            migrations: MigrationCheck {
                ok: false,
                schema_version: 0,
                latest_supported: 0,
                detail: String::new(),
            },
            ai_client: AiClientCheck {
                ok: false,
                configured_providers: 0,
                detail: String::new(),
            },
            disk: DiskCheck {
                ok: false,
                path: dir.display().to_string(),
                free_bytes: 0,
                detail: String::new(),
            },
            kill_switch: self.kill_switch(),
            metrics: self.metrics_snapshot(),
            checked_at: now,
        };

        match store.schema_version().await {
            Ok(version) => {
                report.database.schema_version = version;
                report.migrations.schema_version = version;
                report.migrations.latest_supported = crate::store::SCHEMA_VERSION;
                if version > crate::store::SCHEMA_VERSION {
                    report.database.detail =
                        format!("schema version {version} is newer than supported");
                    report.migrations.detail = report.database.detail.clone();
                } else {
                    report.migrations.ok = true;
                    report.migrations.detail = "schema version is supported".to_string();
                    report.database.ok = true;
                    report.database.detail = "ok".to_string();
                }
            }
            Err(err) => {
                report.database.detail = err.to_string();
                report.migrations.detail = "cannot read schema version".to_string();
            }
        }

        if report.database.ok {
            #[cfg(feature = "sqlite")]
            if let Some(sqlite) = store_as_sqlite(store) {
                if let Err(err) = sqlite.verify_integrity().await {
                    report.database.ok = false;
                    report.database.detail = err.to_string();
                }
            }
        }

        report.ai_client.configured_providers = self
            .ai()
            .map(|client| client.provider_summaries().len())
            .unwrap_or(0);
        report.ai_client.ok = self.ai().is_some();
        report.ai_client.detail = if report.ai_client.ok {
            format!(
                "{} provider(s) configured",
                report.ai_client.configured_providers
            )
        } else {
            "no AI client configured".to_string()
        };

        match Self::probe_disk(dir).await {
            Ok(free_bytes) => {
                report.disk.ok = true;
                report.disk.free_bytes = free_bytes;
                report.disk.detail = "ok".to_string();
            }
            Err(err) => {
                report.disk.detail = err.to_string();
            }
        }

        report.ok = report.database.ok
            && report.migrations.ok
            && report.ai_client.ok
            && report.disk.ok
            && !report.kill_switch;
        report
    }

    /// Point-in-time metrics snapshot including active run/session gauges.
    pub fn metrics_snapshot(&self) -> crate::ide::MetricsSnapshot {
        self.metrics.snapshot(
            self.runs.active_run_count() as u64,
            self.runs.active_session_count() as u64,
        )
    }

    /// Select and activate a skill for this agent + run input.
    ///
    /// Returns the activation (if any) and human-readable selection notes for the
    /// trace. An explicitly declared skill that fails to activate is an error; an
    /// auto-selected candidate that lacks permissions/tools is skipped with a note.
    pub async fn plan_skill(
        &self,
        agent: &Agent,
        input: &Value,
    ) -> Result<(Option<SkillActivation>, Vec<String>)> {
        let mut notes = Vec::new();
        if agent.skills.is_empty() && !agent.auto_select_skill {
            return Ok((None, notes));
        }

        let context = ActivationContext {
            agent_tools: &agent.tools,
            agent_permissions: &agent.permissions,
        };
        let limits = SkillLoadLimits::default();

        if !agent.auto_select_skill {
            let id = agent.skills[0].clone();
            let activation = self.skills.activate(&id, context, &limits).await?;
            return Ok((Some(activation), notes));
        }

        let text = extract_user_message(input);
        let mut query = SkillQuery::new(text);
        query.available_tools = agent.tools.clone();
        query.limit = 8;
        let results = self.skills.search(&query).await;
        let allowed: Option<HashSet<&str>> = if agent.skills.is_empty() {
            None
        } else {
            Some(agent.skills.iter().map(String::as_str).collect())
        };

        for candidate in results {
            let id = candidate.skill.manifest.id.clone();
            if let Some(allowed) = &allowed {
                if !allowed.contains(id.as_str()) {
                    continue;
                }
            }
            match self.skills.activate(&id, context, &limits).await {
                Ok(activation) => {
                    notes.push(format!("skill `{id}` selected (score {})", candidate.score));
                    return Ok((Some(activation), notes));
                }
                Err(err) => {
                    notes.push(format!("skill `{id}` skipped: {}", err.message));
                }
            }
        }
        notes.push("no skill matched this run".into());
        Ok((None, notes))
    }

    /// Control plane facade.
    pub fn control(&self) -> ControlPlane<'_> {
        ControlPlane::new(self)
    }

    /// Optional AI client.
    pub fn ai(&self) -> Option<&AiClient> {
        self.ai.as_deref()
    }

    /// Load durable state from the backing store into hot registries.
    pub async fn hydrate_from_store(&self) -> Result<()> {
        if let Some(v) = self.store.get_setting(SETTING_KILL_SWITCH).await? {
            self.set_kill_switch(v == "true" || v == "1");
        }

        let agents = self.store.list_agents().await?;
        for agent in agents {
            self.agents.upsert(agent).await?;
        }

        let handlers = self.store.list_handlers().await?;
        for handler in handlers {
            self.handlers.upsert(handler).await?;
        }

        let schedules = self.store.list_schedules().await?;
        for schedule in schedules {
            self.scheduler.upsert(schedule).await?;
        }

        let targets = self.store.list_sink_targets().await?;
        for target in targets {
            self.sinks.upsert_target(target).await;
        }

        let cases = self.store.list_test_cases().await?;
        for case in cases {
            self.tests.upsert_case(case).await?;
        }

        let datasets = self.store.list_datasets().await?;
        for ds in datasets {
            self.tests.upsert_dataset(ds).await?;
        }

        // Long-lived agent state and memory (Phase 6): reload persisted
        // documents into the write-through hot caches.
        self.state.hydrate().await?;
        self.memory.hydrate().await?;

        // Phase 6: persisted enable/disable flags for plugins and skills.
        self.hydrate_plugin_flags().await?;
        self.hydrate_skill_flags().await?;
        self.runs.attach_mcp(self.ide_mcp.clone());

        // Store returns newest-first; seed oldest→newest within capacity.
        let mut audit = self.store.list_audit(2000).await?;
        audit.reverse();
        self.audit.seed(audit).await;

        if self.config.persist_events {
            let events = self.store.list_events(self.config.event_capacity).await?;
            self.bus.seed_history(events).await;
        }

        // Requests left pending by a previous process can never be decided
        // any more: expire the overdue ones so the approval inbox is truthful.
        match self.permissions.expire_stale().await {
            Ok(n) if n > 0 => tracing::info!(expired = n, "expired stale permission requests"),
            Ok(_) => {}
            Err(err) => tracing::warn!(error = %err, "failed to expire stale permission requests"),
        }

        // Incomplete runs cannot resume — mark failed so the console stays truthful.
        // Query every non-terminal run (not only the newest page) so a run that
        // was interrupted long ago is never left stuck in `running`.
        let runs = self.store.list_active_runs(usize::MAX).await?;
        for mut run in runs {
            if matches!(
                run.status,
                RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
            ) {
                run.fail("interrupted by process restart");
                self.store.save_run(&run).await?;
                // Attach the session only when it still exists (runs may outlive
                // their session or be seeded without one in tests/imports).
                let session_id = match run.input.get("session_id").and_then(Value::as_str) {
                    Some(raw) => {
                        let sid = SessionId::from_string(raw.to_string());
                        if self.store.get_session(&sid).await?.is_some() {
                            Some(sid)
                        } else {
                            None
                        }
                    }
                    None => None,
                };
                let error = UnifiedError::internal("interrupted by process restart");
                let envelope = ErrorEnvelope::from(&error);
                self.emit_ide_event(
                    "run.failed",
                    session_id,
                    Some(run.id.clone()),
                    json!({ "status": "failed", "error": envelope }),
                )
                .await?;
            }
        }

        Ok(())
    }

    /// Setting key holding the persisted enabled flag of a plugin.
    pub fn plugin_enabled_key(id: &str) -> String {
        format!("plugin:{id}:enabled")
    }

    /// Setting key holding the persisted enabled flag of a skill.
    pub fn skill_enabled_key(id: &str) -> String {
        format!("skill:{id}:enabled")
    }

    /// Apply persisted plugin flags. A plugin whose flag is explicitly `false`
    /// is stopped (even when it was autostarted); every other registered
    /// plugin gets the flag `true` written so the state survives a plugin
    /// that is added later.
    async fn hydrate_plugin_flags(&self) -> Result<()> {
        for plugin in self.plugins.list().await {
            let id = plugin.manifest.id.clone();
            let key = Self::plugin_enabled_key(&id);
            match self.store.get_setting(&key).await? {
                Some(raw) if raw == "false" || raw == "0" => {
                    if let Err(err) = self.plugins.stop(&id).await {
                        tracing::warn!(plugin = %id, error = %err, "failed to stop disabled plugin");
                    }
                }
                Some(_) => {}
                None => {
                    let enabled = plugin.state == routerai_plugin::PluginState::Started;
                    self.store
                        .set_setting(&key, if enabled { "true" } else { "false" })
                        .await?;
                }
            }
        }
        Ok(())
    }

    /// Apply persisted skill enable/disable flags.
    async fn hydrate_skill_flags(&self) -> Result<()> {
        for entry in self.skills.list().await {
            let id = entry.manifest.id.clone();
            let key = Self::skill_enabled_key(&id);
            match self.store.get_setting(&key).await? {
                Some(raw) if raw == "false" || raw == "0" => {
                    if let Err(err) = self.skills.set_enabled(&id, false).await {
                        tracing::warn!(skill = %id, error = %err, "failed to disable skill");
                    }
                }
                Some(_) => {}
                None => {
                    self.store
                        .set_setting(&key, if entry.enabled { "true" } else { "false" })
                        .await?;
                }
            }
        }
        Ok(())
    }

    /// Whether a plugin exists and is currently started (tool contributions
    /// visible).
    pub async fn plugin_enabled(&self, id: &str) -> Option<bool> {
        let plugin = self.plugins.get(id).await?;
        Some(plugin.state == routerai_plugin::PluginState::Started)
    }

    /// Enable (start) or disable (stop) a plugin and persist the choice.
    ///
    /// Disabling stops the plugin; its contributed tools disappear from
    /// [`Self::tools`] immediately. Starting a plugin runs its load/start
    /// hooks (and required dependencies). Errors from the plugin lifecycle are
    /// returned unchanged and the persisted flag is not changed.
    pub async fn set_plugin_enabled(&self, id: &str, enabled: bool) -> Result<bool> {
        if enabled {
            self.plugins.start(id).await?;
        } else {
            self.plugins.stop(id).await?;
        }
        self.store
            .set_setting(
                &Self::plugin_enabled_key(id),
                if enabled { "true" } else { "false" },
            )
            .await?;
        Ok(enabled)
    }

    /// Whether a skill exists and is currently enabled.
    pub async fn skill_enabled(&self, id: &str) -> Option<bool> {
        let entry = self
            .skills
            .list()
            .await
            .into_iter()
            .find(|entry| entry.manifest.id == id)?;
        Some(entry.enabled)
    }

    /// Enable or disable a skill and persist the choice. Disabled skills are
    /// not selected by the automatic skill router and are rejected when an
    /// agent explicitly activates them.
    pub async fn set_skill_enabled(&self, id: &str, enabled: bool) -> Result<bool> {
        self.skills.set_enabled(id, enabled).await?;
        self.store
            .set_setting(
                &Self::skill_enabled_key(id),
                if enabled { "true" } else { "false" },
            )
            .await?;
        Ok(enabled)
    }

    /// MCP adapter registry. Always present: servers can be added, removed
    /// and reconnected at runtime; without configured servers it simply
    /// contributes no tools.
    pub fn mcp(&self) -> Option<&Arc<routerai_mcp::McpRegistry>> {
        self.mcp.as_ref()
    }

    /// Connection status of every configured MCP server.
    pub async fn mcp_statuses(&self) -> Vec<routerai_mcp::McpServerStatus> {
        match &self.mcp {
            Some(mcp) => mcp.statuses().await,
            None => routerai_mcp::McpRegistry::unconnected_statuses(&self.mcp_configured),
        }
    }

    /// Re-scan the skill directory `root` and register every discovered
    /// skill that is not registered yet (used after installing a skill from
    /// the catalog). Returns the number of newly registered skills.
    pub async fn reload_skills(&self, root: &std::path::Path) -> Result<usize> {
        if !root.is_dir() {
            return Ok(0);
        }
        let discovered =
            routerai_skill::discover(&routerai_skill::DiscoveryConfig::new([root.to_path_buf()]))
                .await?;
        let mut added = 0;
        for skill in discovered {
            if self.skills.get(&skill.manifest.id).await.is_some() {
                continue;
            }
            self.skills.register(skill.manifest, Some(skill.dir)).await?;
            added += 1;
        }
        if added > 0 {
            self.hydrate_skill_flags().await?;
        }
        Ok(added)
    }

    /// Remove a skill from the registry (and forget its persisted enabled
    /// flag). Refuses while another skill depends on it.
    pub async fn remove_skill(&self, id: &str) -> Result<()> {
        self.skills.remove(id).await?;
        Ok(())
    }

    /// Tool ids contributed by currently started plugins (not part of the
    /// static registry).
    pub async fn plugin_tool_ids(&self) -> Vec<String> {
        let static_ids: std::collections::HashSet<String> = self
            .tools
            .registry()
            .list()
            .await
            .into_iter()
            .map(|def| def.id)
            .collect();
        let mut ids: Vec<String> = self
            .plugins
            .tools()
            .await
            .into_iter()
            .map(|(_, tool)| tool.id)
            .filter(|id| !static_ids.contains(id))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Validate agent for publish.
    pub async fn validate_publish(&self, id: &AgentId) -> Result<PublishValidationReport> {
        let agent = self
            .agents
            .get(id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("agent {id}")))?;
        let cases = self.tests.list_cases(Some(id)).await;
        let doctor = self.doctor().await;
        lifecycle::validate_publish(
            &agent,
            PublishContext {
                tool_registry: self.tools.registry(),
                ai_configured: self.ai.is_some(),
                kill_switch: self.kill_switch(),
                runtime_ok: doctor.runtime_ok,
                regression_passed: agent.last_regression_passed,
                test_case_count: cases.len(),
            },
        )
        .await
    }

    /// Upsert agent + persist.
    pub async fn upsert_agent(&self, agent: Agent) -> Result<Agent> {
        let agent = self.agents.upsert(agent).await?;
        self.store.save_agent(&agent).await?;
        Ok(agent)
    }

    /// Delete agent version.
    pub async fn delete_agent(&self, id: &AgentId) -> Result<()> {
        self.agents.remove(id).await?;
        self.store.delete_agent(id).await?;
        Ok(())
    }

    /// Publish agent (Draft → Published).
    pub async fn publish_agent(&self, id: &AgentId) -> Result<Agent> {
        let agent = self
            .agents
            .get(id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("agent {id}")))?;
        let published = agent.publish();
        self.upsert_agent(published).await
    }

    /// Create a new draft revision from a published (or any) agent.
    pub async fn revise_agent(&self, id: &AgentId) -> Result<Agent> {
        let agent = self
            .agents
            .get(id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("agent {id}")))?;
        let draft = agent.revise();
        self.upsert_agent(draft).await
    }

    /// Upsert handler + persist.
    pub async fn upsert_handler(&self, handler: Handler) -> Result<()> {
        self.handlers.upsert(handler.clone()).await?;
        self.store.save_handler(&handler).await?;
        Ok(())
    }

    /// Delete handler.
    pub async fn delete_handler(&self, id: &HandlerId) -> Result<()> {
        self.handlers.remove(id).await?;
        self.store.delete_handler(id).await?;
        Ok(())
    }

    /// Upsert schedule + persist.
    pub async fn upsert_schedule(&self, schedule: Schedule) -> Result<()> {
        self.scheduler.upsert(schedule.clone()).await?;
        self.store.save_schedule(&schedule).await?;
        Ok(())
    }

    /// Upsert webhook sink target + persist.
    pub async fn upsert_sink_target(&self, target: SinkTarget) -> Result<SinkTarget> {
        let target = self.sinks.upsert_target(target).await;
        self.store.save_sink_target(&target).await?;
        Ok(target)
    }

    /// Delete webhook sink target.
    pub async fn delete_sink_target(&self, id: &str) -> Result<()> {
        if !self.sinks.remove_target(id).await {
            return Err(UnifiedError::not_found(format!("sink target {id}")));
        }
        self.store.delete_sink_target(id).await?;
        Ok(())
    }

    /// Upsert test case + persist.
    pub async fn upsert_test_case(&self, case: TestCase) -> Result<TestCase> {
        let case = self.tests.upsert_case(case).await?;
        self.store.save_test_case(&case).await?;
        Ok(case)
    }

    /// Delete test case.
    pub async fn delete_test_case(&self, id: &str) -> Result<()> {
        self.tests.remove_case(id).await?;
        self.store.delete_test_case(id).await?;
        Ok(())
    }

    /// Upsert dataset + persist.
    pub async fn upsert_dataset(&self, dataset: Dataset) -> Result<Dataset> {
        let dataset = self.tests.upsert_dataset(dataset).await?;
        self.store.save_dataset(&dataset).await?;
        Ok(dataset)
    }

    /// Emit event, persist, fan-out sinks, dispatch handlers.
    pub async fn emit(&self, event: Event) -> Result<Vec<AgentRun>> {
        let event = self.bus.emit(event).await?;
        if self.config.persist_events {
            self.store.save_event(&event).await?;
        }

        // Best-effort outbound adapters (webhook sink, …).
        self.sinks.deliver_all(&event).await;

        let matched = self.handlers.match_event(&event).await;
        let mut runs = Vec::new();
        for m in matched {
            match self.dispatch_handler(&m.handler, &m.event).await {
                Ok(mut produced) => runs.append(&mut produced),
                Err(err) => {
                    tracing::warn!(
                        handler = %m.handler.id,
                        error = %err,
                        "handler dispatch failed"
                    );
                    if matches!(m.handler.error_policy, ErrorPolicy::EmitFailedEvent) {
                        let fail = Event::new(
                            "handler.failed",
                            "routerai",
                            json!({
                                "handler_id": m.handler.id.to_string(),
                                "error": err.to_string(),
                            }),
                        )
                        .cause_of(&m.event);
                        let _ = self.emit_bus_only(fail).await;
                    }
                    if matches!(m.handler.error_policy, ErrorPolicy::FailFast) {
                        return Err(err);
                    }
                }
            }
        }
        Ok(runs)
    }

    /// Emit to bus (+ sinks) without re-entering handler dispatch (avoids loops).
    pub(crate) async fn emit_bus_only(&self, event: Event) -> Result<Event> {
        let event = self.bus.emit(event).await?;
        if self.config.persist_events {
            self.store.save_event(&event).await?;
        }
        self.sinks.deliver_all(&event).await;
        Ok(event)
    }

    async fn dispatch_handler(&self, handler: &Handler, event: &Event) -> Result<Vec<AgentRun>> {
        let mut runs = Vec::new();
        for action in &handler.actions {
            match action {
                Action::AgentRun { agent_id } => {
                    let run = self
                        .start_run_with_mode(
                            agent_id,
                            event.payload.clone(),
                            Some(event.id.clone()),
                            RunMode::Automated,
                        )
                        .await?;
                    runs.push(run);
                }
                Action::EventEmit {
                    event_type,
                    payload,
                    source,
                } => {
                    let child = Event::new(
                        event_type.clone(),
                        source.clone(),
                        payload.clone().unwrap_or_else(|| event.payload.clone()),
                    )
                    .cause_of(event);
                    // Avoid infinite re-entry loops: emit to bus/store only, do not re-dispatch.
                    let child = self.bus.emit(child).await?;
                    if self.config.persist_events {
                        self.store.save_event(&child).await?;
                    }
                }
                Action::ToolCall { tool_id, input } => {
                    let _ = self.tools.execute(tool_id, input.clone(), &[]).await?;
                }
            }
        }
        Ok(runs)
    }

    /// Start and execute an agent run (automated gate).
    pub async fn start_run(
        &self,
        agent_id: &AgentId,
        input: Value,
        event_id: Option<crate::ids::EventId>,
    ) -> Result<AgentRun> {
        self.start_run_with_mode(agent_id, input, event_id, RunMode::Automated)
            .await
    }

    /// Start run with explicit mode (playground / test lab use Interactive).
    pub async fn start_run_with_mode(
        &self,
        agent_id: &AgentId,
        input: Value,
        event_id: Option<crate::ids::EventId>,
        mode: RunMode,
    ) -> Result<AgentRun> {
        if self.kill_switch() {
            return Err(UnifiedError::forbidden("kill switch enabled"));
        }

        let agent = self
            .agents
            .get(agent_id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("agent {agent_id}")))?;
        agent.ensure_runnable_mode(mode)?;

        let mut run = AgentRun::new(agent.id.clone(), input, event_id);
        run.status = RunStatus::Running;
        run.push_step(RunStepKind::Event, format!("run started ({mode:?})"));
        self.store.save_run(&run).await?;

        let result = self.execute_agent(&agent, &mut run).await;
        match result {
            Ok(()) => {}
            Err(ref err) if err.is_cancelled() => {
                run.cancel();
                run.push_step(RunStepKind::Error, "cancelled");
            }
            Err(ref err) if err.is_timeout() => {
                run.fail(err.to_string());
                run.status = RunStatus::TimedOut;
                run.push_step(RunStepKind::Error, "run exceeded max_runtime_seconds");
            }
            Err(err) => {
                run.fail(err.to_string());
                run.push_step(RunStepKind::Error, err.to_string());
            }
        }

        self.store.save_run(&run).await?;

        let done_type = if run.status == RunStatus::Completed {
            "agent.completed"
        } else {
            "agent.failed"
        };
        let mut done = Event::new(
            done_type,
            "routerai",
            json!({
                "run_id": run.id.to_string(),
                "agent_id": run.agent_id.to_string(),
                "status": run.status,
                "cost": run.cost.to_string(),
                "mode": mode,
                "output": run.output,
            }),
        );
        if let Some(ref eid) = run.event_id {
            done.causation_id = Some(eid.to_string());
            if let Some(parent) = self.bus.get(eid).await {
                done.correlation_id = parent
                    .correlation_id
                    .clone()
                    .or_else(|| Some(parent.id.to_string()));
                if let Some(reply) = parent.metadata.extra.get("reply_to") {
                    done.metadata.extra.insert("reply_to".into(), reply.clone());
                }
            } else {
                done.correlation_id = Some(eid.to_string());
            }
        }
        let _ = self.emit_bus_only(done).await;

        Ok(run)
    }

    /// Playground turn: interactive run with conversation message.
    pub async fn playground_message(
        &self,
        agent_id: &AgentId,
        message: impl Into<String>,
        context: Option<Value>,
    ) -> Result<AgentRun> {
        let mut input = context.unwrap_or_else(|| json!({}));
        if let Some(obj) = input.as_object_mut() {
            obj.insert("message".into(), Value::String(message.into()));
            obj.insert("playground".into(), Value::Bool(true));
        } else {
            input = json!({ "message": message.into(), "playground": true });
        }
        self.start_run_with_mode(agent_id, input, None, RunMode::Interactive)
            .await
    }

    /// Agent loop: model turn → tool calls (policy-checked) → tool results → next turn,
    /// until the model answers without tool calls or a limit is hit.
    async fn execute_agent(&self, agent: &Agent, run: &mut AgentRun) -> Result<()> {
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_secs(agent.limits.max_runtime_seconds.max(1));
        let max_steps = agent.limits.max_steps.max(1);

        // Run input is untrusted (webhooks, events): it may not invoke tools directly.
        if run.input.get("tools").is_some() {
            run.push_step(
                RunStepKind::Observe,
                "input.tools ignored — tools are invoked only by the model under agent policy",
            );
        }

        let message = extract_user_message(&run.input);

        // Skills are resolved before model access so an explicitly configured
        // skill that cannot be activated fails the run instead of silently
        // running without it.
        let (activation, skill_notes) = self.plan_skill(agent, &run.input).await?;
        for note in skill_notes {
            run.push_step(RunStepKind::Observe, note);
        }
        let mut effective_agent = agent.clone();
        let mut system_prompt = agent.instructions.clone();
        if let Some(activation) = activation {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(&activation.prompt);
            effective_agent.tools = activation.tools.clone();
            run.push_step(
                RunStepKind::Observe,
                format!(
                    "skill `{}` activated (chain: {}; tools: {})",
                    activation.skill_id,
                    activation.chain.join(" -> "),
                    if effective_agent.tools.is_empty() {
                        "none".to_string()
                    } else {
                        effective_agent.tools.join(", ")
                    }
                ),
            );
        }
        let agent = &effective_agent;

        let Some(ai) = self.ai.clone() else {
            // Offline / stub mode without AiClient
            run.push_step(RunStepKind::Observe, "no AiClient — stub response");
            run.complete(json!({
                "text": format!("[stub] processed: {message}"),
                "stub": true,
            }));
            return Ok(());
        };

        let (toolset, withheld) = AgentToolset::resolve(&self.tools, agent).await;
        for (tool_id, reason) in withheld {
            run.push_step(
                RunStepKind::Observe,
                format!("tool {tool_id} withheld: {reason}"),
            );
        }

        let mut messages = vec![Message::system(system_prompt), Message::user(message)];
        let mut tool_calls_total = 0usize;

        // Agent spend also counts toward its own scope (daily limit per agent lineage).
        let budget_scope = format!("agent:{}", agent.lineage_id);

        for turn in 1..=max_steps {
            self.ensure_run_active(run, deadline).await?;
            // Remaining run budget caps the next request's worst case *before* sending.
            let remaining = match agent.budget.max_run_cost {
                Some(max) if run.cost >= max => {
                    return Err(UnifiedError::budget_exceeded(format!(
                        "run cost {} reached max_run_cost {max}",
                        run.cost
                    )));
                }
                Some(max) => Some(max - run.cost),
                None => None,
            };

            run.push_step(
                RunStepKind::Llm,
                format!(
                    "llm {} / {} (turn {turn})",
                    agent.model.provider, agent.model.model
                ),
            );

            // Correlates every physical attempt (retries / fallbacks) of this turn.
            let request_id = universal_ai::RequestId::new();
            // Fail closed on cost even without a run / daily budget: a model without
            // a known price (or without an output bound) is refused before any HTTP,
            // and an attempt whose cost cannot be determined is charged its
            // reservation — a run's cost is never a silent $0.
            let mut builder = ai
                .chat()
                .request_id(request_id)
                .require_cost_bound()
                .provider(agent.model.provider.clone())
                .model(agent.model.model.clone())
                .messages(messages.iter().cloned())
                .tools(toolset.tools().iter().cloned())
                .budget_scope(budget_scope.clone(), agent.budget.max_daily_cost);
            if let Some(remaining) = remaining {
                builder = builder.max_cost(remaining);
            }
            if let Some(t) = agent.model.temperature {
                builder = builder.temperature(t);
            }
            if let Some(m) = agent.model.max_tokens {
                builder = builder.max_tokens(m);
            }

            // The run deadline cancels the in-flight request; cancellation settles the
            // attempt (reservation kept) before returning, so its charge is visible.
            let result = builder
                .cancel_on(tokio::time::sleep_until(deadline))
                .send()
                .await;
            let response = match result {
                Ok(r) => r,
                Err(err) => {
                    // Failed attempts may still have been charged (timeouts, broken
                    // responses, cancellation): count them toward the run.
                    let charged = logical_charge(&ai, &request_id).await;
                    if !charged.is_zero() {
                        run.add_model_usage(RunUsage::default(), RunCost { amount: charged });
                    }
                    if matches!(err, universal_ai::AiError::Cancelled) {
                        return Err(UnifiedError::timeout("operation timed out"));
                    }
                    if let Some(reason) = err.budget_reason() {
                        if let Some(step) = run.steps.last_mut() {
                            step.detail = Some(json!({
                                "model": format!("{}/{}", agent.model.provider, agent.model.model),
                                "turn": turn,
                                "budget_decision": "rejected",
                                "reason": reason,
                                "remaining_run_budget": remaining,
                                "error": err.to_string(),
                            }));
                        }
                    }
                    let fail = Event::new(
                        "ai.request.failed",
                        "universal-ai",
                        json!({
                            "provider": agent.model.provider,
                            "model": agent.model.model,
                            "run_id": run.id.to_string(),
                            "agent_id": agent.id.to_string(),
                            "error": err.to_string(),
                            "budget_reason": err.budget_reason(),
                        }),
                    );
                    let _ = self.emit_bus_only(fail).await;
                    return Err(if err.budget_reason().is_some() {
                        UnifiedError::budget_exceeded(err.to_string())
                    } else {
                        UnifiedError::model_failed(err.to_string())
                    });
                }
            };

            // Charged = actual cost when usage + pricing are known; otherwise the
            // worst-case reservation (budget-controlled) — never a silent zero.
            // Summed over every attempt of the turn (retries / fallbacks included).
            let accounting = ai.request_usage(&response.request_id);
            let charged = logical_charge(&ai, &request_id).await;
            run.add_model_usage(
                response.usage().map(RunUsage::from).unwrap_or_default(),
                RunCost { amount: charged },
            );

            let requested: Vec<&str> = response.tool_calls().iter().map(|c| c.name()).collect();
            if let Some(step) = run.steps.last_mut() {
                let a = accounting.as_ref().map(|a| &a.accounting);
                step.cost = Some(charged);
                step.detail = Some(json!({
                    "model": format!("{}/{}", agent.model.provider, agent.model.model),
                    "turn": turn,
                    "tool_calls": requested,
                    "request_id": response.request_id.to_string(),
                    "key_id": accounting.as_ref().and_then(|a| a.api_key.as_ref()).map(|k| k.to_string()),
                    "prompt_tokens": response.usage().map(|u| u.prompt_tokens),
                    "completion_tokens": response.usage().map(|u| u.completion_tokens),
                    "budget_decision": if a.and_then(|a| a.estimated_cost).is_some() && remaining.is_some() { "admitted" } else { "not_limited_by_run" },
                    "remaining_run_budget": remaining,
                    "estimated_cost": a.and_then(|a| a.estimated_cost),
                    "actual_cost": response.cost().map(|c| c.amount),
                    "charged_cost": charged,
                    "cost_status": a.map(|a| a.status),
                }));
            }

            let completed = Event::new(
                "ai.request.completed",
                "universal-ai",
                json!({
                    "provider": agent.model.provider,
                    "model": agent.model.model,
                    "run_id": run.id.to_string(),
                    "agent_id": agent.id.to_string(),
                    "prompt_tokens": response.usage().map(|u| u.prompt_tokens),
                    "completion_tokens": response.usage().map(|u| u.completion_tokens),
                    "total_tokens": response.usage().map(|u| u.total_tokens),
                    "cost": charged.to_string(),
                    "cost_status": accounting.as_ref().map(|a| a.accounting.status),
                }),
            );
            let _ = self.emit_bus_only(completed).await;

            // The gate admitted a worst case within the remaining budget; actual > estimate
            // would mean the provider billed beyond max_tokens — stop the run.
            if let Some(max) = agent.budget.max_run_cost {
                if run.cost > max {
                    return Err(UnifiedError::budget_exceeded(format!(
                        "actual cost {} exceeded max_run_cost {max} beyond the pre-flight estimate",
                        run.cost
                    )));
                }
            }

            let calls = response.tool_calls().to_vec();
            if calls.is_empty() {
                let text = response.text();
                run.push_step(RunStepKind::Result, "agent completed");
                run.complete(json!({
                    "text": text,
                    "model": agent.model.model,
                    "provider": agent.model.provider,
                    "turns": turn,
                    "tool_calls": tool_calls_total,
                }));
                return Ok(());
            }

            // Every call gets a result so the conversation stays valid for the provider.
            messages.push(response.message);
            for (i, call) in calls.iter().enumerate() {
                self.ensure_run_active(run, deadline).await?;
                let result = if i >= MAX_TOOL_CALLS_PER_TURN {
                    run.push_step(
                        RunStepKind::Error,
                        format!(
                            "tool call {} skipped: per-turn tool call limit",
                            call.name()
                        ),
                    );
                    ToolResult::error(
                        call.id.clone(),
                        tool_error_payload(&format!(
                            "too many tool calls in one turn (max {MAX_TOOL_CALLS_PER_TURN})"
                        )),
                    )
                } else {
                    tool_calls_total += 1;
                    self.run_tool_call(agent, &toolset, call, run, deadline)
                        .await?
                };
                messages.push(Message::tool_result(result));
            }
        }

        Err(UnifiedError::policy_violation(format!(
            "agent did not produce a final answer within max_steps ({max_steps})"
        )))
    }

    /// Execute one model-requested call. Policy / argument / tool failures become an
    /// error tool result so the model can correct itself; only timeout aborts the run.
    async fn run_tool_call(
        &self,
        agent: &Agent,
        toolset: &AgentToolset,
        call: &ToolCall,
        run: &mut AgentRun,
        deadline: tokio::time::Instant,
    ) -> Result<ToolResult> {
        let Some(tool_id) = toolset.tool_id(call.name()) else {
            run.push_step(
                RunStepKind::Error,
                format!(
                    "tool call rejected: '{}' is not available to this agent",
                    call.name()
                ),
            );
            return Ok(ToolResult::error(
                call.id.clone(),
                tool_error_payload(&format!(
                    "unknown tool '{}' — use one of the provided tools",
                    call.name()
                )),
            ));
        };

        let input = match call.arguments_json() {
            Ok(v) if v.is_object() => v,
            Ok(_) => {
                run.push_step(
                    RunStepKind::Error,
                    format!("tool {tool_id} invalid arguments: not a JSON object"),
                );
                return Ok(ToolResult::error(
                    call.id.clone(),
                    tool_error_payload("arguments must be a JSON object"),
                ));
            }
            Err(err) => {
                run.push_step(
                    RunStepKind::Error,
                    format!("tool {tool_id} invalid arguments: {err}"),
                );
                return Ok(ToolResult::error(
                    call.id.clone(),
                    tool_error_payload(&format!("arguments are not valid JSON: {err}")),
                ));
            }
        };

        run.push_step(RunStepKind::Tool, format!("tool {tool_id}"));
        let started = Instant::now();
        let outcome = tokio::time::timeout_at(
            deadline,
            self.tools.execute_for_agent(tool_id, input.clone(), agent),
        )
        .await
        .map_err(|_| UnifiedError::timeout("tool execution timed out"))?;
        let duration_ms = started.elapsed().as_millis() as u64;

        let (result, detail) = match outcome {
            Ok(output) => (
                ToolResult::success(call.id.clone(), output.to_string()),
                json!({ "output": output }),
            ),
            Err(err) => (
                ToolResult::error(call.id.clone(), tool_error_payload(&err.to_string())),
                json!({ "error": err.to_string() }),
            ),
        };
        if let Some(step) = run.steps.last_mut() {
            let mut d = json!({
                "tool": tool_id,
                "call_id": call.id,
                "input": input,
                "duration_ms": duration_ms,
                "is_error": result.is_error,
            });
            if let (Some(d), Some(extra)) = (d.as_object_mut(), detail.as_object()) {
                d.extend(extra.clone());
            }
            step.detail = Some(d);
        }
        if result.is_error {
            run.push_step(
                RunStepKind::Error,
                format!(
                    "tool {tool_id} failed: {}",
                    detail["error"].as_str().unwrap_or("")
                ),
            );
        } else {
            run.push_step(RunStepKind::Observe, format!("tool {tool_id} ok"));
        }
        Ok(result)
    }

    async fn ensure_run_active(
        &self,
        run: &AgentRun,
        deadline: tokio::time::Instant,
    ) -> Result<()> {
        if self.is_cancelled(&run.id).await {
            return Err(UnifiedError::cancelled());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(UnifiedError::timeout("operation timed out"));
        }
        Ok(())
    }

    /// Cancel a run (cooperative).
    pub async fn cancel_run(&self, id: &RunId) -> Result<()> {
        self.cancelled.write().await.insert(id.to_string());
        if let Some(mut run) = self.store.get_run(id).await? {
            if matches!(
                run.status,
                RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
            ) {
                run.cancel();
                self.store.save_run(&run).await?;
            }
        }
        Ok(())
    }

    async fn is_cancelled(&self, id: &RunId) -> bool {
        self.cancelled.read().await.contains(id.as_str())
    }

    /// Retry a failed run with same input.
    pub async fn retry_run(&self, id: &RunId) -> Result<AgentRun> {
        let prev = self
            .store
            .get_run(id)
            .await?
            .ok_or_else(|| UnifiedError::not_found(format!("run {id}")))?;
        self.start_run(&prev.agent_id, prev.input, prev.event_id)
            .await
    }

    /// Run test case through agent + evaluate (interactive — drafts allowed).
    pub async fn run_test(&self, case: &TestCase) -> Result<(AgentRun, EvaluationReport)> {
        let run = self
            .start_run_with_mode(
                &case.agent_id,
                case.input.clone(),
                None,
                RunMode::Interactive,
            )
            .await?;
        let report = TestLab::evaluate(case, &run);
        Ok((run, report))
    }

    /// Process due schedules once.
    pub async fn tick_schedules(&self) -> Result<Vec<AgentRun>> {
        let now = Utc::now();
        let due = self.scheduler.due(now).await;
        let mut runs = Vec::new();
        for item in due {
            if let Some(updated) = self.scheduler.mark_fired(&item.schedule.id, now).await {
                self.store.save_schedule(&updated).await?;
            }
            let event = Event::new(
                "schedule.fired",
                "scheduler",
                json!({
                    "schedule_id": item.schedule.id.to_string(),
                    "name": item.schedule.name,
                }),
            );
            let _ = self.emit_bus_only(event.clone()).await;
            match &item.schedule.action {
                Action::AgentRun { agent_id } => {
                    let run = self
                        .start_run(agent_id, event.payload.clone(), Some(event.id))
                        .await?;
                    runs.push(run);
                }
                Action::EventEmit {
                    event_type,
                    payload,
                    source,
                } => {
                    let e = Event::new(
                        event_type.clone(),
                        source.clone(),
                        payload.clone().unwrap_or(json!({})),
                    );
                    let nested = self.emit(e).await?;
                    runs.extend(nested);
                }
                Action::ToolCall { tool_id, input } => {
                    let _ = self.tools.execute(tool_id, input.clone(), &[]).await?;
                }
            }
        }
        Ok(runs)
    }

    /// Run regression suite for a dataset (factual aggregates only).
    pub async fn run_regression(&self, dataset_id: &str) -> Result<RegressionReport> {
        let ds = self
            .tests
            .get_dataset(dataset_id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("dataset {dataset_id}")))?;
        let mut pairs = Vec::new();
        for case_id in &ds.case_ids {
            let case = self
                .tests
                .get_case(case_id)
                .await
                .ok_or_else(|| UnifiedError::not_found(format!("test case {case_id}")))?;
            let (run, report) = self.run_test(&case).await?;
            pairs.push((run, report));
        }
        let report = TestLab::aggregate_regression(dataset_id, ds.agent_id.clone(), &pairs);
        if let Some(mut agent) = self.agents.get(&ds.agent_id).await {
            agent.last_regression_passed = Some(report.failed == 0 && report.total > 0);
            agent.updated_at = Utc::now();
            let _ = self.upsert_agent(agent).await;
        }
        Ok(report)
    }

    /// Dashboard snapshot (factual counts / costs).
    pub async fn dashboard(&self) -> Result<DashboardSnapshot> {
        let runs = self.store.list_runs(500).await?;
        let today = Utc::now().date_naive();
        let mut active = 0u64;
        let mut failed_today = 0u64;
        let mut cost_today = Decimal::ZERO;
        for r in &runs {
            if matches!(
                r.status,
                RunStatus::Running | RunStatus::Pending | RunStatus::WaitingForPermission
            ) {
                active += 1;
            }
            if r.started_at.date_naive() == today {
                cost_today += r.cost;
                if r.status == RunStatus::Failed {
                    failed_today += 1;
                }
            }
        }
        // `dashboard` is covered by runtime tests; the legacy snapshot reads
        // the bus history bounded by its capacity (2,048).
        let events_hour = self
            .bus
            .list(self.bus.capacity())
            .await
            .into_iter()
            .filter(|e| (Utc::now() - e.timestamp).num_minutes() < 60)
            .count() as u64;

        let agents = self.agents.list_latest().await;
        Ok(DashboardSnapshot {
            active_runs: active,
            events_last_hour: events_hour,
            cost_today,
            failed_runs_today: failed_today,
            agents: agents
                .into_iter()
                .map(|a| AgentDashRow {
                    id: a.id.to_string(),
                    name: a.name,
                    status: format!("{:?}", a.status).to_ascii_lowercase(),
                    version: a.version,
                })
                .collect(),
            kill_switch: self.kill_switch(),
            checked_at: Utc::now(),
        })
    }

    /// Health snapshot for `routerai doctor`.
    pub async fn doctor(&self) -> DoctorReport {
        DoctorReport {
            runtime_ok: !self.kill_switch(),
            kill_switch: self.kill_switch(),
            agents: self.agents.list().await.len(),
            handlers: self.handlers.list().await.len(),
            tools: self.tools.registry().list().await.len(),
            schedules: self.scheduler.list().await.len(),
            ai_configured: self.ai.is_some(),
            event_bus_ok: true,
            checked_at: Utc::now(),
        }
    }
}

/// Upper bound on tool calls executed from a single model response.
pub(crate) const MAX_TOOL_CALLS_PER_TURN: usize = 16;

/// Error content returned to the model as a tool result.
pub(crate) fn tool_error_payload(message: &str) -> String {
    json!({ "error": message }).to_string()
}

fn extract_user_message(input: &Value) -> String {
    input
        .get("message")
        .or_else(|| input.get("text"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| input.to_string())
}

/// Doctor output.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DoctorReport {
    /// Runtime accepting work.
    pub runtime_ok: bool,
    /// Kill switch.
    pub kill_switch: bool,
    /// Agent count.
    pub agents: usize,
    /// Handler count.
    pub handlers: usize,
    /// Tool count.
    pub tools: usize,
    /// Schedule count.
    pub schedules: usize,
    /// AiClient present.
    pub ai_configured: bool,
    /// Event bus.
    pub event_bus_ok: bool,
    /// Timestamp.
    pub checked_at: chrono::DateTime<Utc>,
}

/// Dashboard row.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AgentDashRow {
    /// Id.
    pub id: String,
    /// Name.
    pub name: String,
    /// Status string.
    pub status: String,
    /// Version.
    pub version: u32,
}

/// Dashboard snapshot.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DashboardSnapshot {
    /// Active runs.
    pub active_runs: u64,
    /// Events in last hour.
    pub events_last_hour: u64,
    /// Cost today.
    pub cost_today: Decimal,
    /// Failed today.
    pub failed_runs_today: u64,
    /// Agents.
    pub agents: Vec<AgentDashRow>,
    /// Kill switch.
    pub kill_switch: bool,
    /// Timestamp.
    pub checked_at: chrono::DateTime<Utc>,
}

/// Re-export for callers creating published agents quickly.
pub fn published_agent(name: &str, instructions: &str) -> Agent {
    let mut a = Agent::new(name, instructions);
    a.status = AgentStatus::Published;
    a.tools = vec!["json.echo".into(), "web.search".into(), "event.emit".into()];
    a
}

/// What one logical model request (all its physical attempts) was charged, as
/// persisted (independent of the client's bounded in-memory rows). Falls back to
/// the in-memory rows only if storage cannot answer.
pub(crate) async fn logical_charge(
    ai: &universal_ai::AiClient,
    request_id: &universal_ai::RequestId,
) -> Decimal {
    let attempts = match ai.load_logical_request_attempts(request_id).await {
        Ok(rows) if !rows.is_empty() => rows,
        Ok(_) => ai.logical_request_attempts(request_id),
        Err(err) => {
            tracing::warn!(error = %err, "run cost from in-memory attempts (storage unavailable)");
            ai.logical_request_attempts(request_id)
        }
    };
    attempts
        .iter()
        .map(universal_ai::RequestUsage::budget_charge)
        .sum()
}

/// Downcast the store trait object to [`crate::SqliteStore`] when it is backed
/// by SQLite, so the deep health check can run integrity verification.
#[cfg(feature = "sqlite")]
fn store_as_sqlite(store: &dyn Store) -> Option<&crate::SqliteStore> {
    let any: &dyn std::any::Any = store.as_any();
    any.downcast_ref::<crate::SqliteStore>()
}

/// Database portion of a deep health report.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DatabaseCheck {
    /// `false` when `PRAGMA quick_check` failed or reported corruption.
    pub ok: bool,
    /// Schema version currently stored in the database.
    pub schema_version: i64,
    /// Human-readable detail (`ok` or the failure message).
    pub detail: String,
}

/// Migration portion of a deep health report.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MigrationCheck {
    /// `true` when the stored schema version is supported by this binary.
    pub ok: bool,
    /// Schema version currently stored in the database.
    pub schema_version: i64,
    /// Newest schema version this binary knows how to migrate to.
    pub latest_supported: i64,
    /// Human-readable detail.
    pub detail: String,
}

/// AI client portion of a deep health report.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AiClientCheck {
    /// `true` when an AI client is attached to the runtime.
    pub ok: bool,
    /// Number of providers with at least one configured key.
    pub configured_providers: usize,
    /// Human-readable detail.
    pub detail: String,
}

/// Disk portion of a deep health report.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiskCheck {
    /// `true` when the data directory exists and is writable.
    pub ok: bool,
    /// Data directory that was probed.
    pub path: String,
    /// Free bytes reported by the OS (0 when unavailable).
    pub free_bytes: u64,
    /// Human-readable detail.
    pub detail: String,
}

/// Result of [`RouterRuntime::deep_health`], exposed as `GET /api/v1/health`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HealthReport {
    /// Overall health: every check passed and the kill switch is off.
    pub ok: bool,
    /// SQLite integrity check.
    pub database: DatabaseCheck,
    /// Schema version / migration check.
    pub migrations: MigrationCheck,
    /// AI client check.
    pub ai_client: AiClientCheck,
    /// Data directory writability check.
    pub disk: DiskCheck,
    /// Global kill switch state.
    pub kill_switch: bool,
    /// Current metrics snapshot.
    pub metrics: crate::ide::MetricsSnapshot,
    /// Time the report was produced.
    pub checked_at: chrono::DateTime<Utc>,
}

/// Best-effort free-space probe for `path` using `df -Pk` (Unix). Returns
/// `None` on non-Unix platforms or when the command fails.
#[cfg(unix)]
fn free_space_bytes(path: &std::path::Path) -> Option<u64> {
    let output = std::process::Command::new("df")
        .arg("-Pk")
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().nth(1)?;
    let available_kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    available_kb.checked_mul(1024)
}

#[cfg(not(unix))]
fn free_space_bytes(_path: &std::path::Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::Handler;
    use serde_json::json;

    #[tokio::test]
    async fn event_to_handler_to_agent_stub() {
        let rt = RouterRuntime::builder().build().await.unwrap();
        let agent = published_agent("sales", "You are a sales agent.");
        let agent_id = agent.id.clone();
        rt.upsert_agent(agent).await.unwrap();

        let handler = Handler::agent_on_event(
            "Sales handler",
            "telegram.message.received",
            agent_id.clone(),
        );
        rt.upsert_handler(handler).await.unwrap();

        let event = Event::new(
            "telegram.message.received",
            "telegram",
            json!({"text": "Хочу купить продукт", "chat_id": 123}),
        );
        let runs = rt.emit(event).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, RunStatus::Completed);
        assert!(runs[0]
            .output
            .as_ref()
            .unwrap()
            .get("text")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("stub"));
    }

    #[tokio::test]
    async fn kill_switch_blocks_runs() {
        let rt = RouterRuntime::builder().build().await.unwrap();
        rt.set_kill_switch(true);
        let agent = published_agent("x", "y");
        let id = agent.id.clone();
        rt.upsert_agent(agent).await.unwrap();
        let err = rt.start_run(&id, json!({}), None).await.unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::AccessDenied);
    }

    #[tokio::test]
    async fn publish_and_revise_versions() {
        let rt = RouterRuntime::builder().build().await.unwrap();
        let draft = Agent::new("sales", "v1");
        let id = draft.id.clone();
        rt.upsert_agent(draft).await.unwrap();
        let pubd = rt.publish_agent(&id).await.unwrap();
        assert_eq!(pubd.status, AgentStatus::Published);
        let v2 = rt.revise_agent(&id).await.unwrap();
        assert_eq!(v2.version, 2);
        assert_eq!(v2.status, AgentStatus::Draft);
        assert_eq!(v2.lineage_id, pubd.lineage_id);
    }

    #[tokio::test]
    async fn draft_interactive_ok_automated_blocked() {
        let rt = RouterRuntime::builder().build().await.unwrap();
        let draft = Agent::new("sales", "help");
        let id = draft.id.clone();
        rt.upsert_agent(draft).await.unwrap();
        let interactive = rt
            .start_run_with_mode(&id, json!({"message": "hi"}), None, RunMode::Interactive)
            .await
            .unwrap();
        assert_eq!(interactive.status, RunStatus::Completed);
        let err = rt.start_run(&id, json!({}), None).await.unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::AccessDenied);
    }

    #[tokio::test]
    async fn control_plane_publish_with_validation() {
        let rt = RouterRuntime::builder().build().await.unwrap();
        let mut draft = Agent::new("sales", "You sell widgets.");
        draft.tools = vec!["json.echo".into()];
        let id = draft.id.clone();
        rt.upsert_agent(draft).await.unwrap();

        let result = rt
            .control()
            .publish(
                &id,
                crate::control::PublishOptions {
                    override_tests: false,
                    actor: "test".into(),
                },
            )
            .await
            .unwrap();
        assert!(result.agent.is_some());
        assert_eq!(result.agent.unwrap().status, AgentStatus::Published);

        let audit = rt.audit().list(10).await;
        assert!(audit.iter().any(|e| e.action == "agent.publish"));
    }

    #[tokio::test]
    async fn control_plane_pause_resume() {
        let rt = RouterRuntime::builder().build().await.unwrap();
        let agent = published_agent("x", "y");
        let id = agent.id.clone();
        rt.upsert_agent(agent).await.unwrap();
        let paused = rt.control().pause(&id, "ops").await.unwrap();
        assert_eq!(paused.status, AgentStatus::Paused);
        let err = rt.start_run(&id, json!({}), None).await.unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::AccessDenied);
        let resumed = rt.control().resume(&id, "ops").await.unwrap();
        assert_eq!(resumed.status, AgentStatus::Published);
    }

    #[tokio::test]
    async fn emit_ide_event_persists_and_broadcasts() {
        use crate::ide::{ModelRef, Session};

        let rt = RouterRuntime::builder().build().await.unwrap();
        let session = Session::new(
            None,
            "Chat",
            ModelRef::new("deepseek", "deepseek-chat"),
            None,
        );
        rt.store().save_session(&session).await.unwrap();
        let run_id = RunId::new();

        let mut rx = rt.subscribe_ide_events();
        let first = rt
            .emit_ide_event(
                "run.started",
                Some(session.id.clone()),
                Some(run_id.clone()),
                json!({"status": "running"}),
            )
            .await
            .unwrap();
        assert_eq!(first.seq, 1);
        assert_eq!(first.session_seq(), 1);
        assert_eq!(first.event_type, "run.started");
        assert_eq!(first.session_id.as_ref(), Some(&session.id));
        assert_eq!(first.run_id.as_ref(), Some(&run_id));

        // Persisted and broadcast.
        let stored = rt.store().get_ide_event(&first.id).await.unwrap().unwrap();
        assert_eq!(stored.seq, 1);
        assert_eq!(stored.payload, json!({"status": "running"}));
        let live = rx.recv().await.unwrap();
        assert_eq!(live.id, first.id);
        assert_eq!(live.seq, 1);

        // Next event on the same run continues seq and session_seq.
        let second = rt
            .emit_ide_event(
                "message.delta",
                Some(session.id.clone()),
                Some(run_id.clone()),
                json!({"delta": "hi"}),
            )
            .await
            .unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(second.session_seq(), 2);
        let live2 = rx.recv().await.unwrap();
        assert_eq!(live2.id, second.id);

        // Emitting without any subscriber still persists (no receivers is fine).
        drop(rx);
        let third = rt
            .emit_ide_event(
                "run.completed",
                Some(session.id.clone()),
                Some(run_id.clone()),
                json!({}),
            )
            .await
            .unwrap();
        assert_eq!(third.seq, 3);

        // Invalid envelopes are rejected before touching the store.
        assert!(rt
            .emit_ide_event("x.y", None, None, json!({}))
            .await
            .is_err());
        assert!(rt
            .emit_ide_event(
                "x.y",
                Some(SessionId::from_string("ses_missing")),
                None,
                json!({})
            )
            .await
            .is_err());
        // Run-only events need no session.
        let run_only = rt
            .emit_ide_event("run.failed", None, Some(RunId::new()), json!({}))
            .await
            .unwrap();
        assert_eq!(run_only.seq, 1);
        assert_eq!(run_only.session_seq(), 0);
    }

    #[tokio::test]
    async fn hydration_recovers_interrupted_runs_and_emits_run_failed() {
        use crate::ide::{ModelRef, Session};

        let store = Arc::new(MemoryStore::new());
        let session = Session::new(
            None,
            "Chat",
            ModelRef::new("deepseek", "deepseek-chat"),
            None,
        );
        store.save_session(&session).await.unwrap();
        let agent_id = AgentId::new();

        let mut running = AgentRun::new(
            agent_id.clone(),
            json!({"session_id": session.id.to_string()}),
            None,
        );
        running.status = RunStatus::Running;
        let mut pending =
            AgentRun::new(agent_id.clone(), json!({"session_id": "ses_missing"}), None);
        pending.status = RunStatus::Pending;
        let mut done = AgentRun::new(agent_id, json!({}), None);
        done.status = RunStatus::Completed;
        for run in [&running, &pending, &done] {
            store.save_run(run).await.unwrap();
        }

        let rt = RouterRuntime::builder()
            .store(store.clone())
            .build()
            .await
            .unwrap();

        let recovered_running = store.get_run(&running.id).await.unwrap().unwrap();
        assert_eq!(recovered_running.status, RunStatus::Failed);
        assert!(recovered_running
            .error
            .as_ref()
            .unwrap()
            .get("message")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("interrupted by process restart"));
        let recovered_pending = store.get_run(&pending.id).await.unwrap().unwrap();
        assert_eq!(recovered_pending.status, RunStatus::Failed);
        let untouched = store.get_run(&done.id).await.unwrap().unwrap();
        assert_eq!(untouched.status, RunStatus::Completed);

        // Each recovered run gets a terminal run.failed event.
        let running_events = store.list_ide_run_events(&running.id, 0, 10).await.unwrap();
        assert_eq!(running_events.len(), 1);
        let event = &running_events[0];
        assert_eq!(event.event_type, "run.failed");
        assert_eq!(event.seq, 1);
        assert_eq!(event.session_id.as_ref(), Some(&session.id));
        assert_eq!(event.session_seq(), 1);
        assert_eq!(event.payload["status"], "failed");
        assert_eq!(event.payload["error"]["code"], "INTERNAL_ERROR");
        assert!(event.payload["error"]["message"]
            .as_str()
            .unwrap()
            .contains("interrupted by process restart"));

        // A run pointing at a nonexistent session is recovered without the
        // session link (so the event FK cannot fail).
        let pending_events = store.list_ide_run_events(&pending.id, 0, 10).await.unwrap();
        assert_eq!(pending_events.len(), 1);
        assert_eq!(pending_events[0].event_type, "run.failed");
        assert!(pending_events[0].session_id.is_none());
        assert_eq!(pending_events[0].session_seq(), 0);

        // Completed runs did not get recovery events.
        assert!(store
            .list_ide_run_events(&done.id, 0, 10)
            .await
            .unwrap()
            .is_empty());

        // The runtime is ready to emit new events (broadcast wired).
        let rx = rt.subscribe_ide_events();
        assert_eq!(rx.len(), 0);
    }
}
