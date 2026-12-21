//! Phase 6 core tests: persisted agent state / memory (write-through +
//! hydration), persisted plugin / skill enable flags, default-agent visibility
//! of plugin and MCP tools, and MCP tool authorization / execution through the
//! central `ToolExecutor` + `routerai-mcp` adapter.

#![cfg(feature = "sqlite")]

use std::sync::Arc;

use async_trait::async_trait;
use routerai::ide::IdeConfig;
use routerai::{
    published_agent, Agent, AgentState, ErrorCode, Permission, Permissions, Plugin,
    PluginCallContext, PluginFactory, PluginManifest, PluginState, PluginToolContribution,
    PluginToolHandler, RouterRuntime, SecurityPolicy, SkillManifest, SqliteStore, Store,
    UnifiedError, SCHEMA_VERSION,
};
use routerai_mcp::{McpRegistry, McpServerConfig};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> Self {
        let raw = std::env::temp_dir().join(format!("routerai-p6-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&raw).unwrap();
        Self(std::fs::canonicalize(&raw).unwrap())
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn sqlite_store(dir: &std::path::Path) -> Arc<SqliteStore> {
    let db = dir.join("routerai.db");
    Arc::new(
        SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db.display()))
            .await
            .unwrap(),
    )
}

struct EchoTool;

#[async_trait]
impl PluginToolHandler for EchoTool {
    async fn call(&self, _ctx: &PluginCallContext, input: Value) -> Result<Value, UnifiedError> {
        Ok(json!({ "plugin_echo": input }))
    }
}

struct DemoPlugin {
    manifest: PluginManifest,
}

#[async_trait]
impl Plugin for DemoPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn tools(&self) -> Vec<PluginToolContribution> {
        vec![PluginToolContribution {
            id: "demo.echo".into(),
            name: "Demo echo".into(),
            description: "Echo input from a plugin".into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            permissions: Permissions::none(),
            handler: Arc::new(EchoTool),
        }]
    }
}

struct DemoFactory {
    manifest: PluginManifest,
}

#[async_trait]
impl PluginFactory for DemoFactory {
    async fn create(
        &self,
        _manifest: Arc<PluginManifest>,
    ) -> Result<Box<dyn Plugin>, UnifiedError> {
        Ok(Box::new(DemoPlugin {
            manifest: self.manifest.clone(),
        }))
    }
}

fn demo_plugin() -> (PluginManifest, Arc<DemoFactory>) {
    let manifest = PluginManifest::new("demo.tools", "Demo tools", "1.0.0");
    let factory = Arc::new(DemoFactory {
        manifest: manifest.clone(),
    });
    (manifest, factory)
}

fn review_skill() -> SkillManifest {
    let mut skill = SkillManifest::new("review", "Review", "1.0.0");
    skill.description = "Review code changes".into();
    skill.instructions = Some("Always check for panics before answering.".into());
    skill.allowed_tools = vec!["demo.echo".into()];
    skill.permissions = Permissions::from_iter([Permission::Ai]);
    skill
}

// ---------------------------------------------------------------------------
// (a) Persisted agent state and memory
// ---------------------------------------------------------------------------

