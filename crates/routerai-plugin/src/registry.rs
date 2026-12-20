//! Plugin registry: dependency-aware load/start/stop/unload and tool dispatch.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use semver::VersionReq;
use serde_json::Value;
use tokio::sync::{Mutex, RwLock};

use routerai_errors::{Result, UnifiedError};
use routerai_security::{Permissions, Sandbox, SandboxError, SandboxLimits, SecurityPolicy};

use crate::error::{conflict, dependency_failed, load_failed, not_found, permission_denied};
use crate::host::{PluginHost, ScopedHost};
use crate::manifest::PluginManifest;
use crate::plugin::{
    Plugin, PluginCallContext, PluginContext, PluginFactory, PluginState, PluginToolContribution,
};

struct Entry {
    manifest: Arc<PluginManifest>,
    factory: Arc<dyn PluginFactory>,
    granted: Permissions,
    host: Arc<dyn PluginHost>,
    sandbox: Sandbox,
    instance: Option<Box<dyn Plugin>>,
    state: PluginState,
}

/// Read-only view of a registered plugin.
#[derive(Debug, Clone)]
pub struct LoadedPlugin {
    /// Manifest.
    pub manifest: Arc<PluginManifest>,
    /// Current state.
    pub state: PluginState,
    /// Granted permissions.
    pub granted: Permissions,
}

/// Dependency-aware plugin registry.
pub struct PluginRegistry {
    entries: RwLock<HashMap<String, Arc<Mutex<Entry>>>>,
    policy: SecurityPolicy,
    host: Arc<dyn PluginHost>,
    limits: SandboxLimits,
    data_root: Option<PathBuf>,
}

