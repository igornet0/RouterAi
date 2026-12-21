//! Phase 6 API integration tests: persisted plugin / skill enable flags over
//! HTTP, `/api/v1/plugins` enabled flag, `/api/v1/settings` MCP + LSP views
//! (token redaction), and the default IDE agent seeing plugin and MCP tools
//! through the normal run loop + approval gate.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{json, Value};
use universal_ai::{ModelCapabilities, ModelId, ModelInfo, ProviderId};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use routerai::Store;

use super::tests::{assert_envelope, Harness, TestApp, TOKEN};

const CHAT_PATH: &str = "/chat/completions";

fn chat_model(id: &str) -> ModelInfo {
    ModelInfo {
        id: ModelId::new(id),
        provider: ProviderId::new("deepseek"),
        name: None,
        context_window: None,
        max_output_tokens: None,
        capabilities: ModelCapabilities::chat_default(),
        pricing: None,
    }
}

fn sse_response(chunks: &[Value]) -> ResponseTemplate {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str("data: ");
        body.push_str(&chunk.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn text_chunk(text: &str) -> Value {
    json!({ "choices": [{ "index": 0, "delta": { "content": text } }], "usage": null })
}

fn usage_chunk(prompt: u64, completion: u64) -> Value {
    json!({
        "choices": [],
        "usage": {
            "prompt_tokens": prompt,
            "completion_tokens": completion,
            "total_tokens": prompt + completion,
        }
    })
}

fn tool_call_chunk(id: &str, name: &str, arguments: &Value) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments.to_string() }
                }]
            }
        }]
    })
}

fn tool_finish_chunk() -> Value {
    json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]})
}

/// Chat mock that answers with a single tool call on the first turn of every
/// run and with text once a tool result is present in the conversation.
async fn mount_tool_then_text(server: &MockServer, call_id: &str, tool: &str, args: &Value) {
    let call_id = call_id.to_string();
    let tool = tool.to_string();
    let args = args.clone();
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(move |req: &Request| {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let has_tool_result = body["messages"]
                .as_array()
                .map(|m| m.iter().any(|m| m["role"] == "tool"))
                .unwrap_or(false);
            if has_tool_result {
                return sse_response(&[text_chunk("Готово."), usage_chunk(20, 4)]);
            }
            sse_response(&[
                tool_call_chunk(&call_id, &tool, &args),
                tool_finish_chunk(),
                usage_chunk(10, 5),
            ])
        })
        .mount(server)
        .await;
}

/// Chat mock that records the `tool` names offered to the model in each
/// request and answers with plain text (no tool call).
async fn mount_capture_tools(server: &MockServer) -> Arc<tokio::sync::Mutex<Vec<Vec<String>>>> {
    let captured = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(move |req: &Request| {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let names: Vec<String> = body["tools"]
                .as_array()
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if let Ok(mut guard) = sink.try_lock() {
                guard.push(names);
            }
            sse_response(&[text_chunk("ok"), usage_chunk(5, 2)])
        })
        .mount(server)
        .await;
    captured
}

async fn app_with_server(server: &MockServer) -> TestApp {
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.build().await
}

