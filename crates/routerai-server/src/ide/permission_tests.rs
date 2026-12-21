//! Phase 4 integration tests: operator permission endpoints, the approval gate
//! in the run loop, persisted grants, and the rtools security boundary
//! (traversal, symlink escape, secrets, `.git`, out-of-workspace writes, shell
//! allow/deny) exercised end-to-end over the real HTTP router + SQLite store +
//! OpenAI-compatible mock provider.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use routerai_security::{ApprovalMode, PermissionRequestStatus};
use serde_json::{json, Value};
use universal_ai::{ModelCapabilities, ModelId, ModelInfo, ProviderId};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::tests::{assert_envelope, collect_run_stream, Harness, TestApp, TOKEN};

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

/// A streaming chunk that requests a single tool call (complete arguments).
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

/// Mount a chat mock that answers with `first` on the first request and
/// `second` on every later request (two-turn tool-call conversations).
async fn mount_two_turn(server: &MockServer, first: Vec<Value>, second: Vec<Value>) {
    let turns = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&turns);
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(move |_req: &Request| {
            let turn = counter.fetch_add(1, Ordering::SeqCst);
            if turn == 0 {
                sse_response(&first)
            } else {
                sse_response(&second)
            }
        })
        .mount(server)
        .await;
}

/// Chat mock that requests one `fs_write` on the first turn of every run and
/// answers with text once a tool result is present in the conversation. The
/// write path is taken from the last user message: the text after `->`
/// (e.g. `write -> a.txt`), or `g.txt` when absent.
async fn mount_write_once(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(move |req: &Request| {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let messages = body["messages"].as_array();
            let has_tool_result = messages
                .map(|m| m.iter().any(|m| m["role"] == "tool"))
                .unwrap_or(false);
            if has_tool_result {
                return sse_response(&[text_chunk("ok"), usage_chunk(20, 4)]);
            }
            let text = messages
                .and_then(|m| m.iter().rev().find(|m| m["role"] == "user"))
                .and_then(|m| m["content"].as_str())
                .unwrap_or_default();
            let path = text
                .split("->")
                .nth(1)
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .unwrap_or("g.txt")
                .to_string();
            sse_response(&[
                tool_call_chunk(
                    "call_write",
                    "fs_write",
                    &json!({ "path": path, "content": "written" }),
                ),
                tool_finish_chunk(),
                usage_chunk(10, 5),
            ])
        })
        .mount(server)
        .await;
}

async fn app_with_server(server: &MockServer) -> TestApp {
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.build().await
}