impl PluginRegistry {
    /// Create a registry with an operator policy and host boundary.
    pub fn new(policy: SecurityPolicy, host: Arc<dyn PluginHost>) -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
            policy,
            host,
            limits: SandboxLimits::default(),
            data_root: None,
        }
    }

    /// Override sandbox limits for plugin calls.
    pub fn with_limits(mut self, limits: SandboxLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Base directory for per-plugin data (`<root>/<plugin id>`).
    pub fn with_data_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.data_root = Some(root.into());
        self
    }

    /// Register a validated manifest and its factory. Does not instantiate the plugin.
    pub async fn register(
        &self,
        manifest: PluginManifest,
        factory: Arc<dyn PluginFactory>,
    ) -> Result<()> {
        manifest.validate()?;
        let decision = self
            .policy
            .evaluate(&manifest.permissions)
            .map_err(|e| permission_denied(e.to_string()))?;
        let mut entries = self.entries.write().await;
        if entries.contains_key(&manifest.id) {
            return Err(conflict(format!(
                "plugin `{}` is already registered",
                manifest.id
            )));
        }
        let id = manifest.id.clone();
        let granted = decision.granted.clone();
        let scoped: Arc<dyn PluginHost> = Arc::new(ScopedHost::new(
            Arc::clone(&self.host),
            id.clone(),
            granted.clone(),
        ));
        let sandbox = Sandbox::new(self.limits.clone());
        entries.insert(
            id,
            Arc::new(Mutex::new(Entry {
                manifest: Arc::new(manifest),
                factory,
                granted,
                host: scoped,
                sandbox,
                instance: None,
                state: PluginState::Registered,
            })),
        );
        Ok(())
    }

    /// List registered plugins and states.
    pub async fn list(&self) -> Vec<LoadedPlugin> {
        let entries = self.entries.read().await;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries.values() {
            let e = entry.lock().await;
            out.push(LoadedPlugin {
                manifest: Arc::clone(&e.manifest),
                state: e.state,
                granted: e.granted.clone(),
            });
        }
        out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        out
    }

    /// Look up one plugin.
    pub async fn get(&self, id: &str) -> Option<LoadedPlugin> {
        let entries = self.entries.read().await;
        let entry = entries.get(id)?.clone();
        drop(entries);
        let e = entry.lock().await;
        Some(LoadedPlugin {
            manifest: Arc::clone(&e.manifest),
            state: e.state,
            granted: e.granted.clone(),
        })
    }

    /// Current state.
    pub async fn state(&self, id: &str) -> Option<PluginState> {
        let entries = self.entries.read().await;
        let entry = entries.get(id)?.clone();
        drop(entries);
        let state = {
            let e = entry.lock().await;
            e.state
        };
        Some(state)
    }

    async fn manifests(&self) -> HashMap<String, Arc<PluginManifest>> {
        let entries = self.entries.read().await;
        let mut out = HashMap::with_capacity(entries.len());
        for (id, entry) in entries.iter() {
            out.insert(id.clone(), Arc::clone(&entry.lock().await.manifest));
        }
        out
    }

    /// Load a plugin and its required dependencies (dependency-first).
    pub async fn load(&self, id: &str) -> Result<()> {
        let order = self.load_order(id).await?;
        for plugin_id in order {
            self.load_one(&plugin_id).await?;
        }
        Ok(())
    }

    async fn load_one(&self, id: &str) -> Result<()> {
        let entries = self.entries.read().await;
        let entry = entries.get(id).cloned().ok_or_else(|| not_found(id))?;
        drop(entries);

        let mut e = entry.lock().await;
        match e.state {
            PluginState::Loaded | PluginState::Started | PluginState::Stopped => return Ok(()),
            PluginState::Registered | PluginState::Failed => {}
        }

        let manifest = Arc::clone(&e.manifest);
        let instance = match e.factory.create(Arc::clone(&manifest)).await {
            Ok(instance) => instance,
            Err(err) => {
                e.state = PluginState::Failed;
                return Err(load_failed(&manifest.id, err.to_string()));
            }
        };
        let ctx = PluginContext {
            manifest: Arc::clone(&manifest),
            granted: e.granted.clone(),
            host: Arc::clone(&e.host),
            sandbox: e.sandbox.clone(),
            data_dir: self.data_root.as_ref().map(|root| root.join(&manifest.id)),
        };
        let mut instance = instance;
        if let Err(err) = instance.on_load(&ctx).await {
            e.state = PluginState::Failed;
            return Err(load_failed(&manifest.id, err.to_string()));
        }
        e.instance = Some(instance);
        e.state = PluginState::Loaded;
        Ok(())
    }

    /// Load then start a plugin and its required dependencies (dependency-first).
    pub async fn start(&self, id: &str) -> Result<()> {
        self.load(id).await?;
        let order = self.load_order(id).await?;
        for plugin_id in order {
            self.start_one(&plugin_id).await?;
        }
        Ok(())
    }

    async fn start_one(&self, id: &str) -> Result<()> {
        let entries = self.entries.read().await;
        let entry = entries.get(id).cloned().ok_or_else(|| not_found(id))?;
        drop(entries);

        let mut e = entry.lock().await;
        if e.state == PluginState::Started {
            return Ok(());
        }
        if !matches!(e.state, PluginState::Loaded | PluginState::Stopped) {
            return Err(load_failed(
                id,
                format!("cannot start from state {:?}", e.state),
            ));
        }
        let manifest = Arc::clone(&e.manifest);
        let ctx = PluginContext {
            manifest: Arc::clone(&manifest),
            granted: e.granted.clone(),
            host: Arc::clone(&e.host),
            sandbox: e.sandbox.clone(),
            data_dir: self.data_root.as_ref().map(|root| root.join(&manifest.id)),
        };
        let instance = match e.instance.as_mut() {
            Some(instance) => instance,
            None => {
                e.state = PluginState::Failed;
                return Err(load_failed(id, "no instance"));
            }
        };
        if let Err(err) = instance.on_start(&ctx).await {
            e.state = PluginState::Failed;
            return Err(load_failed(id, err.to_string()));
        }
        e.state = PluginState::Started;
        Ok(())
    }

    /// Stop a plugin. Refuses while another started plugin depends on it.
    pub async fn stop(&self, id: &str) -> Result<()> {
        let manifests = self.manifests().await;
        if !manifests.contains_key(id) {
            return Err(not_found(id));
        }
        let active_dependents = self.active_dependents(id, &manifests).await;
        if !active_dependents.is_empty() {
            return Err(conflict(format!(
                "cannot stop `{id}`: started dependents {:?}",
                active_dependents
            )));
        }
        self.stop_one(id).await
    }

    async fn stop_one(&self, id: &str) -> Result<()> {
        let entries = self.entries.read().await;
        let entry = entries.get(id).cloned().ok_or_else(|| not_found(id))?;
        drop(entries);

        let mut e = entry.lock().await;
        match e.state {
            PluginState::Started => {}
            PluginState::Loaded | PluginState::Stopped => {
                e.state = PluginState::Stopped;
                return Ok(());
            }
            other => return Err(load_failed(id, format!("cannot stop from state {other:?}"))),
        }
        let manifest = Arc::clone(&e.manifest);
        let ctx = PluginContext {
            manifest: Arc::clone(&manifest),
            granted: e.granted.clone(),
            host: Arc::clone(&e.host),
            sandbox: e.sandbox.clone(),
            data_dir: self.data_root.as_ref().map(|root| root.join(&manifest.id)),
        };
        if let Some(instance) = e.instance.as_mut() {
            // A failing stop hook must not leave the plugin marked as running.
            if let Err(err) = instance.on_stop(&ctx).await {
                e.state = PluginState::Failed;
                return Err(load_failed(id, format!("on_stop: {err}")));
            }
        }
        e.state = PluginState::Stopped;
        Ok(())
    }

    /// Unload a plugin (stop hook, unload hook, drop instance). Refuses if any
    /// registered plugin depends on it.
    pub async fn unload(&self, id: &str) -> Result<()> {
        let manifests = self.manifests().await;
        if !manifests.contains_key(id) {
            return Err(not_found(id));
        }
        let dependents = dependents_of(&manifests, id);
        if !dependents.is_empty() {
            return Err(conflict(format!(
                "cannot unload `{id}`: dependents {:?}",
                dependents
            )));
        }

        self.stop_one(id).await?;

        let entries = self.entries.read().await;
        let entry = entries.get(id).cloned().ok_or_else(|| not_found(id))?;
        drop(entries);

        let mut e = entry.lock().await;
        let manifest = Arc::clone(&e.manifest);
        let ctx = PluginContext {
            manifest: Arc::clone(&manifest),
            granted: e.granted.clone(),
            host: Arc::clone(&e.host),
            sandbox: e.sandbox.clone(),
            data_dir: self.data_root.as_ref().map(|root| root.join(&manifest.id)),
        };
        if let Some(instance) = e.instance.as_mut() {
            if let Err(err) = instance.on_unload(&ctx).await {
                e.state = PluginState::Failed;
                return Err(load_failed(id, format!("on_unload: {err}")));
            }
        }
        e.instance = None;
        e.state = PluginState::Registered;
        Ok(())
    }

    /// Unload and delete the registration. Refuses if any plugin depends on it.
    pub async fn remove(&self, id: &str) -> Result<()> {
        self.unload(id).await?;
        let mut entries = self.entries.write().await;
        entries.remove(id).ok_or_else(|| not_found(id))?;
        Ok(())
    }

    /// Tools contributed by currently started plugins.
    pub async fn tools(&self) -> Vec<(String, PluginToolContribution)> {
        let entries = self.entries.read().await;
        let mut out = Vec::new();
        for (id, entry) in entries.iter() {
            let e = entry.lock().await;
            if e.state != PluginState::Started {
                continue;
            }
            if let Some(instance) = e.instance.as_ref() {
                for tool in instance.tools() {
                    out.push((id.clone(), tool));
                }
            }
        }
        out
    }

    /// Find a contributed tool by global tool id across started plugins.
    ///
    /// Tool ids are expected to be globally unique; the first match in id order wins.
    pub async fn find_tool(&self, tool_id: &str) -> Option<(String, PluginToolContribution)> {
        let entries = self.entries.read().await;
        let mut ids: Vec<&String> = entries.keys().collect();
        ids.sort();
        for id in ids {
            let entry = entries.get(id)?.clone();
            let e = entry.lock().await;
            if e.state != PluginState::Started {
                continue;
            }
            if let Some(instance) = e.instance.as_ref() {
                if let Some(tool) = instance.tools().into_iter().find(|t| t.id == tool_id) {
                    return Some((id.clone(), tool));
                }
            }
        }
        None
    }

    /// Invoke a contributed tool with permission and sandbox checks.
    pub async fn invoke_tool(&self, plugin_id: &str, tool_id: &str, input: Value) -> Result<Value> {
        let entries = self.entries.read().await;
        let entry = entries
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| not_found(plugin_id))?;
        drop(entries);

        let e = entry.lock().await;
        if e.state != PluginState::Started {
            return Err(load_failed(
                plugin_id,
                format!("plugin is not started ({:?})", e.state),
            ));
        }
        let instance = e
            .instance
            .as_ref()
            .ok_or_else(|| load_failed(plugin_id, "no instance"))?;
        let tool = instance
            .tools()
            .into_iter()
            .find(|t| t.id == tool_id)
            .ok_or_else(|| not_found(format!("tool {tool_id} of plugin {plugin_id}")))?;

        let unmet = tool.permissions.missing_from(&e.granted);
        if !unmet.is_empty() {
            return Err(permission_denied(format!(
                "tool `{tool_id}` requires {:?}, not granted to plugin `{plugin_id}`",
                unmet
            )));
        }

        let ctx = PluginCallContext {
            plugin_id: plugin_id.to_string(),
            granted: e.granted.clone(),
            host: Arc::clone(&e.host),
            sandbox: e.sandbox.clone(),
        };
        let sandbox = e.sandbox.clone();
        match sandbox.run(tool.handler.call(&ctx, input)).await {
            Ok(value) => Ok(value),
            Err(SandboxError::Operation(err)) => Err(err),
            Err(err) if err.is_capacity() => Err(UnifiedError::rate_limited(format!(
                "plugin `{plugin_id}` tool `{tool_id}`: {err}"
            ))),
            Err(err) => Err(UnifiedError::timeout(format!(
                "plugin `{plugin_id}` tool `{tool_id}`: {err}"
            ))),
        }
    }

    async fn load_order(&self, root: &str) -> Result<Vec<String>> {
        let manifests = self.manifests().await;
        resolve_order(&manifests, root)
    }

    async fn active_dependents(
        &self,
        id: &str,
        manifests: &HashMap<String, Arc<PluginManifest>>,
    ) -> Vec<String> {
        let candidates = dependents_of(manifests, id);
        let entries = self.entries.read().await;
        let mut out = Vec::new();
        for candidate in candidates {
            if let Some(entry) = entries.get(&candidate) {
                if matches!(
                    entry.lock().await.state,
                    PluginState::Loaded | PluginState::Started
                ) {
                    out.push(candidate);
                }
            }
        }
        out.sort();
        out
    }
}