#[tokio::test]
async fn state_and_memory_are_write_through_and_hydrated_on_restart() {
    let dir = TempDir::new();
    let store = sqlite_store(dir.path()).await;
    assert_eq!(store.schema_version().await.unwrap(), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 5);

    let agent = published_agent("stateful", "You are stateful.");
    let agent_id = agent.id.clone();
    store.save_agent(&agent).await.unwrap();

    // First process: write a state document and two memory items.
    let runtime = RouterRuntime::builder()
        .store(Arc::clone(&store) as Arc<dyn Store>)
        .security_policy(SecurityPolicy::trusted())
        .build()
        .await
        .unwrap();
    assert!(runtime.state().store().is_some());
    assert!(runtime.memory().store().is_some());

    let mut doc = AgentState::new(agent_id.clone(), "customer-42");
    doc.data = json!({ "plan": "pro", "turns": 3 });
    runtime.state().upsert(doc).await.unwrap();
    let mut other = AgentState::new(agent_id.clone(), "customer-7");
    other.data = json!({ "plan": "free" });
    runtime.state().upsert(other).await.unwrap();

    let item_a = runtime
        .memory()
        .add(
            agent_id.clone(),
            "prefers concise answers",
            Some("customer-42".into()),
            vec!["style".into()],
        )
        .await
        .unwrap();
    let item_b = runtime
        .memory()
        .add(agent_id.clone(), "works in Rust", None, vec![])
        .await
        .unwrap();

    // Second process against the same database: hydrate_from_store() must
    // bring state and memory back without any re-write.
    let restarted = RouterRuntime::builder()
        .store(Arc::clone(&store) as Arc<dyn Store>)
        .security_policy(SecurityPolicy::trusted())
        .build()
        .await
        .unwrap();

    let loaded = restarted
        .state()
        .get(&agent_id, "customer-42")
        .await
        .expect("state hydrated");
    assert_eq!(loaded.data["plan"], "pro");
    assert_eq!(loaded.data["turns"], 3);
    let all_states = restarted.state().list_for_agent(&agent_id).await;
    assert_eq!(all_states.len(), 2);
    assert!(all_states
        .iter()
        .any(|s| s.subject_id == "customer-7" && s.data["plan"] == "free"));

    let all_items = restarted.memory().list(&agent_id, None).await;
    assert_eq!(all_items.len(), 2);
    let scoped = restarted
        .memory()
        .list(&agent_id, Some("customer-42"))
        .await;
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].id, item_a.id);
    assert_eq!(scoped[0].content, "prefers concise answers");
    assert_eq!(scoped[0].tags, vec!["style".to_string()]);
    let unscoped = restarted
        .memory()
        .list(&agent_id, Some("missing-subject"))
        .await;
    assert!(unscoped.is_empty());
    assert!(all_items.iter().any(|item| item.id == item_b.id));

    // Mutations in the second process persist as well.
    let mut updated = loaded;
    updated.data = json!({ "plan": "enterprise" });
    restarted.state().upsert(updated).await.unwrap();
    assert!(restarted
        .state()
        .delete(&agent_id, "customer-7")
        .await
        .unwrap());
    assert!(restarted.memory().remove(&item_b.id).await);
    assert!(!restarted.memory().remove(&item_b.id).await);

    let third = RouterRuntime::builder()
        .store(Arc::clone(&store) as Arc<dyn Store>)
        .security_policy(SecurityPolicy::trusted())
        .build()
        .await
        .unwrap();
    let reloaded = third
        .state()
        .get(&agent_id, "customer-42")
        .await
        .expect("updated state hydrated");
    assert_eq!(reloaded.data["plan"], "enterprise");
    assert!(third.state().get(&agent_id, "customer-7").await.is_none());
    let items = third.memory().list(&agent_id, None).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, item_a.id);
}

// ---------------------------------------------------------------------------
// (b) Persisted plugin / skill enable flags
// ---------------------------------------------------------------------------