async fn create_project(app: &TestApp, root: &std::path::Path) -> String {
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "name": "Demo", "root_path": root.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn create_session(app: &TestApp, extra: Value) -> String {
    let mut body = json!({ "title": "Phase 6 test" });
    if let (Some(target), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
    let (status, body) = app.auth(Method::POST, "/api/v1/sessions", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn start_run(app: &TestApp, session_id: &str, content: &str) -> String {
    let (status, body) = app
        .auth(
            Method::POST,
            &format!("/api/v1/sessions/{session_id}/runs"),
            Some(json!({ "message": { "content": content, "attachments": [] } })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    body["run_id"].as_str().unwrap().to_string()
}

async fn get_run(app: &TestApp, run_id: &str) -> Value {
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/runs/{run_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn list_requests(app: &TestApp, query: &str) -> Vec<Value> {
    let (status, body) = app
        .auth(
            Method::GET,
            &format!("/api/v1/permissions/requests{query}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["requests"].as_array().unwrap().clone()
}

async fn wait_run_status(app: &TestApp, run_id: &str, wanted: &[&str]) -> Value {
    for _ in 0..400 {
        let run = get_run(app, run_id).await;
        if wanted.contains(&run["status"].as_str().unwrap_or_default()) {
            return run;
        }
        if wanted.contains(&"waiting_for_permission") {
            let pending = list_requests(app, "?status=pending").await;
            if pending.iter().any(|r| r["run_id"] == run_id) {
                return run;
            }
        }
        if ["completed", "failed", "cancelled", "timed_out"]
            .contains(&run["status"].as_str().unwrap_or_default())
        {
            panic!(
                "run {run_id} terminated with {} while waiting for {wanted:?}: {run}",
                run["status"]
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "run {run_id} did not reach {wanted:?}: {}",
        get_run(app, run_id).await
    );
}

async fn wait_terminal(app: &TestApp, run_id: &str) -> Value {
    wait_run_status(
        app,
        run_id,
        &["completed", "failed", "cancelled", "timed_out"],
    )
    .await
}

async fn wait_pending_request(app: &TestApp, run_id: &str) -> Value {
    for _ in 0..400 {
        let pending = list_requests(app, "?status=pending").await;
        if let Some(request) = pending.iter().find(|r| r["run_id"] == run_id) {
            return request.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no pending permission request for run {run_id}");
}

async fn approve(app: &TestApp, request_id: &str, mode: &str) -> (StatusCode, Value) {
    app.auth(
        Method::POST,
        &format!("/api/v1/permissions/{request_id}/approve"),
        Some(json!({ "mode": mode })),
    )
    .await
}

fn plugin_enabled_flag(plugins_body: &Value, id: &str) -> Option<bool> {
    plugins_body["plugins"]
        .as_array()?
        .iter()
        .find(|p| p["manifest"]["id"] == id)
        .and_then(|p| p["enabled"].as_bool())
}

// ---------------------------------------------------------------------------
// Plugin / skill enable flags
// ---------------------------------------------------------------------------

#[tokio::test]
async fn plugin_enable_disable_routes_persist_and_update_tools() {
    // Restart 1: the harness runtime autostarts the `it.tools` plugin, which
    // exposes `it.echo` and persists the default `true` flag at startup.
    let mut harness = Harness::new();
    harness.with_ai = false;
    // Enable auth so this test can also check the admin route stays behind it.
    harness.auth_enabled = true;
    harness.token = Some(TOKEN.to_string());
    let dir = harness.dir.clone();
    let workspace = harness.workspace.clone();
    let app1 = harness.build().await;

    let (status, plugins) = app1.auth(Method::GET, "/api/v1/plugins", None).await;
    assert_eq!(status, StatusCode::OK, "{plugins}");
    assert_eq!(
        plugin_enabled_flag(&plugins, "it.tools"),
        Some(true),
        "{plugins}"
    );

    // Disable: 200, plugin stopped, its tool disappears from /api/v1/tools.
    let (status, body) = app1
        .auth(Method::POST, "/api/v1/plugins/it.tools/disable", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false, "{body}");
    assert_eq!(body["plugin"]["id"], "it.tools");
    let (status, plugins) = app1.auth(Method::GET, "/api/v1/plugins", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        plugin_enabled_flag(&plugins, "it.tools"),
        Some(false),
        "{plugins}"
    );
    let (_, tools) = app1.auth(Method::GET, "/api/v1/tools", None).await;
    assert!(
        !tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "it.echo"),
        "disabled plugin tool hidden: {tools}"
    );

    // Unknown plugin → 404 error envelope.
    let (status, body) = app1
        .auth(Method::POST, "/api/v1/plugins/no.such/disable", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "PLUGIN_NOT_FOUND");
    let (status, body) = app1
        .auth(Method::POST, "/api/v1/plugins/no.such/enable", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "PLUGIN_NOT_FOUND");

    // Unauthenticated admin call stays behind the auth middleware.
    let (status, _, body) = app1
        .request(Method::POST, "/api/v1/plugins/it.tools/enable", None, &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // "Restart" with a second runtime on the same SQLite database: the
    // persisted `false` flag wins over autostart.
    let data = dir.join("data");
    let db_path = data.join("routerai.db");
    let store = Arc::new(
        routerai::SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display()))
            .await
            .unwrap(),
    );
    let runtime2 = Arc::new(
        routerai::RouterRuntime::builder()
            .store(store.clone() as Arc<dyn routerai::Store>)
            .security_policy(routerai::SecurityPolicy::trusted())
            .plugin(
                routerai::PluginManifest::new("it.tools", "Integration tools", "1.0.0"),
                Arc::new(super::tests::TestPluginFactory),
            )
            .autostart_plugins(true)
            .workspace_root(Some(workspace.clone()))
            .build()
            .await
            .unwrap(),
    );
    assert_eq!(runtime2.plugin_enabled("it.tools").await, Some(false));
    assert!(runtime2.plugin_tool_ids().await.is_empty());

    // After "restart" the disabled plugin's tool is gone from the shared tool
    // registry (and therefore from every executor/agent) while the static
    // tools remain.
    let tools_after = runtime2.tools().list().await;
    assert!(
        tools_after.iter().all(|t| t.id != "it.echo"),
        "disabled plugin tool hidden: {tools_after:?}"
    );
    assert!(tools_after.iter().any(|t| t.id == "json.echo"));

    let app2 = super::tests::build_test_app_over_runtime(runtime2.clone(), &data).await;
    let (_, tools) = app2.auth(Method::GET, "/api/v1/tools", None).await;
    assert!(
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["id"] != "it.echo"),
        "disabled plugin tool hidden after restart: {tools}"
    );

    // Enable over HTTP: 200, tool visible again, flag persisted as true.
    let (status, body) = app2
        .auth(Method::POST, "/api/v1/plugins/it.tools/enable", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], true, "{body}");
    let (_, tools) = app2.auth(Method::GET, "/api/v1/tools", None).await;
    assert!(
        tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == "it.echo"),
        "re-enabled plugin tool listed: {tools}"
    );
    assert_eq!(
        store
            .get_setting(&routerai::RouterRuntime::plugin_enabled_key("it.tools"))
            .await
            .unwrap()
            .as_deref(),
        Some("true")
    );
    drop(app2);
    drop(app1);
}

#[tokio::test]
async fn skill_enable_disable_routes_persist_and_404_for_unknown() {
    let mut harness = Harness::new();
    harness.with_ai = false;
    let dir = harness.dir.clone();
    let app = harness.build().await;
    let runtime = Arc::clone(&app.runtime);
    let skill = runtime.skills();
    skill
        .register(
            routerai::SkillManifest::new("review", "Review", "1.0.0"),
            None,
        )
        .await
        .unwrap();
    // There is no startup hydration for skills registered after build, so the
    // first flag write is the explicit disable below.
    runtime
        .store()
        .set_setting(
            &routerai::RouterRuntime::skill_enabled_key("review"),
            "true",
        )
        .await
        .unwrap();

    let (status, skills) = app.auth(Method::GET, "/api/v1/skills", None).await;
    assert_eq!(status, StatusCode::OK, "{skills}");
    assert_eq!(skills["skills"][0]["enabled"], true);

    let (status, body) = app
        .auth(Method::POST, "/api/v1/skills/review/disable", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false, "{body}");
    assert_eq!(runtime.skill_enabled("review").await, Some(false));
    let (_, skills) = app.auth(Method::GET, "/api/v1/skills", None).await;
    assert_eq!(skills["skills"][0]["enabled"], false);

    let (status, body) = app
        .auth(Method::POST, "/api/v1/skills/nope/enable", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "SKILL_NOT_FOUND");

    let (status, body) = app
        .auth(Method::POST, "/api/v1/skills/review/enable", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], true, "{body}");
    // Hydrating a fresh runtime seeded by the persisted skill flag applies it.
    let store = Arc::new(
        routerai::SqliteStore::connect(&format!(
            "sqlite://{}?mode=rwc",
            dir.join("data/routerai.db").display()
        ))
        .await
        .unwrap(),
    );
    let restarted = routerai::RouterRuntime::builder()
        .store(store as Arc<dyn routerai::Store>)
        .security_policy(routerai::SecurityPolicy::trusted())
        .skill(
            routerai::SkillManifest::new("review", "Review", "1.0.0"),
            None,
        )
        .build()
        .await
        .unwrap();
    assert_eq!(restarted.skill_enabled("review").await, Some(true));
    restarted
        .store()
        .set_setting(
            &routerai::RouterRuntime::skill_enabled_key("review"),
            "false",
        )
        .await
        .unwrap();
    let restarted2 = routerai::RouterRuntime::builder()
        .store(restarted.store().clone())
        .security_policy(routerai::SecurityPolicy::trusted())
        .skill(
            routerai::SkillManifest::new("review", "Review", "1.0.0"),
            None,
        )
        .build()
        .await
        .unwrap();
    assert_eq!(restarted2.skill_enabled("review").await, Some(false));
}

// ---------------------------------------------------------------------------
// Settings: MCP / LSP views
// ---------------------------------------------------------------------------

#[tokio::test]
async fn settings_expose_mcp_lsp_views_without_tokens() {
    let harness = Harness::new();
    let app = harness.build().await;
    let (status, settings) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["mcp_servers"], json!([]));
    assert_eq!(settings["mcp_statuses"], json!([]));
    assert_eq!(settings["lsp_servers"], json!({}));
    drop(app);

    // A second app whose config carries MCP + LSP servers. The runtime does
    // not connect them (`mcp_connect == false`), so no network I/O happens and
    // `/api/v1/settings` reports them with `"disabled"` / `"not connected"`.
    let mut harness = Harness::new();
    harness.mcp_connect = false;
    harness.mcp_servers = vec![
        routerai_mcp::McpServerConfig::new("crm", "https://mcp.example.com/mcp")
            .with_token("very-secret-token"),
        routerai_mcp::McpServerConfig::new("off", "https://mcp.example.com/off").disabled(),
    ];
    harness.lsp_servers = rtools::diagnostics::lsp::LspServerConfig::parse_env_json(
        r#"{"rs": {"name": "rust-analyzer", "command": ["rust-analyzer"], "timeout_seconds": 7}}"#,
    )
    .unwrap();
    let app = harness.build().await;
    let auth = format!("Bearer {TOKEN}");
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/settings",
            None,
            &[("authorization", &auth)],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = serde_json::to_string(&body).unwrap();
    assert!(
        !raw.contains("very-secret-token"),
        "token leaked in settings: {raw}"
    );

    let servers = body["mcp_servers"].as_array().unwrap();
    assert_eq!(servers.len(), 2);
    let crm = servers.iter().find(|s| s["id"] == "crm").unwrap();
    assert_eq!(crm["url"], "https://mcp.example.com/mcp");
    assert_eq!(crm["has_token"], true);
    assert!(crm.get("token").is_none(), "{crm}");
    assert_eq!(crm["enabled"], true);
    let off = servers.iter().find(|s| s["id"] == "off").unwrap();
    assert_eq!(off["enabled"], false);

    let statuses = body["mcp_statuses"].as_array().unwrap();
    assert_eq!(statuses.len(), 2, "{statuses:?}");
    assert!(
        statuses.iter().all(|s| s["connected"] == false),
        "{statuses:?}"
    );
    let off_status = statuses.iter().find(|s| s["server"] == "off").unwrap();
    assert_eq!(off_status["error"], "disabled");
    let crm_status = statuses.iter().find(|s| s["server"] == "crm").unwrap();
    assert_eq!(crm_status["error"], "not connected");

    let lsp = &body["lsp_servers"]["rs"];
    assert_eq!(lsp["name"], "rust-analyzer");
    assert_eq!(lsp["command"][0], "rust-analyzer");
    assert_eq!(lsp["timeout_seconds"], 7);

    // Health body is unchanged by Phase 6 (no new checks key), schema v4.
    let (status, health) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK, "{health}");
    assert_eq!(health["ok"], true, "{health}");
    let checks = health["checks"].as_object().unwrap();
    for key in ["database", "migrations", "ai_client", "disk", "kill_switch"] {
        assert!(
            checks.contains_key(key),
            "health check {key} missing: {health}"
        );
    }
    assert!(
        !checks.contains_key("mcp"),
        "health checks unchanged: {health}"
    );
    assert_eq!(health["schema_version"], 5);
}

// ---------------------------------------------------------------------------
// Default IDE agent sees plugin + MCP tools through the approval gate
// ---------------------------------------------------------------------------

async fn mount_mcp(server: &MockServer, calls: Arc<AtomicUsize>) {
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(move |req: &Request| {
            let body: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(_) => return ResponseTemplate::new(400),
            };
            let id = body["id"].clone();
            match body["method"].as_str().unwrap_or_default() {
                "initialize" => ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "fake-crm", "version": "1.0.0" }
                    }
                })),
                "notifications/initialized" => ResponseTemplate::new(202),
                "tools/list" => ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "lookup_contact",
                            "description": "Look up a contact by email",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "email": { "type": "string" } },
                                "required": ["email"]
                            }
                        }]
                    }
                })),
                "tools/call" => {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let email = body["params"]["arguments"]["email"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    ResponseTemplate::new(200).set_body_json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("contact: {email}") }],
                            "structuredContent": { "email": email },
                            "isError": false
                        }
                    }))
                }
                _ => ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "not found" }
                })),
            }
        })
        .mount(server)
        .await;
}

