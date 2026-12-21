//! Phase 3 integration tests: IDE runs over the real HTTP router, SQLite store
//! and an OpenAI-compatible mock provider (wiremock).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use routerai::ide::{Message, MessageRole, MessageStatus};
use routerai::{Agent, SessionId};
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

fn body_of(req: &Request) -> Value {
    serde_json::from_slice(&req.body).unwrap()
}

async fn mount_chat<F>(server: &MockServer, responder: F)
where
    F: wiremock::Respond + Send + Sync + 'static,
{
    Mock::given(method("POST"))
        .and(path(CHAT_PATH))
        .respond_with(responder)
        .mount(server)
        .await;
}

async fn app_with_server(server: &MockServer) -> TestApp {
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.build().await
}

async fn app_with_server_and_models(server: &MockServer, models: Vec<ModelInfo>) -> TestApp {
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.models = models;
    harness.build().await
}

async fn create_session(app: &TestApp, extra: Value) -> String {
    let mut body = json!({ "title": "Run test" });
    if let (Some(target), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
    let (status, body) = app.auth(Method::POST, "/api/v1/sessions", Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn register_agent(app: &TestApp, configure: impl FnOnce(&mut Agent)) -> String {
    let mut agent = Agent::new("IDE Test Agent", "Be a careful test assistant.");
    configure(&mut agent);
    let saved = app.runtime.upsert_agent(agent).await.unwrap();
    saved.id.to_string()
}

async fn start_run(app: &TestApp, session_id: &str, body: Value) -> (StatusCode, Value) {
    app.auth(
        Method::POST,
        &format!("/api/v1/sessions/{session_id}/runs"),
        Some(body),
    )
    .await
}

async fn regenerate(app: &TestApp, session_id: &str, body: Value) -> (StatusCode, Value) {
    app.auth(
        Method::POST,
        &format!("/api/v1/sessions/{session_id}/regenerate"),
        Some(body),
    )
    .await
}

async fn collect_run_events(app: &TestApp, run_id: &str) -> Vec<Value> {
    let mut sse = app.sse(&format!("/api/v1/runs/{run_id}/events")).await;
    collect_run_stream(&mut sse)
        .await
        .into_iter()
        .map(|block| block.json())
        .collect()
}

fn event_types(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .map(|event| event["type"].as_str().unwrap())
        .collect()
}

async fn get_run(app: &TestApp, run_id: &str) -> Value {
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/runs/{run_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn session_messages(app: &TestApp, session_id: &str) -> Vec<Value> {
    let (status, body) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/messages"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["messages"].as_array().unwrap().clone()
}

async fn wait_for_terminal(app: &TestApp, run_id: &str) -> Value {
    for _ in 0..200 {
        let run = get_run(app, run_id).await;
        if matches!(
            run["status"].as_str(),
            Some("completed" | "failed" | "cancelled" | "timed_out")
        ) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("run {run_id} did not reach a terminal status in time");
}

fn assert_ordered_envelope(events: &[Value], run_id: &str, session_id: &str) {
    assert!(!events.is_empty());
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["seq"].as_u64(), Some(index as u64 + 1), "{event}");
        assert_eq!(event["run_id"], run_id, "{event}");
        assert_eq!(event["session_id"], session_id, "{event}");
        assert!(event["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert!(event["timestamp"].as_str().is_some_and(|ts| !ts.is_empty()));
        assert!(event["payload"].is_object());
    }
    assert_eq!(events[0]["type"], "run.started");
}

// ---------------------------------------------------------------------------
// 1. Streaming text end-to-end
// ---------------------------------------------------------------------------

#[tokio::test]
async fn streaming_text_run_emits_ordered_events_and_persists_done_message() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[
            text_chunk("Привет"),
            text_chunk(", "),
            text_chunk("мир!"),
            usage_chunk(12, 6),
        ])
    })
    .await;
    let app = app_with_server(&server).await;
    let session_id = create_session(&app, json!({})).await;

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "Поздоровайся", "attachments": [] } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    assert_eq!(started["session_id"], session_id);
    assert_eq!(started["status"], "pending");
    assert_eq!(
        started["events_url"],
        format!("/api/v1/runs/{run_id}/events")
    );

    let events = collect_run_events(&app, &run_id).await;
    assert_ordered_envelope(&events, &run_id, &session_id);
    let types = event_types(&events);
    assert_eq!(types[0], "run.started");
    assert_eq!(types[1], "message.started");
    assert_eq!(types.last(), Some(&"run.completed"));
    assert!(types.contains(&"message.delta"));
    assert!(types.contains(&"plan.updated"));
    let completed_pos = types
        .iter()
        .position(|t| *t == "message.completed")
        .unwrap();
    assert!(completed_pos < types.len() - 1);
    assert!(
        types.iter().position(|t| *t == "message.started").unwrap()
            < types.iter().position(|t| *t == "message.delta").unwrap()
    );

    let deltas: String = events
        .iter()
        .filter(|event| event["type"] == "message.delta")
        .map(|event| event["payload"]["delta"].as_str().unwrap())
        .collect();
    assert_eq!(deltas, "Привет, мир!");

    let completed = events.last().unwrap();
    assert_eq!(completed["payload"]["status"], "completed");
    assert_eq!(completed["payload"]["model"], "deepseek-chat");
    assert_eq!(completed["payload"]["provider"], "deepseek");
    assert_eq!(completed["payload"]["usage"]["prompt_tokens"], 12);
    assert_eq!(completed["payload"]["usage"]["completion_tokens"], 6);
    assert_eq!(completed["payload"]["usage"]["total_tokens"], 18);
    assert!(completed["payload"]["cost"].as_str().is_some());

    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "completed");
    assert_eq!(run["session_id"], session_id);
    assert_eq!(run["input"]["session_id"], session_id);
    assert_eq!(run["output"]["text"], "Привет, мир!");
    assert_eq!(run["output"]["turns"], 1);
    assert_eq!(run["usage"]["total_tokens"], 18);
    let steps = run["steps"].as_array().unwrap();
    let llm = steps.iter().find(|s| s["kind"] == "llm").expect("llm step");
    assert!(llm["cost"].as_str().is_some());
    assert!(llm["detail"]["prompt_tokens"].as_u64().is_some());

    let messages = session_messages(&app, &session_id).await;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Поздоровайся");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["content"], "Привет, мир!");
    assert_eq!(messages[1]["status"], "done");
    assert_eq!(messages[1]["run_id"], run_id);

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body = body_of(&requests[0]);
    assert_eq!(body["model"], "deepseek-chat");
    assert_eq!(body["stream"], true);
    let sent = body["messages"].as_array().unwrap();
    assert_eq!(sent[0]["role"], "system");
    assert_eq!(sent.last().unwrap()["role"], "user");
    assert_eq!(sent.last().unwrap()["content"], "Поздоровайся");
}