#[tokio::test]
async fn plugin_and_skill_flags_persist_and_apply_on_restart() {
    let dir = TempDir::new();
    let store = sqlite_store(dir.path()).await;
    let (manifest, factory) = demo_plugin();

    let runtime = RouterRuntime::builder()
        .store(Arc::clone(&store) as Arc<dyn Store>)
        .security_policy(SecurityPolicy::trusted())
        .plugin(manifest.clone(), factory.clone())
        .skill(review_skill(), None)
        .autostart_plugins(true)
        .build()
        .await
        .unwrap();

    // Unknown plugins / skills report None.
    assert_eq!(runtime.plugin_enabled("nope").await, None);
    assert_eq!(runtime.skill_enabled("nope").await, None);

    // Fresh state: plugin started, skill enabled, flag defaults persisted.
    assert_eq!(runtime.plugin_enabled("demo.tools").await, Some(true));
    assert_eq!(runtime.skill_enabled("review").await, Some(true));
    assert_eq!(
        store
            .get_setting(&RouterRuntime::plugin_enabled_key("demo.tools"))
            .await
            .unwrap()
            .as_deref(),
        Some("true")
    );
    assert_eq!(
        store
            .get_setting(&RouterRuntime::skill_enabled_key("review"))
            .await
            .unwrap()
            .as_deref(),
        Some("true")
    );
    assert_eq!(
        runtime.plugin_tool_ids().await,
        vec!["demo.echo".to_string()]
    );
    assert!(runtime
        .tools()
        .list()
        .await
        .iter()
        .any(|tool| tool.id == "demo.echo"));

    // Disable both: plugin stops and its tool disappears immediately.
    assert!(!runtime
        .set_plugin_enabled("demo.tools", false)
        .await
        .unwrap());
    assert!(!runtime.set_skill_enabled("review", false).await.unwrap());
    assert_eq!(runtime.plugin_enabled("demo.tools").await, Some(false));
    assert_eq!(
        runtime.plugins().state("demo.tools").await,
        Some(PluginState::Stopped)
    );
    assert_eq!(runtime.skill_enabled("review").await, Some(false));
    assert!(runtime.plugin_tool_ids().await.is_empty());
    assert!(!runtime
        .tools()
        .list()
        .await
        .iter()
        .any(|tool| tool.id == "demo.echo"));
    let mut agent = Agent::new("a", "x");
    agent.tools = vec!["demo.echo".into()];
    agent.permissions = Permissions::from_iter([Permission::Ai]);
    let err = runtime
        .tools()
        .execute_for_agent("demo.echo", json!({}), &agent)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    // Restart: autostart runs, then the persisted `false` flags win.
    let restarted = RouterRuntime::builder()
        .store(Arc::clone(&store) as Arc<dyn Store>)
        .security_policy(SecurityPolicy::trusted())
        .plugin(manifest.clone(), factory.clone())
        .skill(review_skill(), None)
        .autostart_plugins(true)
        .build()
        .await
        .unwrap();
    assert_eq!(restarted.plugin_enabled("demo.tools").await, Some(false));
    assert_eq!(
        restarted.plugins().state("demo.tools").await,
        Some(PluginState::Stopped)
    );
    assert_eq!(restarted.skill_enabled("review").await, Some(false));
    assert!(restarted.plugin_tool_ids().await.is_empty());

    // A disabled skill is not auto-selected and cannot be explicitly activated.
    let mut skill_agent = Agent::new("reviewer", "review things");
    skill_agent.skills = vec!["review".into()];
    skill_agent.auto_select_skill = true;
    skill_agent.permissions = Permissions::from_iter([Permission::Ai, Permission::EventEmit]);
    // Auto-selection simply skips the disabled skill.
    let (activation, _) = restarted
        .plan_skill(&skill_agent, &json!({ "message": "review code changes" }))
        .await
        .unwrap();
    assert!(activation.is_none());
    // Explicit activation (auto-select off) is rejected.
    let mut explicit_agent = skill_agent.clone();
    explicit_agent.auto_select_skill = false;
    let err = restarted
        .plan_skill(
            &explicit_agent,
            &json!({ "message": "review code changes" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SkillDependencyFailed);
    assert!(err.message.contains("disabled"), "{}", err.message);

    // Re-enable through the runtime: persisted as `true` and effective again.
    assert!(restarted
        .set_plugin_enabled("demo.tools", true)
        .await
        .unwrap());
    assert!(restarted.set_skill_enabled("review", true).await.unwrap());
    assert_eq!(restarted.plugin_enabled("demo.tools").await, Some(true));
    assert_eq!(
        restarted.plugin_tool_ids().await,
        vec!["demo.echo".to_string()]
    );
    let out = restarted
        .tools()
        .execute_for_agent("demo.echo", json!({ "z": 9 }), &agent)
        .await
        .unwrap();
    assert_eq!(out["plugin_echo"]["z"], 9);
    let (activation, _) = restarted
        .plan_skill(&skill_agent, &json!({ "message": "review code changes" }))
        .await
        .unwrap();
    assert_eq!(activation.expect("skill re-enabled").skill_id, "review");

    // Setting an unknown plugin fails with NotFound and does not persist.
    let err = restarted
        .set_plugin_enabled("missing.plugin", false)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PluginNotFound);
    let err = restarted
        .set_skill_enabled("missing.skill", false)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SkillNotFound);
    assert!(store
        .get_setting("plugin:missing.plugin:enabled")
        .await
        .unwrap()
        .is_none());
}