#[tokio::test]
async fn default_agent_is_offered_plugin_and_mcp_tools_and_mcp_call_is_gated() {
    let provider = MockServer::start().await;
    let mcp_server = MockServer::start().await;
    let mcp_calls = Arc::new(AtomicUsize::new(0));
    mount_mcp(&mcp_server, Arc::clone(&mcp_calls)).await;

    // First turn of every run: call the MCP tool; after the tool result comes
    // back: final text.
    // Models must emit provider-safe function names (`mcp.crm.tool` → `mcp_crm_tool`).
    mount_tool_then_text(
        &provider,
        "call_mcp_1",
        "mcp_crm_lookup_contact",
        &json!({ "email": "alice@example.com" }),
    )
    .await;

    let mut harness = Harness::new();
    harness.provider_base_url = Some(provider.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.mcp_servers =
        vec![
            routerai_mcp::McpServerConfig::new("crm", "https://mcp.example.com/mcp")
                .with_token("secret-token"),
        ];
    harness.mcp_test_endpoint = Some(mcp_server.uri());
    let app = harness.build().await;

    // The runtime exposes the connected MCP registry + status.
    assert!(app.runtime.mcp().is_some());
    let statuses = app.runtime.mcp_statuses().await;
    assert_eq!(statuses.len(), 1, "{statuses:?}");
    assert!(statuses[0].connected, "{statuses:?}");
    assert_eq!(
        statuses[0].tools,
        vec!["mcp.crm.lookup_contact".to_string()]
    );
    let (status, settings) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(settings["mcp_statuses"][0]["connected"], true, "{settings}");

    // /api/v1/tools lists the static tools, the plugin tool and the MCP tool
    // (network permission → requires approval).
    let (status, tools) = app.auth(Method::GET, "/api/v1/tools", None).await;
    assert_eq!(status, StatusCode::OK, "{tools}");
    let list = tools["tools"].as_array().unwrap();
    let mcp_tool = list
        .iter()
        .find(|t| t["id"] == "mcp.crm.lookup_contact")
        .expect("MCP tool listed");
    assert_eq!(mcp_tool["category"], "mcp");
    assert_eq!(mcp_tool["requires_approval"], true);
    assert!(mcp_tool["permission_names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "network"));
    assert!(list.iter().any(|t| t["id"] == "it.echo"));

    // Run through the default IDE agent: the MCP tool needs `Network`, so the
    // run parks at the approval gate and NO MCP request is sent before the
    // operator approves.
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "Find Alice in the CRM").await;
    wait_run_status(&app, &run_id, &["waiting_for_permission"]).await;
    let pending = wait_pending_request(&app, &run_id).await;
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["tool_id"], "mcp.crm.lookup_contact");
    assert_eq!(pending["permission"], "network");
    assert_eq!(pending["tool_call_id"], "call_mcp_1");
    assert_eq!(
        mcp_calls.load(Ordering::SeqCst),
        0,
        "MCP tool must not run before approval"
    );
    let calls_before = mcp_server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| {
            serde_json::from_slice::<Value>(&r.body)
                .ok()
                .and_then(|b| b["method"].as_str().map(|m| m == "tools/call"))
                .unwrap_or(false)
        })
        .count();
    assert_eq!(calls_before, 0, "MCP tool must not run before approval");

    let request_id = pending["id"].as_str().unwrap().to_string();
    let (status, approved) = approve(&app, &request_id, "allow_once").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["request"]["status"], "approved");

    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        mcp_calls.load(Ordering::SeqCst),
        1,
        "MCP tool ran once after approval"
    );

    // The tool result came back to the model and the final text was saved.
    let (status, messages) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/messages"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{messages}");
    let text = messages.to_string();
    assert!(text.contains("contact: alice@example.com"), "{text}");
    assert!(text.contains("Готово."), "{text}");
}