fn resolve_order(
    manifests: &HashMap<String, Arc<PluginManifest>>,
    root: &str,
) -> Result<Vec<String>> {
    if !manifests.contains_key(root) {
        return Err(not_found(root));
    }
    let mut marks: HashMap<String, u8> = HashMap::new();
    let mut stack = Vec::new();
    let mut order = Vec::new();
    visit(manifests, root, &mut marks, &mut stack, &mut order)?;
    Ok(order)
}

fn visit(
    manifests: &HashMap<String, Arc<PluginManifest>>,
    id: &str,
    marks: &mut HashMap<String, u8>,
    stack: &mut Vec<String>,
    order: &mut Vec<String>,
) -> Result<()> {
    match marks.get(id).copied() {
        Some(2) => return Ok(()),
        Some(1) => {
            stack.push(id.to_string());
            return Err(dependency_failed(format!(
                "plugin dependency cycle: {}",
                stack.join(" -> ")
            )));
        }
        _ => {}
    }
    marks.insert(id.to_string(), 1);
    stack.push(id.to_string());

    let manifest = manifests.get(id).ok_or_else(|| not_found(id))?;
    for dep in &manifest.dependencies {
        match manifests.get(&dep.id) {
            Some(dep_manifest) => {
                let version = dep_manifest.parsed_version()?;
                let req = VersionReq::parse(&dep.version).map_err(|e| {
                    dependency_failed(format!(
                        "invalid version requirement `{}` for `{}`: {e}",
                        dep.version, dep.id
                    ))
                })?;
                if !req.matches(&version) {
                    return Err(dependency_failed(format!(
                        "plugin `{id}` requires `{}` {req}, but {version} is registered",
                        dep.id
                    )));
                }
                visit(manifests, &dep.id, marks, stack, order)?;
            }
            None if dep.optional => {}
            None => {
                return Err(dependency_failed(format!(
                    "plugin `{id}` requires missing dependency `{}`",
                    dep.id
                )))
            }
        }
    }

    stack.pop();
    marks.insert(id.to_string(), 2);
    order.push(id.to_string());
    Ok(())
}