// ---------------------------------------------------------------------------
// 2. Fragmented streaming tool calls across two turns + output truncation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fragmented_tool_call_runs_plugin_tool_and_truncates_large_output() {
    let server = MockServer::start().await;
    let big = "x".repeat(17_000);
    let args = json!({ "text": big }).to_string();
    let split = 700;
    let (first, rest) = args.split_at(split);
    let (second, third) = rest.split_at(700);
    let first = first.to_string();
    let second = second.to_string();
    let third = third.to_string();
    let turns = Arc::new(AtomicUsize::new(0));
    let turns_for_mock = Arc::clone(&turns);
    mount_chat(&server, move |_req: &Request| {
        let turn = turns_for_mock.fetch_add(1, Ordering::SeqCst);
        if turn == 0 {
            let chunks = vec![
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_echo_1","type":"function","function":{"name":"it_echo","arguments":""}}]}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments": first}}]}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments": second}}]}}]}),
                json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments": third}}]}}]}),
                json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}),
                usage_chunk(20, 10),
            ];
            sse_response(&chunks)
        } else {
            sse_response(&[
                text_chunk("Echo complete."),
                usage_chunk(30, 4),
            ])
        }
    })
    .await;
    let app = app_with_server(&server).await;
    let agent_id = register_agent(&app, |agent| {
        agent.tools = vec!["it.echo".to_string()];
    })
    .await;
    let session_id = create_session(&app, json!({ "agent_id": agent_id })).await;

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "echo this" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();

    let events = collect_run_events(&app, &run_id).await;
    assert_ordered_envelope(&events, &run_id, &session_id);
    let types = event_types(&events);
    assert!(types.contains(&"tool_call.started"));
    assert!(types.contains(&"tool_call.updated"));
    assert!(types.contains(&"tool_call.completed"));
    assert!(types.iter().filter(|t| **t == "tool_call.started").count() == 1);
    let started_pos = types
        .iter()
        .position(|t| *t == "tool_call.started")
        .unwrap();
    let updated_pos = types
        .iter()
        .position(|t| *t == "tool_call.updated")
        .unwrap();
    let tool_done_pos = types
        .iter()
        .position(|t| *t == "tool_call.completed")
        .unwrap();
    let msg_done_pos = types
        .iter()
        .position(|t| *t == "message.completed")
        .unwrap();
    let run_done_pos = types.iter().position(|t| *t == "run.completed").unwrap();
    assert!(started_pos < updated_pos && updated_pos < tool_done_pos);
    assert!(tool_done_pos < msg_done_pos && msg_done_pos < run_done_pos);

    let tool_started = &events[started_pos]["payload"];
    assert_eq!(tool_started["tool_call_id"], "call_echo_1");
    assert_eq!(tool_started["name"], "it.echo");
    assert_eq!(tool_started["permission"], "none");
    assert_eq!(
        tool_started["input"]["text"].as_str().unwrap().len(),
        17_000
    );

    let tool_completed = &events[tool_done_pos]["payload"];
    assert_eq!(tool_completed["status"], "success");
    let output = tool_completed["output"].as_str().unwrap();
    assert!(
        output.chars().count() <= 16_000,
        "len {}",
        output.chars().count()
    );
    assert!(output.ends_with("[truncated]"));

    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "completed");
    assert_eq!(run["output"]["text"], "Echo complete.");
    assert_eq!(run["output"]["turns"], 2);
    assert_eq!(run["output"]["tool_calls"], 1);
    assert_eq!(run["usage"]["total_tokens"], 30 + 34);

    let messages = session_messages(&app, &session_id).await;
    assert_eq!(messages.len(), 2);
    let assistant = &messages[1];
    assert_eq!(assistant["content"], "Echo complete.");
    assert_eq!(assistant["status"], "done");
    let calls = assistant["toolCalls"].as_array().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["id"], "call_echo_1");
    assert_eq!(calls[0]["tool_call_id"], "call_echo_1");
    assert_eq!(calls[0]["name"], "it.echo");
    assert_eq!(calls[0]["status"], "success");
    assert!(calls[0]["durationMs"].as_u64().is_some());
    assert!(calls[0]["output"]
        .as_str()
        .unwrap()
        .ends_with("[truncated]"));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2, "two model turns");
    let first_body = body_of(&requests[0]);
    let offered: Vec<&str> = first_body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    assert_eq!(offered, vec!["it_echo"]);
    let second_body = body_of(&requests[1]);
    let sent = second_body["messages"].as_array().unwrap();
    let tool_message = sent.iter().find(|m| m["role"] == "tool").unwrap();
    assert_eq!(tool_message["tool_call_id"], "call_echo_1");
    let content = tool_message["content"].as_str().unwrap();
    assert!(content.chars().count() <= 16_000);
    assert!(content.ends_with("[truncated]"));
    let assistant_call = sent
        .iter()
        .find(|m| m["role"] == "assistant" && m.get("tool_calls").is_some())
        .unwrap();
    assert_eq!(assistant_call["tool_calls"][0]["id"], "call_echo_1");
}