// ---------------------------------------------------------------------------
// (c) MCP adapter wired into the central ToolExecutor
// ---------------------------------------------------------------------------

fn mcp_sse(body: Value) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "application/json")
        .set_body_json(body)
}

async fn mount_mcp_server(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(move |req: &Request| {
            let body: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(_) => return ResponseTemplate::new(400),
            };
            let method = body["method"].as_str().unwrap_or_default();
            let id = body["id"].clone();
            match method {
                "initialize" => mcp_sse(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "fake-crm", "version": "1.2.3" }
                    }
                })),
                "notifications/initialized" => ResponseTemplate::new(202),
                "tools/list" => mcp_sse(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [
                            {
                                "name": "lookup_contact",
                                "description": "Look up a contact by email",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": { "email": { "type": "string" } },
                                    "required": ["email"]
                                }
                            },
                            {
                                "name": "explode",
                                "description": "Always fails at the RPC layer",
                                "inputSchema": { "type": "object" }
                            },
                            {
                                "name": "tool_error",
                                "description": "Returns isError=true",
                                "inputSchema": { "type": "object" }
                            }
                        ]
                    }
                })),
                "tools/call" => {
                    let name = body["params"]["name"].as_str().unwrap_or_default();
                    let args = body["params"]["arguments"].clone();
                    match name {
                        "lookup_contact" => {
                            let email = args["email"].as_str().unwrap_or_default().to_string();
                            mcp_sse(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": format!("contact: {email}: Alice") }],
                                    "structuredContent": { "name": "Alice", "email": email },
                                    "isError": false
                                }
                            }))
                        }
                        "tool_error" => mcp_sse(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": "crm unavailable" }],
                                "isError": true
                            }
                        })),
                        "explode" => mcp_sse(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32000, "message": "boom" }
                        })),
                        other => mcp_sse(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32601, "message": format!("unknown tool {other}") }
                        })),
                    }
                }
                _ => mcp_sse(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": format!("unknown method {method}") }
                })),
            }
        })
        .mount(server)
        .await;
}