/// Like [`app_with_server`], but with the runtime `workspace_root` set to the
/// harness workspace so chat-only sessions (no project) still get a tool
/// workspace.
async fn app_with_workspace(server: &MockServer) -> TestApp {
    let mut harness = Harness::new();
    harness.workspace_root = Some(harness.workspace.clone());
    // A project in a sub-directory so the chat-only fallback (workspace root)
    // and the project workspace are different directories.
    harness.project_dir = harness.workspace.join("proj");
    std::fs::create_dir_all(&harness.project_dir).unwrap();
    harness.provider_base_url = Some(server.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.build().await
}

async fn app_with_timeout(server: &MockServer, timeout_secs: u64) -> TestApp {
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.approval_timeout_secs = Some(timeout_secs);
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
    let mut body = json!({ "title": "Permission test" });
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

async fn get_session(app: &TestApp, session_id: &str) -> Value {
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/sessions/{session_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn wait_run_status(app: &TestApp, run_id: &str, wanted: &[&str]) -> Value {
    for _ in 0..400 {
        let run = get_run(app, run_id).await;
        if wanted.contains(&run["status"].as_str().unwrap_or_default()) {
            return run;
        }
        // A permission wait is reported through the pending request list;
        // neither the run status write nor this poll is instantaneous.
        let waiting_for_permission = wanted.contains(&"waiting_for_permission");
        if waiting_for_permission {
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

async fn collect_run_events(app: &TestApp, run_id: &str) -> Vec<Value> {
    let mut sse = app.sse(&format!("/api/v1/runs/{run_id}/events")).await;
    let out: Vec<Value> = collect_run_stream(&mut sse)
        .await
        .into_iter()
        .map(|block| block.json())
        .collect();
    out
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

async fn deny(app: &TestApp, request_id: &str, reason: Option<&str>) -> (StatusCode, Value) {
    let body = reason.map(|reason| json!({ "reason": reason }));
    app.auth(
        Method::POST,
        &format!("/api/v1/permissions/{request_id}/deny"),
        body,
    )
    .await
}

async fn list_grants(app: &TestApp) -> Vec<Value> {
    let (status, body) = app
        .auth(Method::GET, "/api/v1/permissions/grants", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["grants"].as_array().unwrap().clone()
}

async fn wait_terminal(app: &TestApp, run_id: &str) -> Value {
    wait_run_status(
        app,
        run_id,
        &["completed", "failed", "cancelled", "timed_out"],
    )
    .await
}

fn assistant_message(events: &[Value]) -> String {
    events
        .iter()
        .find(|m| m["role"] == "assistant")
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

// ---------------------------------------------------------------------------
// 1. Default IDE agent + tool catalogue
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tools_endpoint_exposes_rtools_with_permissions_and_approval_flag() {
    let app = Harness::new().build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/tools", None).await;
    assert_eq!(status, StatusCode::OK);
    let tools = body["tools"].as_array().unwrap();
    let by_id = |id: &str| tools.iter().find(|t| t["id"] == id).cloned();

    for expected in [
        "fs.read",
        "fs.write",
        "terminal.start",
        "terminal.execute",
        "git.commit",
        "exec.command",
    ] {
        assert!(by_id(expected).is_some(), "missing tool {expected}");
    }
    let fs_read = by_id("fs.read").unwrap();
    assert!(fs_read["permissions"]["allow"]
        .as_array()
        .unwrap()
        .contains(&json!("fs_read")));
    assert_eq!(fs_read["requires_approval"], true);
    let fs_write = by_id("fs.write").unwrap();
    assert!(fs_write["permissions"]["allow"]
        .as_array()
        .unwrap()
        .contains(&json!("fs_write")));
    assert_eq!(fs_write["requires_approval"], true);
    let echo = by_id("it.echo").unwrap();
    assert_eq!(echo["requires_approval"], false);
    let json_echo = by_id("json.echo").unwrap();
    assert_eq!(json_echo["requires_approval"], false);
    assert!(tools.iter().any(|t| t["id"] == "web.search"));
}

// ---------------------------------------------------------------------------
// 2. Approval flow: allow_once executes the tool once, no grant persisted
// ---------------------------------------------------------------------------

#[tokio::test]
async fn approval_allow_once_executes_tool_and_emits_waiting_and_resolved_events() {
    let server = MockServer::start().await;
    mount_two_turn(
        &server,
        vec![
            tool_call_chunk(
                "call_write_1",
                "fs_write",
                &json!({ "path": "hello.txt", "content": "hello world" }),
            ),
            tool_finish_chunk(),
            usage_chunk(10, 5),
        ],
        vec![text_chunk("Файл записан."), usage_chunk(20, 4)],
    )
    .await;
    let app = app_with_server(&server).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "Создай файл hello.txt").await;

    // Run parks in waiting_for_permission; session reports waiting_permission.
    let waiting = wait_run_status(&app, &run_id, &["waiting_for_permission"]).await;
    assert_eq!(waiting["status"], "waiting_for_permission");
    let session = get_session(&app, &session_id).await;
    assert_eq!(session["status"], "waiting_permission");

    let pending = wait_pending_request(&app, &run_id).await;
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["tool_id"], "fs.write");
    assert_eq!(pending["permission"], "fs_write");
    assert_eq!(pending["session_id"], session_id);
    assert_eq!(pending["project_id"], project_id);
    assert_eq!(pending["tool_call_id"], "call_write_1");
    assert_eq!(pending["resource"]["kind"], "path");
    assert!(pending["resource"]["path"]
        .as_str()
        .unwrap()
        .ends_with("hello.txt"));
    assert_eq!(pending["risk"], "medium");
    assert!(pending["arguments_summary"]
        .as_str()
        .unwrap()
        .contains("hello.txt"));
    assert!(pending["expires_at"].as_str().is_some());
    let request_id = pending["id"].as_str().unwrap().to_string();

    // The tool has not run yet.
    assert!(!app.project_dir.join("hello.txt").exists());

    let (status, approved) = approve(&app, &request_id, "allow_once").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["request"]["status"], "approved");
    assert_eq!(approved["request"]["mode"], "allow_once");
    assert!(approved["request"]["resolved_at"].as_str().is_some());
    assert!(approved["grant"].is_null());
    assert!(list_grants(&app).await.is_empty());

    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        std::fs::read_to_string(app.project_dir.join("hello.txt")).unwrap(),
        "hello world"
    );

    // SSE event log: permission.requested → session.updated(waiting) →
    // permission.resolved → session.updated(running) → tool_call.* → run.completed.
    let events = collect_run_events(&app, &run_id).await;
    let types: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    let requested = types
        .iter()
        .position(|t| *t == "permission.requested")
        .unwrap();
    let resolved = types
        .iter()
        .position(|t| *t == "permission.resolved")
        .unwrap();
    let started = types
        .iter()
        .position(|t| *t == "tool_call.started")
        .unwrap();
    let completed = types
        .iter()
        .position(|t| *t == "tool_call.completed")
        .unwrap();
    // tool_call.started is emitted when the call is announced (before the
    // approval gate parks the run); the tool only runs after the resolution.
    assert!(
        started < requested && requested < resolved && resolved < completed,
        "unexpected order: {types:?}"
    );
    assert_eq!(events[requested]["payload"]["id"], request_id);
    assert_eq!(events[requested]["payload"]["tool_id"], "fs.write");
    assert_eq!(events[requested]["payload"]["tool_call_id"], "call_write_1");
    assert_eq!(events[resolved]["payload"]["request_id"], request_id);
    assert_eq!(events[resolved]["payload"]["decision"], "approved");
    assert_eq!(events[resolved]["payload"]["mode"], "allow_once");
    // Every event of the run is ordered by seq and carries the run identity.
    let seqs: Vec<i64> = events.iter().map(|e| e["seq"].as_i64().unwrap()).collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    assert_eq!(seqs, sorted, "events must be ordered by seq");
    for event in &events {
        assert_eq!(event["run_id"], run_id);
        assert_eq!(event["session_id"], session_id);
        assert!(event["timestamp"].as_str().is_some());
        assert!(event["payload"].is_object());
    }
    let waiting_update = events
        .iter()
        .find(|e| e["type"] == "session.updated" && e["payload"]["status"] == "waiting_permission")
        .expect("session.updated waiting_permission");
    assert_eq!(waiting_update["payload"]["request_id"], request_id);
    assert_eq!(waiting_update["payload"]["run_id"], run_id);
    let running_update = events
        .iter()
        .find(|e| e["type"] == "session.updated" && e["payload"]["status"] == "running")
        .expect("session.updated running");
    assert_eq!(running_update["payload"]["run_id"], run_id);
    assert_eq!(events[completed]["payload"]["status"], "success");

    // Audit log recorded the approval.
    let audit = app.runtime.store().list_audit(50).await.unwrap();
    assert!(audit
        .iter()
        .any(|a| a.action == "permission.approved" && a.detail["request_id"] == request_id));

    // The session returned to idle when the run completed and the final
    // assistant message is persisted.
    let session = get_session(&app, &session_id).await;
    assert_eq!(session["status"], "idle");
    let (_, messages) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/messages"),
            None,
        )
        .await;
    assert_eq!(
        assistant_message(messages["messages"].as_array().unwrap()),
        "Файл записан."
    );
}

// ---------------------------------------------------------------------------
// 3. Deny: tool returns ToolPermissionDenied to the model, run continues
// ---------------------------------------------------------------------------

#[tokio::test]
async fn denial_returns_permission_denied_to_model_and_run_continues() {
    let server = MockServer::start().await;
    mount_two_turn(
        &server,
        vec![
            tool_call_chunk(
                "call_write_deny",
                "fs_write",
                &json!({ "path": "blocked.txt", "content": "no" }),
            ),
            tool_finish_chunk(),
            usage_chunk(10, 5),
        ],
        vec![text_chunk("Не могу записать файл."), usage_chunk(20, 4)],
    )
    .await;
    let app = app_with_server(&server).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "Запиши blocked.txt").await;

    let pending = wait_pending_request(&app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();
    let (status, denied) = deny(&app, &request_id, Some("not allowed by policy")).await;
    assert_eq!(status, StatusCode::OK, "{denied}");
    assert_eq!(denied["request"]["status"], "denied");
    assert_eq!(denied["request"]["reason"], "not allowed by policy");

    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert!(!app.project_dir.join("blocked.txt").exists());

    let events = collect_run_events(&app, &run_id).await;
    let resolved = events
        .iter()
        .find(|e| e["type"] == "permission.resolved")
        .unwrap();
    assert_eq!(resolved["payload"]["decision"], "denied");
    assert_eq!(resolved["payload"]["reason"], "not allowed by policy");
    let tool_completed = events
        .iter()
        .find(|e| e["type"] == "tool_call.completed")
        .unwrap();
    assert_eq!(tool_completed["payload"]["status"], "error");
    let error_text = tool_completed["payload"]["error"].as_str().unwrap();
    assert!(
        error_text.contains("TOOL_PERMISSION_DENIED"),
        "{error_text}"
    );
    assert!(error_text.contains("fs.write"), "{error_text}");
    assert!(error_text.contains("not allowed by policy"), "{error_text}");

    // The model received the ToolPermissionDenied envelope as the tool result.
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2, "model was called again after denial");
    let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
    let tool_message = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .expect("tool result message");
    assert_eq!(tool_message["tool_call_id"], "call_write_deny");
    let tool_payload: Value =
        serde_json::from_str(tool_message["content"].as_str().unwrap()).unwrap();
    let error_message = tool_payload["error"].as_str().unwrap();
    assert!(
        error_message.contains("TOOL_PERMISSION_DENIED"),
        "{error_message}"
    );
    assert!(error_message.contains("fs.write"), "{error_message}");
    assert!(
        error_message.contains("not allowed by policy"),
        "{error_message}"
    );

    // Denial audited; already-resolved request returns 409.
    let audit = app.runtime.store().list_audit(50).await.unwrap();
    assert!(audit
        .iter()
        .any(|a| a.action == "permission.denied" && a.detail["request_id"] == request_id));
    let (status, again) = approve(&app, &request_id, "allow_once").await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_envelope(&again, "CONFLICT");
    let (status, _) = deny(&app, &request_id, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
}

// ---------------------------------------------------------------------------
// 4. allow_session: grant covers a second identical call in the same session
// ---------------------------------------------------------------------------

#[tokio::test]
async fn allow_session_grant_covers_second_call_without_new_prompt() {
    let server = MockServer::start().await;
    mount_write_once(&server).await;
    let app = app_with_server(&server).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "write -> a.txt").await;

    let pending = wait_pending_request(&app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();
    let (status, approved) = approve(&app, &request_id, "allow_session").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let grant = approved["grant"].clone();
    assert_eq!(grant["mode"], "allow_session");
    assert_eq!(grant["session_id"], session_id);
    assert_eq!(grant["permission"], "fs_write");
    assert_eq!(grant["tool_id"], "fs.write");
    assert_eq!(grant["resource_pattern"], "*");
    assert!(grant["project_id"].is_null());
    let grant_id = grant["id"].as_str().unwrap().to_string();
    let grants = list_grants(&app).await;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0]["id"], grant_id);
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        std::fs::read_to_string(app.project_dir.join("a.txt")).unwrap(),
        "written"
    );

    // Second run in the same session writing a different file: the grant
    // matches and the tool executes without another approval request.
    let run_id_2 = start_run(&app, &session_id, "write -> b.txt").await;
    let finished = wait_terminal(&app, &run_id_2).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        std::fs::read_to_string(app.project_dir.join("b.txt")).unwrap(),
        "written"
    );
    assert_eq!(
        list_requests(&app, &format!("?session_id={session_id}"))
            .await
            .len(),
        1,
        "second call must be covered by the session grant"
    );

    // A different session is NOT covered by the session grant.
    let other_session = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id_3 = start_run(&app, &other_session, "write -> c.txt").await;
    wait_run_status(&app, &run_id_3, &["waiting_for_permission"]).await;
    let pending = wait_pending_request(&app, &run_id_3).await;
    assert_eq!(pending["session_id"], other_session);
    assert_eq!(
        pending["resource"]["path"].as_str().unwrap().to_string(),
        app.project_dir.join("c.txt").display().to_string()
    );
    deny(&app, pending["id"].as_str().unwrap(), None).await;
    assert_eq!(wait_terminal(&app, &run_id_3).await["status"], "completed");
    assert!(!app.project_dir.join("c.txt").exists());
}

// ---------------------------------------------------------------------------
// 5. allow_project: grant covers other sessions in the same project only
// ---------------------------------------------------------------------------

#[tokio::test]
async fn allow_project_grant_covers_other_sessions_in_same_project() {
    let server = MockServer::start().await;
    mount_write_once(&server).await;
    let app = app_with_server(&server).await;

    // Project A: the operator approves with allow_project.
    let project_a = app.project_dir.join("proj-a");
    std::fs::create_dir_all(&project_a).unwrap();
    let (status, project) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "name": "A", "root_path": project_a.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_a_id = project["id"].as_str().unwrap().to_string();
    let session_a = create_session(&app, json!({ "project_id": project_a_id })).await;
    let run_id = start_run(&app, &session_a, "write -> a1.txt").await;

    let pending = wait_pending_request(&app, &run_id).await;
    assert_eq!(pending["project_id"], project_a_id);
    let request_id = pending["id"].as_str().unwrap().to_string();
    let (status, approved) = approve(&app, &request_id, "allow_project").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["grant"]["mode"], "allow_project");
    assert_eq!(approved["grant"]["project_id"], project_a_id);
    assert!(approved["grant"]["session_id"].is_null());
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        std::fs::read_to_string(project_a.join("a1.txt")).unwrap(),
        "written"
    );
    assert_eq!(
        list_requests(&app, &format!("?session_id={session_a}"))
            .await
            .len(),
        1
    );

    // Another session in the same project is covered by the project grant.
    let session_b = create_session(&app, json!({ "project_id": project_a_id })).await;
    let run_b = start_run(&app, &session_b, "write -> a2.txt").await;
    let finished = wait_terminal(&app, &run_b).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        list_requests(&app, &format!("?session_id={session_b}"))
            .await
            .len(),
        0
    );
    assert_eq!(
        std::fs::read_to_string(project_a.join("a2.txt")).unwrap(),
        "written"
    );

    // A session in a different project is not covered: it asks again.
    let project_b = app.workspace.join("proj-b");
    std::fs::create_dir_all(&project_b).unwrap();
    let (status, project_b_body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "name": "B", "root_path": project_b.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project_b_body}");
    let project_b_id = project_b_body["id"].as_str().unwrap().to_string();
    let session_c = create_session(&app, json!({ "project_id": project_b_id })).await;
    let run_c = start_run(&app, &session_c, "write -> b1.txt").await;
    wait_run_status(&app, &run_c, &["waiting_for_permission"]).await;
    let pending = wait_pending_request(&app, &run_c).await;
    assert_eq!(pending["project_id"], project_b_id);
    deny(&app, pending["id"].as_str().unwrap(), Some("other project")).await;
    assert_eq!(wait_terminal(&app, &run_c).await["status"], "completed");
    assert!(!project_b.join("b1.txt").exists());
}