// ---------------------------------------------------------------------------
// 3. Cancel mid-stream: partial content, run.cancelled, usage settled
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cancel_mid_stream_keeps_partial_content_and_settles_usage() {
    let server = MockServer::start().await;
    // Many small deltas: each one is persisted before the next is processed,
    // so cancelling after the first observed delta lands mid-stream reliably.
    let mut chunks = Vec::new();
    for index in 0..1500 {
        chunks.push(text_chunk(&format!("d{index} ")));
    }
    chunks.push(usage_chunk(100, 50));
    mount_chat(&server, move |_req: &Request| sse_response(&chunks)).await;
    let app = app_with_server(&server).await;
    let session_id = create_session(&app, json!({})).await;

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "stream a lot" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();

    let mut sse = app.sse(&format!("/api/v1/runs/{run_id}/events")).await;
    let mut seen = Vec::new();
    loop {
        let block = sse
            .next_event(Duration::from_secs(5))
            .await
            .expect("run stream ended before first delta");
        let event = block.json();
        let kind = event["type"].as_str().unwrap().to_string();
        seen.push(event);
        if kind == "message.delta" {
            break;
        }
        assert!(seen.len() < 20, "never saw a delta: {seen:?}");
    }

    let (cancel_status, cancel_body) = app
        .auth(Method::POST, &format!("/api/v1/runs/{run_id}/cancel"), None)
        .await;
    assert_eq!(cancel_status, StatusCode::OK, "{cancel_body}");
    assert_eq!(cancel_body["run_id"], run_id);
    assert_eq!(cancel_body["status"], "cancelling");
    assert_eq!(cancel_body["cancelled"], true);

    let mut rest: Vec<Value> = collect_run_stream(&mut sse)
        .await
        .into_iter()
        .map(|block| block.json())
        .collect();
    seen.append(&mut rest);
    let types = event_types(&seen);
    assert_eq!(types.last(), Some(&"run.cancelled"), "{types:?}");
    let cancelled = seen.last().unwrap();
    assert_eq!(cancelled["payload"]["status"], "cancelled");
    let msg_done_pos = types
        .iter()
        .position(|t| *t == "message.completed")
        .unwrap();
    assert!(msg_done_pos < types.len() - 1);

    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "cancelled");
    let cost: rust_decimal::Decimal = run["cost"].as_str().unwrap().parse().unwrap();
    assert!(cost > rust_decimal::Decimal::ZERO, "cost settled: {cost}");
    let steps = run["steps"].as_array().unwrap();
    let llm_step = steps
        .iter()
        .find(|step| step["kind"] == "llm")
        .expect("llm step");
    assert!(llm_step["cost"].as_str().is_some(), "{llm_step}");
    assert_ne!(llm_step["detail"]["cost_status"], "pending", "{llm_step}");

    // The universal-ai attempt row must not stay Pending.
    let rows = app
        .runtime
        .ai()
        .unwrap()
        .list_ai_requests(10)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].accounting.status, universal_ai::CostStatus::Pending);
    assert!(
        rows[0]
            .accounting
            .charged_cost
            .is_some_and(|charged| charged > rust_decimal::Decimal::ZERO),
        "charged: {:?}",
        rows[0].accounting
    );

    let messages = session_messages(&app, &session_id).await;
    let assistant = &messages[1];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["status"], "done", "partial content kept as done");
    let content = assistant["content"].as_str().unwrap();
    assert!(content.starts_with("d0 "), "partial content: {content:?}");
    assert!(content.len() < 1500 * 6, "run was cancelled before the end");

    // Cancelling an already-terminal run is a conflict.
    let (status, body) = app
        .auth(Method::POST, &format!("/api/v1/runs/{run_id}/cancel"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_envelope(&body, "CONFLICT");
}

// ---------------------------------------------------------------------------
// 4. Timeout
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_timeout_marks_run_timed_out_and_emits_failed_event() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("too late")]).set_delay(Duration::from_secs(5))
    })
    .await;
    let app = app_with_server(&server).await;
    let agent_id = register_agent(&app, |agent| {
        agent.limits.max_runtime_seconds = 1;
    })
    .await;
    let session_id = create_session(&app, json!({ "agent_id": agent_id })).await;

    let started_at = std::time::Instant::now();
    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "wait forever" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();

    let events = collect_run_events(&app, &run_id).await;
    assert!(
        started_at.elapsed() < Duration::from_secs(4),
        "timeout should fire around 1s, took {:?}",
        started_at.elapsed()
    );
    let types = event_types(&events);
    assert_eq!(types.last(), Some(&"run.failed"), "{types:?}");
    let failed = events.last().unwrap();
    assert_eq!(failed["payload"]["status"], "timed_out");
    assert_eq!(failed["payload"]["error"]["code"], "RUNTIME_TIMEOUT");

    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "timed_out");
    assert!(run["error"]["message"].is_string());
    let messages = session_messages(&app, &session_id).await;
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["status"], "error");
    assert_eq!(messages[1]["content"], "");
}