#[tokio::test]
async fn mcp_tools_register_authorize_and_execute_through_tool_executor() {
    let server = MockServer::start().await;
    mount_mcp_server(&server).await;

    let config = McpServerConfig::new("crm", "https://mcp.example.com/mcp").with_token("secret");
    let registry = McpRegistry::new(SecurityPolicy::trusted()).with_server(config.clone());
    let statuses = registry
        .connect_all_for_test(&[(&config, &format!("{}/mcp", server.uri()))])
        .await;
    assert_eq!(statuses.len(), 1);
    assert!(statuses[0].connected, "{statuses:?}");
    let registry = Arc::new(registry);

    let runtime = RouterRuntime::builder()
        .security_policy(SecurityPolicy::trusted())
        .build()
        .await
        .unwrap();
    // The registry is always attached; with no configured servers it is empty.
    assert!(runtime.mcp().is_some());
    assert!(runtime.mcp_statuses().await.is_empty());

    // The same executor type used by the runtime, with MCP attached.
    let tools = runtime.tools().clone().with_mcp(Arc::clone(&registry));
    let defs = tools.list().await;
    let ids: Vec<&str> = defs.iter().map(|d| d.id.as_str()).collect();
    assert!(ids.contains(&"fs.read"), "static tools still listed");
    for id in [
        "mcp.crm.lookup_contact",
        "mcp.crm.explode",
        "mcp.crm.tool_error",
    ] {
        assert!(ids.contains(&id), "missing {id} in {ids:?}");
    }
    let lookup = defs
        .iter()
        .find(|d| d.id == "mcp.crm.lookup_contact")
        .unwrap();
    assert_eq!(lookup.name, "lookup_contact");
    assert_eq!(lookup.description, "Look up a contact by email");
    assert_eq!(lookup.input_schema["required"][0], "email");
    // MCP tools declare network permission.
    assert!(lookup.permissions.allows(Permission::Network));
    assert!(!lookup.permissions.allows(Permission::Shell));

    // Not on the agent allow-list → permission denied, no HTTP call.
    let mut agent = Agent::new("mcp-agent", "use MCP");
    agent.permissions = Permissions::from_iter([Permission::Ai, Permission::Network]);
    let err = tools
        .execute_for_agent(
            "mcp.crm.lookup_contact",
            json!({ "email": "a@b.c" }),
            &agent,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ToolPermissionDenied);

    // On the allow-list but without Network → permission denied.
    agent.tools = vec!["mcp.crm.lookup_contact".into()];
    let mut no_net = agent.clone();
    no_net.permissions = Permissions::from_iter([Permission::Ai]);
    let err = tools
        .execute_for_agent(
            "mcp.crm.lookup_contact",
            json!({ "email": "a@b.c" }),
            &no_net,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ToolPermissionDenied);

    // Authorized + permitted → executes against the server and returns the
    // normalized MCP result payload.
    let out = tools
        .execute_for_agent(
            "mcp.crm.lookup_contact",
            json!({ "email": "alice@example.com" }),
            &agent,
        )
        .await
        .unwrap();
    assert_eq!(out["is_error"], false);
    assert_eq!(out["tool_id"], "mcp.crm.lookup_contact");
    assert_eq!(out["text"], "contact: alice@example.com: Alice");
    assert_eq!(out["structured"]["name"], "Alice");

    // A tool-level error is surfaced as structured is_error (the run loop
    // records it as a failed tool call with the server message).
    agent.tools.push("mcp.crm.tool_error".into());
    let out = tools
        .execute_for_agent("mcp.crm.tool_error", json!({}), &agent)
        .await
        .unwrap();
    assert_eq!(out["is_error"], true);
    assert_eq!(out["error"], "crm unavailable");

    // A JSON-RPC error maps onto tool_failed.
    agent.tools.push("mcp.crm.explode".into());
    let err = tools
        .execute_for_agent("mcp.crm.explode", json!({}), &agent)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ToolExecutionFailed);
    assert!(err.message.contains("boom"), "{}", err.message);
    assert!(err.message.contains("-32000"), "{}", err.message);

    // Unknown MCP tool id → NotFound.
    agent.tools.push("mcp.crm.does_not_exist".into());
    let err = tools
        .execute_for_agent("mcp.crm.does_not_exist", json!({}), &agent)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    // Static tools are unaffected by the attached MCP registry.
    agent.tools.push("json.echo".into());
    let out = tools
        .execute_for_agent("json.echo", json!({ "hello": "world" }), &agent)
        .await
        .unwrap();
    assert_eq!(out["hello"], "world");
}