fn dependents_of(manifests: &HashMap<String, Arc<PluginManifest>>, target: &str) -> Vec<String> {
    let mut out = HashSet::new();
    let mut frontier = vec![target.to_string()];
    while let Some(current) = frontier.pop() {
        for (id, manifest) in manifests {
            if manifest.dependencies.iter().any(|d| d.id == current) && out.insert(id.clone()) {
                frontier.push(id.clone());
            }
        }
    }
    let mut out: Vec<String> = out.into_iter().collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::json;

    use crate::host::MemoryPluginHost;
    use crate::plugin::PluginToolHandler;

    struct LifecyclePlugin {
        manifest: PluginManifest,
        events: Arc<Mutex<Vec<String>>>,
        tools: Vec<PluginToolContribution>,
    }

    #[async_trait]
    impl Plugin for LifecyclePlugin {
        fn manifest(&self) -> &PluginManifest {
            &self.manifest
        }
        async fn on_load(&mut self, _ctx: &PluginContext) -> Result<()> {
            self.events
                .lock()
                .await
                .push(format!("load:{}", self.manifest.id));
            Ok(())
        }
        async fn on_start(&mut self, ctx: &PluginContext) -> Result<()> {
            self.events
                .lock()
                .await
                .push(format!("start:{}", self.manifest.id));
            if ctx.granted.allows(routerai_security::Permission::EventEmit) {
                ctx.host
                    .emit_event(
                        "ignored",
                        "plugin.started",
                        json!({ "id": self.manifest.id }),
                    )
                    .await?;
            }
            Ok(())
        }
        async fn on_stop(&mut self, _ctx: &PluginContext) -> Result<()> {
            self.events
                .lock()
                .await
                .push(format!("stop:{}", self.manifest.id));
            Ok(())
        }
        async fn on_unload(&mut self, _ctx: &PluginContext) -> Result<()> {
            self.events
                .lock()
                .await
                .push(format!("unload:{}", self.manifest.id));
            Ok(())
        }
        fn tools(&self) -> Vec<PluginToolContribution> {
            self.tools.clone()
        }
    }

    struct EchoTool;

    #[async_trait]
    impl PluginToolHandler for EchoTool {
        async fn call(&self, _ctx: &PluginCallContext, input: Value) -> Result<Value> {
            Ok(json!({ "echo": input }))
        }
    }

    fn echo_tool() -> PluginToolContribution {
        PluginToolContribution {
            id: "demo.echo".into(),
            name: "Echo".into(),
            description: "echo".into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            permissions: Permissions::none(),
            handler: Arc::new(EchoTool),
        }
    }

    fn manifest(id: &str, version: &str, perms: Permissions) -> PluginManifest {
        let mut m = PluginManifest::new(id, id, version);
        m.permissions = perms;
        m
    }

    fn factory(
        events: Arc<Mutex<Vec<String>>>,
        tools: Vec<PluginToolContribution>,
    ) -> Arc<dyn PluginFactory> {
        Arc::new(Factory { events, tools })
    }

    struct Factory {
        events: Arc<Mutex<Vec<String>>>,
        tools: Vec<PluginToolContribution>,
    }

    #[async_trait]
    impl PluginFactory for Factory {
        async fn create(&self, manifest: Arc<PluginManifest>) -> Result<Box<dyn Plugin>> {
            Ok(Box::new(LifecyclePlugin {
                manifest: (*manifest).clone(),
                events: Arc::clone(&self.events),
                tools: self.tools.clone(),
            }))
        }
    }

    fn policy() -> SecurityPolicy {
        SecurityPolicy {
            deny: Permissions::none(),
            ..SecurityPolicy::default()
        }
    }

    #[tokio::test]
    async fn lifecycle_order_and_tool_dispatch() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let host = Arc::new(MemoryPluginHost::new());
        let registry = PluginRegistry::new(policy(), host.clone());
        registry
            .register(
                manifest(
                    "demo",
                    "1.0.0",
                    Permissions::from_iter([routerai_security::Permission::EventEmit]),
                ),
                factory(events.clone(), vec![echo_tool()]),
            )
            .await
            .unwrap();

        registry.start("demo").await.unwrap();
        assert_eq!(registry.state("demo").await, Some(PluginState::Started));
        assert_eq!(registry.tools().await.len(), 1);
        assert_eq!(host.events().await.len(), 1);

        let out = registry
            .invoke_tool("demo", "demo.echo", json!({ "x": 1 }))
            .await
            .unwrap();
        assert_eq!(out["echo"]["x"], 1);

        registry.stop("demo").await.unwrap();
        assert!(registry.tools().await.is_empty());
        registry.unload("demo").await.unwrap();
        assert_eq!(registry.state("demo").await, Some(PluginState::Registered));

        assert_eq!(
            events.lock().await.as_slice(),
            &["load:demo", "start:demo", "stop:demo", "unload:demo"]
        );
    }

    #[tokio::test]
    async fn dependencies_are_loaded_first_and_cycles_rejected() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let registry = PluginRegistry::new(policy(), Arc::new(MemoryPluginHost::new()));
        let mut base = manifest("base", "1.0.0", Permissions::none());
        base.permissions = Permissions::none();
        registry
            .register(base, factory(events.clone(), vec![]))
            .await
            .unwrap();
        let mut child = manifest("child", "1.0.0", Permissions::none());
        child.dependencies = vec![crate::manifest::PluginDependency::required("base", "^1")];
        registry
            .register(child, factory(events.clone(), vec![]))
            .await
            .unwrap();

        registry.start("child").await.unwrap();
        let order = events.lock().await.clone();
        assert_eq!(
            order,
            vec!["load:base", "load:child", "start:base", "start:child"]
        );
        assert!(registry.unload("base").await.is_err());
        assert!(registry.stop("base").await.is_err());
    }

    #[tokio::test]
    async fn missing_and_cyclic_dependencies_fail() {
        let registry = PluginRegistry::new(policy(), Arc::new(MemoryPluginHost::new()));
        let mut a = manifest("a", "1.0.0", Permissions::none());
        a.dependencies = vec![crate::manifest::PluginDependency::required("b", "^1")];
        let mut b = manifest("b", "1.0.0", Permissions::none());
        b.dependencies = vec![crate::manifest::PluginDependency::required("a", "^1")];
        registry
            .register(a, factory(Arc::new(Mutex::new(vec![])), vec![]))
            .await
            .unwrap();
        registry
            .register(b, factory(Arc::new(Mutex::new(vec![])), vec![]))
            .await
            .unwrap();
        let err = registry.start("a").await.unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::PluginDependencyFailed);
        assert!(err.message.contains("cycle"));
    }

    #[tokio::test]
    async fn permission_policy_blocks_registration() {
        let host = Arc::new(MemoryPluginHost::new());
        let registry = PluginRegistry::new(SecurityPolicy::default(), host);
        let err = registry
            .register(
                manifest(
                    "bad",
                    "1.0.0",
                    Permissions::from_iter([routerai_security::Permission::Shell]),
                ),
                factory(Arc::new(Mutex::new(vec![])), vec![]),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::PluginPermissionDenied);
    }

    #[tokio::test]
    async fn sandbox_call_budget_is_per_plugin() {
        let host = Arc::new(MemoryPluginHost::new());
        let registry = PluginRegistry::new(policy(), host).with_limits(SandboxLimits {
            max_calls: 1,
            ..SandboxLimits::default()
        });
        registry
            .register(
                manifest("demo", "1.0.0", Permissions::none()),
                factory(Arc::new(Mutex::new(vec![])), vec![echo_tool()]),
            )
            .await
            .unwrap();
        registry.start("demo").await.unwrap();
        assert!(registry
            .invoke_tool("demo", "demo.echo", json!({}))
            .await
            .is_ok());
        let err = registry
            .invoke_tool("demo", "demo.echo", json!({}))
            .await
            .unwrap_err();
        assert!(err.message.contains("budget"));
        // Exhausted call budgets are a capacity limit, not a timeout.
        assert_eq!(err.code, routerai_errors::ErrorCode::ProviderRateLimited);
    }

    #[tokio::test]
    async fn tool_permission_is_enforced_at_call_time() {
        // Plugin is granted no permissions but contributes a network tool.
        let mut tool = echo_tool();
        tool.permissions = Permissions::from_iter([routerai_security::Permission::Network]);
        let registry = PluginRegistry::new(policy(), Arc::new(MemoryPluginHost::new()));
        registry
            .register(
                manifest("demo", "1.0.0", Permissions::none()),
                factory(Arc::new(Mutex::new(vec![])), vec![tool]),
            )
            .await
            .unwrap();
        registry.start("demo").await.unwrap();
        let err = registry
            .invoke_tool("demo", "demo.echo", json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::PluginPermissionDenied);
    }

    #[tokio::test]
    async fn optional_dependency_may_be_absent() {
        let registry = PluginRegistry::new(policy(), Arc::new(MemoryPluginHost::new()));
        let mut m = manifest("solo", "1.0.0", Permissions::none());
        m.dependencies = vec![crate::manifest::PluginDependency {
            id: "missing".into(),
            version: "^1".into(),
            optional: true,
        }];
        registry
            .register(m, factory(Arc::new(Mutex::new(vec![])), vec![]))
            .await
            .unwrap();
        registry.start("solo").await.unwrap();
        assert_eq!(registry.state("solo").await, Some(PluginState::Started));
    }
}