// ---------------------------------------------------------------------------
// 5. Non-streaming provider path
// ---------------------------------------------------------------------------

#[tokio::test]
async fn non_streaming_model_uses_send_path_and_emits_single_full_delta() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{
                "message": { "role": "assistant", "content": "Non-stream answer." },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13 }
        }))
    })
    .await;
    let mut model = chat_model("deepseek-chat");
    model.capabilities.streaming = false;
    let app = app_with_server_and_models(&server, vec![model]).await;
    let session_id = create_session(&app, json!({})).await;

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "hello" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();

    let events = collect_run_events(&app, &run_id).await;
    let deltas: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "message.delta")
        .collect();
    assert_eq!(deltas.len(), 1);
    assert_eq!(deltas[0]["payload"]["delta"], "Non-stream answer.");
    assert_eq!(events.last().unwrap()["type"], "run.completed");
    assert_eq!(
        events.last().unwrap()["payload"]["usage"]["total_tokens"],
        13
    );

    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "completed");
    assert_eq!(run["output"]["text"], "Non-stream answer.");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body = body_of(&requests[0]);
    assert!(
        !body.get("stream").and_then(Value::as_bool).unwrap_or(false),
        "non-streaming request must not ask for a stream: {body}"
    );
}

// ---------------------------------------------------------------------------
// 6. Context engine: history trimming + attachment inline text
// ---------------------------------------------------------------------------

#[tokio::test]
async fn context_engine_trims_old_history_and_inlines_attachments() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("ok"), usage_chunk(5, 1)])
    })
    .await;
    let mut model = chat_model("deepseek-chat");
    model.context_window = Some(200);
    model.max_output_tokens = Some(50);
    let app = app_with_server_and_models(&server, vec![model]).await;
    let agent_id = register_agent(&app, |agent| {
        agent.model.max_tokens = Some(40);
    })
    .await;
    let session_id = create_session(&app, json!({ "agent_id": agent_id })).await;
    let session_key = SessionId::from_string(session_id.clone());

    let long = "o".repeat(2000);
    let mut old_user = Message::new(
        session_key.clone(),
        MessageRole::User,
        long.clone(),
        MessageStatus::Done,
    );
    app.runtime
        .store()
        .append_message(&mut old_user)
        .await
        .unwrap();
    let mut recent_user = Message::new(
        session_key.clone(),
        MessageRole::User,
        "recent question".to_string(),
        MessageStatus::Done,
    );
    app.runtime
        .store()
        .append_message(&mut recent_user)
        .await
        .unwrap();
    let mut old_assistant = Message::new(
        session_key.clone(),
        MessageRole::Assistant,
        "recent answer".to_string(),
        MessageStatus::Done,
    );
    app.runtime
        .store()
        .append_message(&mut old_assistant)
        .await
        .unwrap();

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({
            "message": {
                "content": "now",
                "attachments": [{ "name": "notes.txt", "text": "attached body", "path": "/etc/passwd" }]
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let events = collect_run_events(&app, &run_id).await;
    assert_eq!(events.last().unwrap()["type"], "run.completed");

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body = body_of(&requests[0]);
    let sent = body["messages"].as_array().unwrap();
    let contents: Vec<&str> = sent
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(sent[0]["role"], "system");
    assert!(
        !contents.iter().any(|c| c.contains(&long)),
        "old history must be dropped to fit the budget"
    );
    assert!(contents.contains(&"recent question"));
    assert!(contents.contains(&"recent answer"));
    let last = sent.last().unwrap();
    assert_eq!(last["role"], "user");
    let last_content = last["content"].as_str().unwrap();
    assert!(last_content.starts_with("now"));
    assert!(last_content.contains("--- Attachment: notes.txt ---"));
    assert!(last_content.contains("attached body"));
    assert!(
        !last_content.contains("/etc/passwd"),
        "paths are never inlined"
    );
}

#[tokio::test]
async fn context_level_overrides_model_window_for_long_history() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("ok"), usage_chunk(5, 1)])
    })
    .await;
    let mut model = chat_model("deepseek-chat");
    // Tiny declared window: the default level keeps it and trims the history,
    // while explicit levels override it (low 100K / medium 200K / high 500K).
    model.context_window = Some(200);
    model.max_output_tokens = Some(50);
    let app = app_with_server_and_models(&server, vec![model]).await;
    let agent_id = register_agent(&app, |agent| {
        agent.model.max_tokens = Some(40);
    })
    .await;
    let session_id = create_session(&app, json!({ "agent_id": agent_id })).await;
    let session_key = SessionId::from_string(session_id.clone());

    // ~20K tokens of history: far beyond the declared 200-token window and the
    // 32K fallback, but well inside the 100K+ level windows.
    let long = "h".repeat(80_000);
    let mut old_user = Message::new(
        session_key.clone(),
        MessageRole::User,
        long.clone(),
        MessageStatus::Done,
    );
    app.runtime
        .store()
        .append_message(&mut old_user)
        .await
        .unwrap();

    // Patch the session to the `high` level (500K context window).
    let (status, patched) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({
                "model": {
                    "provider": "deepseek",
                    "model": "deepseek-chat",
                    "context_level": "high"
                }
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["model"]["context_level"], "high");
    let (status, fetched) = app
        .auth(Method::GET, &format!("/api/v1/sessions/{session_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["model"]["context_level"], "high");

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "now" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let events = collect_run_events(&app, &run_id).await;
    assert_eq!(events.last().unwrap()["type"], "run.completed");
    let started_event = events
        .iter()
        .find(|event| event["type"] == "run.started")
        .expect("run.started emitted");
    assert_eq!(
        started_event["payload"]["model"]["context_level"], "high",
        "{started_event}"
    );

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body = body_of(&requests[0]);
    let sent = body["messages"].as_array().unwrap();
    let contents: Vec<&str> = sent
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert!(
        contents.iter().any(|c| c.contains(&long)),
        "the high context level must keep history that the model's declared window would trim"
    );

    // An unknown context level is rejected by the session PATCH.
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({
                "model": {
                    "provider": "deepseek",
                    "model": "deepseek-chat",
                    "context_level": "turbo"
                }
            })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // The persisted level survives a new session's default (no level → default).
    let default_session = create_session(&app, json!({})).await;
    let (status, fetched) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{default_session}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched["model"]["context_level"], "default");
}

// ---------------------------------------------------------------------------
// 7. One active run per session
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_busy_returns_conflict_until_the_active_run_finishes() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("slow"), usage_chunk(4, 2)]).set_delay(Duration::from_millis(600))
    })
    .await;
    let app = app_with_server(&server).await;
    let session_id = create_session(&app, json!({})).await;

    let (status, first) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "first" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{first}");
    let first_id = first["run_id"].as_str().unwrap().to_string();

    let (status, second) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "second" } }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{second}");
    assert_envelope(&second, "CONFLICT");

    let (status, regen) = regenerate(&app, &session_id, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{regen}");
    assert_envelope(&regen, "CONFLICT");

    let run = wait_for_terminal(&app, &first_id).await;
    assert_eq!(run["status"], "completed");

    // Only the first run exists, and the rejected request did not append a message.
    let messages = session_messages(&app, &session_id).await;
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert_eq!(messages[0]["content"], "first");

    // After completion a new run is accepted.
    let (status, third) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "third" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{third}");
    let third_id = third["run_id"].as_str().unwrap().to_string();
    let run = wait_for_terminal(&app, &third_id).await;
    assert_eq!(run["status"], "completed");
}