#[tokio::test]
async fn default_agent_is_offered_plugin_tool_and_runs_it_end_to_end() {
    let provider = MockServer::start().await;
    mount_tool_then_text(&provider, "call_echo_1", "it_echo", &json!({ "q": 1 })).await;
    let app = app_with_server(&provider).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "use the plugin tool").await;
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    // The plugin tool ran (its result was passed back to the model, which
    // then finished with text).
    let (status, messages) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/messages"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{messages}");
    let text = messages.to_string();
    assert!(text.contains("plugin_echo"), "{text}");
    assert!(text.contains("Готово."), "{text}");
}

#[tokio::test]
async fn default_agent_run_never_calls_unconnected_mcp_tools() {
    let provider = MockServer::start().await;
    let captured = mount_capture_tools(&provider).await;
    let app = app_with_server(&provider).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "list what you can do").await;
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    let offered = captured.lock().await;
    assert!(!offered.is_empty());
    let names = &offered[0];
    assert!(
        names.iter().any(|n| n == "it_echo"),
        "plugin tool offered: {names:?}"
    );
    assert!(
        names.iter().any(|n| n == "fs_read"),
        "rtools offered: {names:?}"
    );
    assert!(
        names.iter().all(|n| !n.starts_with("mcp")),
        "no MCP tools when no server is configured: {names:?}"
    );
}