// ---------------------------------------------------------------------------
// 6. always: global grant; deleting the grant re-enables the prompt
// ---------------------------------------------------------------------------

#[tokio::test]
async fn always_grant_is_global_and_can_be_deleted() {
    let server = MockServer::start().await;
    mount_write_once(&server).await;
    let app = app_with_server(&server).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "write -> g1.txt").await;
    let pending = wait_pending_request(&app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();
    let (status, approved) = approve(&app, &request_id, "always").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["grant"]["mode"], "always");
    assert!(approved["grant"]["session_id"].is_null());
    assert!(approved["grant"]["project_id"].is_null());
    let grant_id = approved["grant"]["id"].as_str().unwrap().to_string();
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        std::fs::read_to_string(app.project_dir.join("g1.txt")).unwrap(),
        "written"
    );

    // A new session in a different project is covered by the global grant:
    // no permission request is created for it.
    let project_b = app.workspace.join("other-project");
    std::fs::create_dir_all(&project_b).unwrap();
    let (status, project_b_body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "name": "Other", "root_path": project_b.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project_b_body}");
    let project_b_id = project_b_body["id"].as_str().unwrap().to_string();
    let other = create_session(&app, json!({ "project_id": project_b_id })).await;
    let run_other = start_run(&app, &other, "write -> g2.txt").await;
    let finished = wait_terminal(&app, &run_other).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        list_requests(&app, &format!("?session_id={other}"))
            .await
            .len(),
        0
    );
    assert_eq!(
        std::fs::read_to_string(project_b.join("g2.txt")).unwrap(),
        "written"
    );

    // Delete the grant → 200 { deleted: true }, second delete → 404.
    let (status, deleted) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/permissions/grants/{grant_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["deleted"], true);
    assert!(list_grants(&app).await.is_empty());
    let (status, missing) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/permissions/grants/{grant_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_envelope(&missing, "NOT_FOUND");
    let audit = app.runtime.store().list_audit(50).await.unwrap();
    assert!(audit
        .iter()
        .any(|a| a.action == "permission.grant_deleted" && a.detail["grant_id"] == grant_id));

    // The next call asks again.
    let run_again = start_run(&app, &other, "write -> g3.txt").await;
    wait_run_status(&app, &run_again, &["waiting_for_permission"]).await;
    let pending = wait_pending_request(&app, &run_again).await;
    deny(&app, pending["id"].as_str().unwrap(), None).await;
    assert_eq!(wait_terminal(&app, &run_again).await["status"], "completed");
    assert!(!project_b.join("g3.txt").exists());
}