// ---------------------------------------------------------------------------
// 8. Regenerate
// ---------------------------------------------------------------------------

#[tokio::test]
async fn regenerate_reuses_last_user_message_and_resets_last_assistant() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_mock = Arc::clone(&calls);
    mount_chat(&server, move |_req: &Request| {
        let call = calls_for_mock.fetch_add(1, Ordering::SeqCst);
        let text = format!("answer-{call}");
        sse_response(&[text_chunk(&text), usage_chunk(6, 2)])
    })
    .await;
    let app = app_with_server(&server).await;
    let session_id = create_session(&app, json!({})).await;

    let (status, first) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "repeat me" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{first}");
    let first_id = first["run_id"].as_str().unwrap().to_string();
    assert_eq!(
        wait_for_terminal(&app, &first_id).await["status"],
        "completed"
    );

    let before = session_messages(&app, &session_id).await;
    assert_eq!(before.len(), 2);
    let assistant_id = before[1]["id"].as_str().unwrap().to_string();
    assert_eq!(before[1]["content"], "answer-0");

    let (status, regen) = regenerate(&app, &session_id, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{regen}");
    let regen_id = regen["run_id"].as_str().unwrap().to_string();
    assert_ne!(regen_id, first_id);
    assert_eq!(regen["session_id"], session_id);
    assert_eq!(regen["status"], "pending");
    assert_eq!(
        regen["events_url"],
        format!("/api/v1/runs/{regen_id}/events")
    );

    let events = collect_run_events(&app, &regen_id).await;
    assert_eq!(events.last().unwrap()["type"], "run.completed");
    let run = get_run(&app, &regen_id).await;
    assert_eq!(run["status"], "completed");
    assert_eq!(run["output"]["text"], "answer-1");

    let after = session_messages(&app, &session_id).await;
    assert_eq!(after.len(), 2, "regenerate must not append a user message");
    assert_eq!(after[0]["content"], "repeat me");
    assert_eq!(after[1]["id"], assistant_id, "assistant message is reused");
    assert_eq!(after[1]["run_id"], regen_id);
    assert_eq!(after[1]["content"], "answer-1");
    assert_eq!(after[1]["status"], "done");

    // Second model request carries the same user turn and no stale assistant answer.
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let sent = body_of(&requests[1]);
    let messages = sent["messages"].as_array().unwrap();
    assert_eq!(
        messages.iter().filter(|m| m["role"] == "user").count(),
        1,
        "{messages:?}"
    );
    assert!(!messages.iter().any(|m| m["content"] == "answer-0"));
}