#[tokio::test]
async fn mcp_policy_denial_maps_to_permission_denied_without_network() {
    let server = MockServer::start().await;
    mount_mcp_server(&server).await;
    // A loopback URL is rejected by the security policy *before* any request
    // is sent, even with the wire endpoint pointing at the mock server.
    let config = McpServerConfig::new("local", "http://127.0.0.1:9/mcp");
    let registry = McpRegistry::new(SecurityPolicy::trusted()).with_server(config.clone());
    let statuses = registry
        .connect_all_for_test(&[(&config, &format!("{}/mcp", server.uri()))])
        .await;
    assert!(!statuses[0].connected);
    assert!(statuses[0]
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("security policy"));
    assert_eq!(server.received_requests().await.unwrap().len(), 0);

    // A configured-but-unconnected server contributes no tools and calls fail.
    let runtime = RouterRuntime::builder()
        .security_policy(SecurityPolicy::trusted())
        .build()
        .await
        .unwrap();
    let tools = runtime.tools().clone().with_mcp(Arc::new(registry));
    assert!(!tools.list().await.iter().any(|d| d.id.starts_with("mcp.")));
    let mut agent = Agent::new("a", "x");
    agent.tools = vec!["mcp.local.ping".into()];
    agent.permissions = Permissions::from_iter([Permission::Ai, Permission::Network]);
    let err = tools
        .execute_for_agent("mcp.local.ping", json!({}), &agent)
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn builder_mcp_servers_connect_at_build_without_breaking_startup() {
    // Disabled and policy-denied servers never abort `build()`; statuses report
    // why each server is not connected and no tools are registered.
    let runtime = RouterRuntime::builder()
        .security_policy(SecurityPolicy::trusted())
        .mcp_server(McpServerConfig::new("off", "https://mcp.example.com/mcp").disabled())
        .mcp_server(McpServerConfig::new("local", "http://127.0.0.1:9/mcp"))
        .build()
        .await
        .unwrap();
    let mcp = runtime.mcp().expect("MCP registry attached");
    assert_eq!(mcp.server_count(), 2);
    let statuses = runtime.mcp_statuses().await;
    assert_eq!(statuses.len(), 2);
    let off = statuses.iter().find(|s| s.server == "off").unwrap();
    assert!(!off.connected);
    assert_eq!(off.error.as_deref(), Some("disabled"));
    let local = statuses.iter().find(|s| s.server == "local").unwrap();
    assert!(!local.connected);
    let err = local.error.as_deref().unwrap_or_default().to_lowercase();
    assert!(
        err.contains("security policy") || err.contains("policy") || err.contains("denied"),
        "{err}"
    );
    assert!(runtime
        .tools()
        .list()
        .await
        .iter()
        .all(|d| !d.id.starts_with("mcp.")));
}

#[test]
fn ide_config_exposes_public_mcp_and_lsp_views() {
    let dir = TempDir::new();
    let mut config = IdeConfig::new(dir.path());
    assert!(config.mcp_servers.is_empty());
    assert!(config.lsp_servers.is_empty());
    config
        .mcp_servers
        .push(McpServerConfig::new("crm", "https://mcp.example.com/mcp").with_token("top-secret"));
    let lsp = rtools::diagnostics::lsp::LspServerConfig::parse_env_json(
        r#"{"rs": {"name": "rust-analyzer", "command": ["rust-analyzer"]}}"#,
    )
    .unwrap();
    config.lsp_servers = lsp;

    // Serializing the config never leaks MCP tokens.
    let serialized = serde_json::to_string(&config).unwrap();
    assert!(!serialized.contains("top-secret"), "{serialized}");
    assert!(serialized.contains("rust-analyzer"), "{serialized}");

    let public = config.mcp_servers[0].public_json();
    assert_eq!(public["id"], "crm");
    assert_eq!(public["has_token"], true);
    assert!(public.get("token").is_none());
    assert_eq!(config.lsp_servers["rs"].name, "rust-analyzer");
    let lsp_public = config.lsp_servers["rs"].public_json();
    assert_eq!(lsp_public["command"][0], "rust-analyzer");
    assert_eq!(lsp_public["timeout_seconds"], 15);
}