// ---------------------------------------------------------------------------
// 7. Request validation, timeout and cancel-while-waiting
// ---------------------------------------------------------------------------

#[tokio::test]
async fn permission_endpoints_validate_input_and_report_conflicts() {
    let server = MockServer::start().await;
    // Each run requests one write (tool result present → final text answer).
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(|req: &Request| {
            let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let has_tool_result = body["messages"]
                .as_array()
                .map(|m| m.iter().any(|m| m["role"] == "tool"))
                .unwrap_or(false);
            if has_tool_result {
                sse_response(&[text_chunk("ok"), usage_chunk(20, 4)])
            } else {
                sse_response(&[
                    tool_call_chunk(
                        "call_val_1",
                        "fs_write",
                        &json!({ "path": "v.txt", "content": "x" }),
                    ),
                    tool_finish_chunk(),
                    usage_chunk(10, 5),
                ])
            }
        })
        .mount(&server)
        .await;
    let app = app_with_workspace(&server).await;
    // Chat-only session (no project) with the runtime workspace root available:
    // the write is gated and allow_project must be rejected (400).
    let session_id = create_session(&app, json!({})).await;
    let run_id = start_run(&app, &session_id, "Запиши v.txt").await;
    let pending = wait_pending_request(&app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();
    assert_eq!(
        pending["resource"]["path"].as_str().unwrap(),
        app.workspace.join("v.txt").display().to_string()
    );

    // Empty body on approve defaults to allow_once.
    let (status, approved) = app
        .auth(
            Method::POST,
            &format!("/api/v1/permissions/{request_id}/approve"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["request"]["mode"], "allow_once");
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert_eq!(
        std::fs::read_to_string(app.workspace.join("v.txt")).unwrap(),
        "x"
    );

    // Validation errors on a fresh pending request.
    let run_id_2 = start_run(&app, &session_id, "Запиши v.txt ещё").await;
    let pending = wait_pending_request(&app, &run_id_2).await;
    let request_id = pending["id"].as_str().unwrap().to_string();

    let (status, body) = approve(&app, &request_id, "ask").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let (status, body) = approve(&app, &request_id, "bogus").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = approve(&app, &request_id, "allow_project").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("allow_project"));
    let (status, body) = approve(&app, "perm_missing", "allow_once").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");
    let (status, body) = app
        .auth(
            Method::GET,
            "/api/v1/permissions/requests?status=nope",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Malformed JSON body on deny uses the envelope.
    let (status, _, body) = app
        .request(
            Method::POST,
            &format!("/api/v1/permissions/{request_id}/deny"),
            None,
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    // No body + no Content-Type: deny succeeds without a reason.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["request"]["status"], "denied");
    assert_eq!(wait_terminal(&app, &run_id_2).await["status"], "completed");

    // Filter by status + session returns the resolved request; empty status matches nothing.
    let all = list_requests(&app, &format!("?session_id={session_id}")).await;
    assert_eq!(all.len(), 2);
    let approved_only = list_requests(&app, "?status=approved").await;
    assert_eq!(approved_only.len(), 1);
    assert_eq!(approved_only[0]["id"], approved["request"]["id"]);
    let expired = list_requests(&app, "?status=expired").await;
    assert!(expired.is_empty());
}

#[tokio::test]
async fn approval_timeout_expires_request_and_returns_permission_denied() {
    let server = MockServer::start().await;
    mount_two_turn(
        &server,
        vec![
            tool_call_chunk(
                "call_timeout_1",
                "fs_write",
                &json!({ "path": "t.txt", "content": "late" }),
            ),
            tool_finish_chunk(),
            usage_chunk(10, 5),
        ],
        vec![text_chunk("Время вышло."), usage_chunk(20, 4)],
    )
    .await;
    let app = app_with_timeout(&server, 1).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "Запиши t.txt").await;

    let pending = wait_pending_request(&app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    assert!(!app.project_dir.join("t.txt").exists());

    let (_, body) = app
        .auth(
            Method::GET,
            &format!("/api/v1/permissions/requests?status=expired&session_id={session_id}"),
            None,
        )
        .await;
    let expired = body["requests"].as_array().unwrap();
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0]["id"], request_id);
    assert_eq!(expired[0]["status"], "expired");
    assert_eq!(expired[0]["reason"], "approval timeout");

    // Late approval is a conflict.
    let (status, body) = approve(&app, &request_id, "allow_once").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_envelope(&body, "CONFLICT");

    // Events: permission.resolved(expired) and the tool error.
    let events = collect_run_events(&app, &run_id).await;
    let resolved = events
        .iter()
        .find(|e| e["type"] == "permission.resolved")
        .unwrap();
    assert_eq!(resolved["payload"]["decision"], "expired");
    let tool_error = events
        .iter()
        .find(|e| e["type"] == "tool_call.completed")
        .unwrap()["payload"]["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        tool_error.contains("TOOL_PERMISSION_DENIED"),
        "{tool_error}"
    );
    assert!(tool_error.contains("fs.write"), "{tool_error}");
    assert!(tool_error.contains("expired"), "{tool_error}");

    let audit = app.runtime.store().list_audit(50).await.unwrap();
    assert!(audit
        .iter()
        .any(|a| a.action == "permission.expired" && a.detail["request_id"] == request_id));
}

#[tokio::test]
async fn cancel_while_waiting_for_permission_cancels_request_and_run() {
    let server = MockServer::start().await;
    mount_two_turn(
        &server,
        vec![
            tool_call_chunk(
                "call_cancel_1",
                "fs_write",
                &json!({ "path": "c.txt", "content": "never" }),
            ),
            tool_finish_chunk(),
            usage_chunk(10, 5),
        ],
        vec![text_chunk("ok"), usage_chunk(20, 4)],
    )
    .await;
    let app = app_with_server(&server).await;
    let project_id = create_project(&app, &app.project_dir).await;
    let session_id = create_session(&app, json!({ "project_id": project_id })).await;
    let run_id = start_run(&app, &session_id, "Запиши c.txt").await;
    let pending = wait_pending_request(&app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();

    let (status, cancelled) = app
        .auth(Method::POST, &format!("/api/v1/runs/{run_id}/cancel"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["cancelled"], true);
    let finished = wait_terminal(&app, &run_id).await;
    assert_eq!(finished["status"], "cancelled", "{finished}");
    assert!(!app.project_dir.join("c.txt").exists());

    let (_, body) = app
        .auth(
            Method::GET,
            &format!("/api/v1/permissions/requests?status=cancelled&session_id={session_id}"),
            None,
        )
        .await;
    let cancelled_requests = body["requests"].as_array().unwrap();
    assert_eq!(cancelled_requests.len(), 1);
    assert_eq!(cancelled_requests[0]["id"], request_id);
    assert_eq!(cancelled_requests[0]["reason"], "run cancelled");
    let audit = app.runtime.store().list_audit(50).await.unwrap();
    assert!(audit
        .iter()
        .any(|a| a.action == "permission.cancelled" && a.detail["request_id"] == request_id));
    // Late approval → conflict.
    let (status, _) = approve(&app, &request_id, "allow_once").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

// ---------------------------------------------------------------------------
// 8. Security boundary exercised through the real tools
// ---------------------------------------------------------------------------

/// Run a tool call through the full run loop, approving it once, and return
/// the `tool_call.completed` payload.
async fn run_tool_call(
    app: &TestApp,
    project_dir: &std::path::Path,
    call_id: &str,
    tool_name: &str,
    _arguments: Value,
) -> Value {
    let project_id = create_project(app, project_dir).await;
    let session_id = create_session(app, json!({ "project_id": project_id })).await;
    let run_id = start_run(app, &session_id, "run the tool").await;
    let pending = wait_pending_request(app, &run_id).await;
    let request_id = pending["id"].as_str().unwrap().to_string();
    let (status, approved) = approve(app, &request_id, "allow_once").await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    let finished = wait_terminal(app, &run_id).await;
    assert_eq!(finished["status"], "completed", "{finished}");
    let events = collect_run_events(app, &run_id).await;
    let completed = events
        .iter()
        .find(|e| e["type"] == "tool_call.completed")
        .unwrap_or_else(|| panic!("no tool_call.completed for {tool_name}"));
    assert_eq!(completed["payload"]["tool_call_id"], call_id);
    completed["payload"].clone()
}

async fn app_with_tool_call(
    server: &MockServer,
    call_id: &str,
    tool_name: &str,
    arguments: Value,
) -> TestApp {
    mount_two_turn(
        server,
        vec![
            tool_call_chunk(call_id, tool_name, &arguments),
            tool_finish_chunk(),
            usage_chunk(10, 5),
        ],
        vec![text_chunk("done"), usage_chunk(20, 4)],
    )
    .await;
    app_with_server(server).await
}

#[tokio::test]
async fn fs_tools_block_traversal_symlink_escape_secrets_git_and_outside_writes() {
    let server = MockServer::start().await;
    let app = app_with_tool_call(
        &server,
        "call_sec_1",
        "fs_write",
        json!({ "path": "../escape.txt", "content": "nope" }),
    )
    .await;
    let outcome = run_tool_call(
        &app,
        &app.project_dir,
        "call_sec_1",
        "fs_write",
        json!({ "path": "../escape.txt", "content": "nope" }),
    )
    .await;
    assert_eq!(outcome["status"], "error", "{outcome}");
    assert!(!app.workspace.join("escape.txt").exists());

    // Symlink inside the project pointing outside the workspace.
    let outside = app.dir.join("outside.txt");
    std::fs::write(&outside, "outside secret").unwrap();
    #[cfg(unix)]
    {
        let link = app.project_dir.join("link-out");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
    }
    let server2 = MockServer::start().await;
    let app2 = app_with_tool_call(
        &server2,
        "call_sec_2",
        "fs_read",
        json!({ "path": "link-out" }),
    )
    .await;
    let link_path = app2.project_dir.join("link-out");
    if !link_path.exists() {
        std::fs::write(&link_path, "outside secret").unwrap();
    }
    #[cfg(unix)]
    {
        std::fs::remove_file(&link_path).unwrap();
        std::os::unix::fs::symlink(&outside, &link_path).unwrap();
        let outcome = run_tool_call(
            &app2,
            &app2.project_dir,
            "call_sec_2",
            "fs_read",
            json!({ "path": "link-out" }),
        )
        .await;
        assert_eq!(
            outcome["status"], "error",
            "symlink escape must fail: {outcome}"
        );
        assert!(
            !outcome["output"]
                .as_str()
                .unwrap_or_default()
                .contains("outside secret"),
            "{outcome}"
        );
    }

    // Secret file inside the workspace.
    let server3 = MockServer::start().await;
    let app3 =
        app_with_tool_call(&server3, "call_sec_3", "fs_read", json!({ "path": ".env" })).await;
    std::fs::write(app3.project_dir.join(".env"), "API_KEY=supersecret").unwrap();
    let outcome = run_tool_call(
        &app3,
        &app3.project_dir,
        "call_sec_3",
        "fs_read",
        json!({ "path": ".env" }),
    )
    .await;
    assert_eq!(
        outcome["status"], "error",
        "secret file must be blocked: {outcome}"
    );
    assert!(!outcome["output"]
        .as_str()
        .unwrap_or_default()
        .contains("supersecret"));

    // `.git` write protection.
    let server4 = MockServer::start().await;
    let app4 = app_with_tool_call(
        &server4,
        "call_sec_4",
        "fs_write",
        json!({ "path": ".git/config", "content": "evil" }),
    )
    .await;
    std::fs::create_dir_all(app4.project_dir.join(".git")).unwrap();
    let outcome = run_tool_call(
        &app4,
        &app4.project_dir,
        "call_sec_4",
        "fs_write",
        json!({ "path": ".git/config", "content": "evil" }),
    )
    .await;
    assert_eq!(
        outcome["status"], "error",
        ".git writes must be blocked: {outcome}"
    );

    // Absolute path outside the workspace.
    let server5 = MockServer::start().await;
    let target = app.dir.join("abs-escape.txt");
    let args = json!({ "path": target.display().to_string(), "content": "nope" });
    let app5 = app_with_tool_call(&server5, "call_sec_5", "fs_write", args.clone()).await;
    let outcome = run_tool_call(&app5, &app5.project_dir, "call_sec_5", "fs_write", args).await;
    assert_eq!(
        outcome["status"], "error",
        "absolute outside path must be blocked: {outcome}"
    );
    assert!(!target.exists());

    // A legitimate write still succeeds.
    let server6 = MockServer::start().await;
    let args = json!({ "path": "src/ok.txt", "content": "fine", "create_dirs": true });
    let app6 = app_with_tool_call(&server6, "call_sec_6", "fs_write", args.clone()).await;
    let outcome = run_tool_call(&app6, &app6.project_dir, "call_sec_6", "fs_write", args).await;
    assert_eq!(outcome["status"], "success", "{outcome}");
    assert_eq!(
        std::fs::read_to_string(app6.project_dir.join("src/ok.txt")).unwrap(),
        "fine"
    );
}

#[tokio::test]
async fn shell_tools_enforce_command_guard_and_deny_dangerous_commands() {
    // Denied command: `rm` is not on the agent allow-list.
    let server = MockServer::start().await;
    let args = json!({ "command": ["rm", "-rf", "."] });
    let app = app_with_tool_call(&server, "call_cmd_1", "exec_command", args.clone()).await;
    let outcome = run_tool_call(&app, &app.project_dir, "call_cmd_1", "exec_command", args).await;
    assert_eq!(outcome["status"], "error", "rm must be denied: {outcome}");
    let error = outcome["error"].as_str().unwrap();
    assert!(
        error.contains("not allowed") || error.contains("denied"),
        "{error}"
    );

    // Allowed command runs and returns its output.
    let server2 = MockServer::start().await;
    let args = json!({ "command": ["echo", "routerai-shell-ok"] });
    let app2 = app_with_tool_call(&server2, "call_cmd_2", "exec_command", args.clone()).await;
    let outcome = run_tool_call(&app2, &app2.project_dir, "call_cmd_2", "exec_command", args).await;
    assert_eq!(outcome["status"], "success", "{outcome}");
    assert!(
        outcome["output"]
            .as_str()
            .unwrap()
            .contains("routerai-shell-ok"),
        "{outcome}"
    );

    // Shell injection through an argument of an allowed binary is rejected.
    let server3 = MockServer::start().await;
    let args = json!({ "command": ["echo", "ok; touch pwned"] });
    let app3 = app_with_tool_call(&server3, "call_cmd_3", "exec_command", args.clone()).await;
    let outcome = run_tool_call(&app3, &app3.project_dir, "call_cmd_3", "exec_command", args).await;
    assert_eq!(
        outcome["status"], "error",
        "metacharacter argument must be rejected: {outcome}"
    );
    assert!(!app3.project_dir.join("pwned").exists());
}

#[tokio::test]
async fn terminal_execute_runs_and_terminal_stop_kills_session() {
    let server = MockServer::start().await;
    let args = json!({ "command": ["echo", "terminal-ok"] });
    let app = app_with_tool_call(&server, "call_term_1", "terminal_execute", args.clone()).await;
    let outcome = run_tool_call(
        &app,
        &app.project_dir,
        "call_term_1",
        "terminal_execute",
        args,
    )
    .await;
    assert_eq!(outcome["status"], "success", "{outcome}");
    assert!(
        outcome["output"].as_str().unwrap().contains("terminal-ok"),
        "{outcome}"
    );

    // Long-running session: start, read, stop (whole process group killed).
    let server2 = MockServer::start().await;
    let args = json!({ "command": ["sleep", "30"] });
    let app2 = app_with_tool_call(&server2, "call_term_2", "terminal_start", args.clone()).await;
    let outcome = run_tool_call(
        &app2,
        &app2.project_dir,
        "call_term_2",
        "terminal_start",
        args,
    )
    .await;
    assert_eq!(outcome["status"], "success", "{outcome}");
    let output: Value = serde_json::from_str(outcome["output"].as_str().unwrap()).unwrap();
    let session_id = output["session_id"].as_str().unwrap().to_string();
    assert!(!session_id.is_empty());
    assert!(output["pid"].as_u64().unwrap_or(0) > 0);
    assert_eq!(rtools::terminal::active_session_count(), 1);

    let args = json!({ "session_id": session_id });
    let server3 = MockServer::start().await;
    let app3 = app_with_tool_call(&server3, "call_term_3", "terminal_stop", args.clone()).await;
    let outcome = run_tool_call(
        &app3,
        &app3.project_dir,
        "call_term_3",
        "terminal_stop",
        args,
    )
    .await;
    assert_eq!(outcome["status"], "success", "{outcome}");
    let output: Value = serde_json::from_str(outcome["output"].as_str().unwrap()).unwrap();
    assert_eq!(output["stopped"], true);
    // The global session registry no longer tracks the stopped session.
    assert_eq!(rtools::terminal::active_session_count(), 0);
}

#[tokio::test]
async fn permission_requests_are_scoped_by_auth() {
    // Permission endpoints sit behind the auth middleware when auth is enabled.
    let mut harness = Harness::new();
    harness.auth_enabled = true;
    harness.token = Some(TOKEN.to_string());
    let app = harness.build().await;
    let (status, _, body) = app
        .request(Method::GET, "/api/v1/permissions/requests", None, &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_envelope(&body, "ACCESS_DENIED");
    let (status, _, body) = app
        .request(
            Method::POST,
            "/api/v1/permissions/perm_x/approve",
            Some(json!({ "mode": "allow_once" })),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, _, body) = app
        .request(Method::GET, "/api/v1/permissions/grants", None, &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_envelope(&body, "ACCESS_DENIED");
}

#[tokio::test]
async fn status_parse_roundtrip_matches_wire_names() {
    for status in [
        PermissionRequestStatus::Pending,
        PermissionRequestStatus::Approved,
        PermissionRequestStatus::Denied,
        PermissionRequestStatus::Cancelled,
        PermissionRequestStatus::Expired,
    ] {
        assert_eq!(
            PermissionRequestStatus::parse(status.as_str()),
            Some(status)
        );
    }
    for mode in [
        ApprovalMode::Ask,
        ApprovalMode::AllowOnce,
        ApprovalMode::AllowSession,
        ApprovalMode::AllowProject,
        ApprovalMode::Always,
    ] {
        assert_eq!(ApprovalMode::parse(mode.as_str()), Some(mode));
    }
}