// ---------------------------------------------------------------------------
// 9. Validation, auth, kill switch, delete and legacy cancel compatibility
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_endpoints_validate_auth_input_kill_switch_and_deletion() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("ok"), usage_chunk(3, 1)])
    })
    .await;
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    // This test asserts the run/regenerate endpoints require auth.
    harness.auth_enabled = true;
    harness.token = Some(TOKEN.to_string());
    let app = harness.build().await;
    let session_id = create_session(&app, json!({})).await;

    // Auth required on the new endpoints.
    let (status, _, body) = app
        .request(
            Method::POST,
            &format!("/api/v1/sessions/{session_id}/runs"),
            Some(json!({ "message": { "content": "hi" } })),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");
    let (status, _, body) = app
        .request(
            Method::POST,
            &format!("/api/v1/sessions/{session_id}/regenerate"),
            Some(json!({})),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");

    // Unknown session.
    let (status, body) = start_run(
        &app,
        "ses_missing",
        json!({ "message": { "content": "x" } }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");

    // Empty message, missing message with no history, invalid model, unknown agent.
    let (status, body) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "   " } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let (status, body) = start_run(&app, &session_id, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let (status, body) = start_run(
        &app,
        &session_id,
        json!({
            "message": { "content": "x" },
            "model": { "provider": "deepseek", "model": "unknown-model" }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let (status, body) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "x" }, "agent_id": "agt_missing" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");
    let (status, body) = regenerate(&app, &session_id, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // Kill switch blocks new runs.
    app.runtime.set_kill_switch(true);
    let (status, body) =
        start_run(&app, &session_id, json!({ "message": { "content": "hi" } })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_envelope(&body, "ACCESS_DENIED");
    app.runtime.set_kill_switch(false);

    // Successful run, then delete it (and its events).
    let (status, started) =
        start_run(&app, &session_id, json!({ "message": { "content": "hi" } })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    assert_eq!(
        wait_for_terminal(&app, &run_id).await["status"],
        "completed"
    );
    let events = collect_run_events(&app, &run_id).await;
    assert_eq!(events.last().unwrap()["type"], "run.completed");

    // Legacy console cancel on a terminal run → 409 envelope; unknown → 404.
    let (status, body) = app
        .auth(Method::POST, &format!("/api/v1/runs/{run_id}/cancel"), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_envelope(&body, "CONFLICT");
    let (status, body) = app
        .auth(Method::POST, "/api/v1/runs/run_missing/cancel", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");

    // Delete unknown → 404.
    let (status, body) = app
        .auth(Method::DELETE, "/api/v1/runs/run_missing", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");

    // Delete terminal run → 200, run and events gone.
    let (status, body) = app
        .auth(Method::DELETE, &format!("/api/v1/runs/{run_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "deleted": true }));
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/runs/{run_id}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");
    let (status, _, body) = app
        .request(
            Method::GET,
            &format!("/api/v1/runs/{run_id}/events"),
            None,
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");

    // Legacy pending/running run seeded in the store can still be cancelled and
    // cannot be deleted while active.
    let legacy_session = create_session(&app, json!({})).await;
    let legacy_run_id = format!("run_legacy_{}", uuid::Uuid::new_v4().simple());
    let mut legacy = routerai::AgentRun::new(
        routerai::AgentId::new(),
        json!({ "session_id": legacy_session }),
        None,
    );
    legacy.id = routerai::RunId::from_string(legacy_run_id.clone());
    legacy.status = routerai::RunStatus::Running;
    app.runtime.store().save_run(&legacy).await.unwrap();
    let (status, body) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/runs/{legacy_run_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_envelope(&body, "CONFLICT");
    let (status, body) = app
        .auth(
            Method::POST,
            &format!("/api/v1/runs/{legacy_run_id}/cancel"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["run_id"], legacy_run_id);
    assert_eq!(body["status"], "cancelled");
    assert_eq!(body["cancelled"], true);
    let run = get_run(&app, &legacy_run_id).await;
    assert_eq!(run["status"], "cancelled");
    let (status, body) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/runs/{legacy_run_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

// ---------------------------------------------------------------------------
// 10. Project binding on GET run + concurrency bound
// ---------------------------------------------------------------------------

#[tokio::test]
async fn get_run_exposes_project_id_and_concurrency_limit_queues_runs() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("done"), usage_chunk(4, 1)]).set_delay(Duration::from_millis(300))
    })
    .await;
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.max_concurrent_runs = Some(1);
    let app = harness.build().await;

    let (status, project) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "name": "Run project", "root_path": app.project_dir.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();
    assert_eq!(
        app.runtime.runs().max_concurrent_runs(),
        1,
        "runtime uses configured concurrency"
    );

    let session_a = create_session(&app, json!({ "project_id": project_id })).await;
    let session_b = create_session(&app, json!({})).await;
    let (status, a) = start_run(&app, &session_a, json!({ "message": { "content": "a" } })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{a}");
    let run_a = a["run_id"].as_str().unwrap().to_string();
    let (status, b) = start_run(&app, &session_b, json!({ "message": { "content": "b" } })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{b}");
    let run_b = b["run_id"].as_str().unwrap().to_string();

    let run_a = wait_for_terminal(&app, &run_a).await;
    let run_b = wait_for_terminal(&app, &run_b).await;
    assert_eq!(run_a["status"], "completed");
    assert_eq!(run_b["status"], "completed");
    assert_eq!(run_a["project_id"], project_id);
    assert_eq!(run_a["session_id"], session_a);

    // With one permit, B's message.started cannot precede A's run.completed.
    let events_a = collect_run_events(&app, run_a["id"].as_str().unwrap()).await;
    let events_b = collect_run_events(&app, run_b["id"].as_str().unwrap()).await;
    let a_done = events_a
        .iter()
        .find(|e| e["type"] == "run.completed")
        .unwrap()["timestamp"]
        .as_str()
        .unwrap()
        .to_string();
    let b_started = events_b
        .iter()
        .find(|e| e["type"] == "message.started")
        .unwrap()["timestamp"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        b_started >= a_done,
        "second run started before first released the permit: {b_started} < {a_done}"
    );
}

// ---------------------------------------------------------------------------
// 11. No AI client → run fails cleanly
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_without_ai_client_fails_with_model_failed_event() {
    let mut harness = Harness::new();
    harness.with_ai = false;
    let app = harness.build().await;
    let session = super::tests::seed_session(&app, "No AI").await;
    let session_id = session.id.to_string();
    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "hello" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let events = collect_run_events(&app, &run_id).await;
    let failed = events.last().unwrap();
    assert_eq!(failed["type"], "run.failed");
    assert_eq!(failed["payload"]["status"], "failed");
    assert_eq!(failed["payload"]["error"]["code"], "PROVIDER_UNAVAILABLE");
    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "failed");
}

// ---------------------------------------------------------------------------
// 12. Provider that advertises streaming but rejects it → fallback to send()
// ---------------------------------------------------------------------------

struct StreamUnsupportedProvider;

#[async_trait::async_trait]
impl universal_ai::Provider for StreamUnsupportedProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new("streamless")
    }

    fn capabilities(&self) -> universal_ai::ProviderCapabilities {
        universal_ai::ProviderCapabilities {
            chat: true,
            streaming: true,
            tool_calling: true,
            ..Default::default()
        }
    }

    async fn chat(
        &self,
        request: universal_ai::ChatRequest,
    ) -> universal_ai::AiResult<universal_ai::ChatResponse> {
        Ok(universal_ai::ChatResponse {
            request_id: universal_ai::RequestId::new(),
            model: request.model.clone(),
            message: universal_ai::Message::assistant("fallback answer"),
            finish_reason: None,
            usage: Some(universal_ai::Usage {
                prompt_tokens: 7,
                completion_tokens: 3,
                total_tokens: 10,
                ..Default::default()
            }),
            cost: None,
            raw: None,
        })
    }

    async fn stream_chat(
        &self,
        _request: universal_ai::ChatRequest,
    ) -> universal_ai::AiResult<universal_ai::ChatStream> {
        Err(universal_ai::AiError::UnsupportedCapability {
            capability: universal_ai::Capability::Streaming,
            provider: Some(self.id()),
        })
    }

    async fn health(&self) -> universal_ai::AiResult<universal_ai::HealthStatus> {
        Ok(universal_ai::HealthStatus::ok(1))
    }
}

#[tokio::test]
async fn streaming_unsupported_capability_falls_back_to_send_with_same_request() {
    let mut harness = Harness::new();
    harness.provider = None;
    harness.custom_providers = vec![Arc::new(StreamUnsupportedProvider)];
    let app = harness.build().await;
    let ai = app.runtime.ai().unwrap();
    ai.pricing().upsert(universal_ai::ModelPricing::per_million(
        ProviderId::new("streamless"),
        "fallback-model",
        "1".parse().unwrap(),
        "2".parse().unwrap(),
    ));
    let session_id = create_session(
        &app,
        json!({ "model": { "provider": "streamless", "model": "fallback-model" } }),
    )
    .await;

    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "hello" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let events = collect_run_events(&app, &run_id).await;
    let types = event_types(&events);
    assert_eq!(types.last(), Some(&"run.completed"), "{types:?}");
    let deltas: Vec<&str> = events
        .iter()
        .filter(|e| e["type"] == "message.delta")
        .map(|e| e["payload"]["delta"].as_str().unwrap())
        .collect();
    assert_eq!(deltas, vec!["fallback answer"]);
    assert_eq!(
        events.last().unwrap()["payload"]["usage"]["total_tokens"],
        10
    );

    let run = get_run(&app, &run_id).await;
    assert_eq!(run["status"], "completed");
    assert_eq!(run["output"]["text"], "fallback answer");
    let rows = ai.list_ai_requests(10).await.unwrap();
    assert_eq!(rows.len(), 1, "fallback reuses the same logical request");
    assert!(rows[0].success);
    assert_eq!(rows[0].usage.total_tokens, 10);
}

// ---------------------------------------------------------------------------
// Session usage endpoint (`GET /api/v1/sessions/{id}/usage`)
// ---------------------------------------------------------------------------

fn usage_chunk_with_details(
    prompt: u64,
    completion: u64,
    cached: u64,
    reasoning: u64,
) -> Value {
    json!({
        "choices": [],
        "usage": {
            "prompt_tokens": prompt,
            "completion_tokens": completion,
            "total_tokens": prompt + completion,
            "prompt_tokens_details": { "cached_tokens": cached },
            "completion_tokens_details": { "reasoning_tokens": reasoning },
        }
    })
}

#[tokio::test]
async fn session_usage_aggregates_tokens_cost_messages_and_context_window() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[
            text_chunk("Привет"),
            usage_chunk_with_details(120, 30, 40, 12),
        ])
    })
    .await;
    let mut model = chat_model("deepseek-chat");
    model.context_window = Some(128_000);
    model.max_output_tokens = Some(4096);
    let app = app_with_server_and_models(&server, vec![model]).await;
    let session_id = create_session(&app, json!({})).await;

    // Unknown session → 404 envelope.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/sessions/ses_missing/usage", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");

    // Empty session: zeros, no runs, context window from model metadata.
    let (status, empty) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/usage"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["session_id"], session_id);
    assert_eq!(empty["provider"], "deepseek");
    assert_eq!(empty["model"], "deepseek-chat");
    assert_eq!(empty["context_window"], 128_000);
    assert_eq!(empty["context_used"], 0);
    assert_eq!(empty["context_percent"], 0.0);
    assert_eq!(empty["usage"]["total_tokens"], 0);
    assert_eq!(empty["messages"]["user"], 0);
    assert_eq!(empty["messages"]["assistant"], 0);
    assert_eq!(empty["runs"], 0);

    // Run 1.
    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "Первый вопрос" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let events = collect_run_events(&app, &run_id).await;
    let completed = events
        .iter()
        .find(|event| event["type"] == "run.completed")
        .expect("run.completed");
    assert_eq!(completed["payload"]["usage"]["prompt_tokens"], 120);
    assert_eq!(completed["payload"]["usage"]["completion_tokens"], 30);
    assert_eq!(completed["payload"]["usage"]["total_tokens"], 150);
    assert_eq!(completed["payload"]["usage"]["cached_tokens"], 40);
    assert_eq!(completed["payload"]["usage"]["cache_creation_tokens"], 0);
    assert_eq!(completed["payload"]["usage"]["reasoning_tokens"], 12);
    assert_eq!(completed["payload"]["context_level"], "default");
    assert_eq!(completed["payload"]["provider"], "deepseek");
    assert_eq!(completed["payload"]["model"], "deepseek-chat");
    assert!(completed["payload"]["cost"].is_string());

    // Run 2.
    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "Второй вопрос" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let _ = collect_run_events(&app, &run_id).await;

    let (status, usage) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/usage"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["runs"], 2);
    assert_eq!(usage["usage"]["prompt_tokens"], 240);
    assert_eq!(usage["usage"]["completion_tokens"], 60);
    assert_eq!(usage["usage"]["total_tokens"], 300);
    assert_eq!(usage["usage"]["cached_tokens"], 80);
    assert_eq!(usage["usage"]["reasoning_tokens"], 24);
    assert_eq!(usage["context_used"], 300);
    assert_eq!(usage["context_window"], 128_000);
    assert_eq!(usage["context_percent"], 0.2);
    assert_eq!(usage["messages"]["user"], 2);
    assert_eq!(usage["messages"]["assistant"], 2);
    assert_eq!(usage["messages"]["total"], 4);
    assert_eq!(usage["by_model"][0]["model"], "deepseek/deepseek-chat");
    assert_eq!(usage["by_model"][0]["runs"], 2);
    assert_eq!(usage["by_model"][0]["total_tokens"], 300);
    // deepseek-chat price: 0.27 input / 1.10 output per million → 300 tokens ≈ 0.00008+0.000033.
    let cost: f64 = usage["cost"].as_str().unwrap().parse().unwrap();
    assert!(cost > 0.0, "expected positive cost, got {usage}");
    assert!(usage["created_at"].is_string());
    assert!(usage["last_activity_at"].is_string());

    // Context level changes the reported window (low = 100К) without touching usage.
    let (status, _) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "model": { "provider": "deepseek", "model": "deepseek-chat", "context_level": "low" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, usage) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/usage"),
            None,
        )
        .await;
    assert_eq!(usage["context_window"], 100_000);
    assert_eq!(usage["context_level"], "low");
    assert_eq!(usage["context_percent"], 0.3);

    // Other sessions stay isolated.
    let other_id = create_session(&app, json!({})).await;
    let (_, other) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{other_id}/usage"),
            None,
        )
        .await;
    assert_eq!(other["usage"]["total_tokens"], 0);
    assert_eq!(other["runs"], 0);
}

#[tokio::test]
async fn session_usage_falls_back_to_price_sheet_when_run_cost_is_missing() {
    let server = MockServer::start().await;
    mount_chat(&server, |_req: &Request| {
        sse_response(&[text_chunk("ok"), usage_chunk(1000, 500)])
    })
    .await;
    let mut model = chat_model("deepseek-chat");
    model.context_window = Some(64_000);
    let app = app_with_server_and_models(&server, vec![model]).await;
    let session_id = create_session(&app, json!({})).await;
    let (status, started) = start_run(
        &app,
        &session_id,
        json!({ "message": { "content": "hi" } }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    let _ = collect_run_events(&app, &run_id).await;

    // Zero out the persisted run cost to simulate missing accounting.
    let mut run = app
        .runtime
        .store()
        .get_run(&routerai::RunId::from_string(run_id.clone()))
        .await
        .unwrap()
        .unwrap();
    run.cost = rust_decimal::Decimal::ZERO;
    app.runtime.store().save_run(&run).await.unwrap();

    let (status, usage) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{session_id}/usage"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{usage}");
    assert_eq!(usage["cost_estimated"], true);
    let cost: f64 = usage["cost"].as_str().unwrap().parse().unwrap();
    // 1000 * 0.27/1e6 + 500 * 1.10/1e6 = 0.00027 + 0.00055 = 0.00082.
    assert!((cost - 0.00082).abs() < 1e-9, "unexpected estimate {cost}");
}
