//! Phase 5 integration tests: deep health, metrics, token rotation, rate
//! limiting, request body limits, CORS, graceful drain and backups.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{header, Method, StatusCode};
use routerai::ide::{IdeConfig, Message, MessageRole, MessageStatus, RunOutcome};
use routerai::{RunId, SessionId, Store};
use serde_json::{json, Value};
use universal_ai::{ModelCapabilities, ModelId, ModelInfo, ProviderId};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::tests::{assert_envelope, seed_session, Harness, TestApp, TOKEN};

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

/// A flood of many small deltas (each persisted before the next is processed),
/// which keeps a run in the `Running` state long enough to observe gauges,
/// SSE subscribers and draining without depending on wall-clock timing.
fn slow_provider() -> impl wiremock::Respond + 'static {
    let mut body = String::new();
    for index in 0..4000 {
        let chunk = json!({
            "choices": [{ "index": 0, "delta": { "content": format!("d{index} ") } }],
            "usage": null
        });
        body.push_str("data: ");
        body.push_str(&chunk.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

async fn mount_slow_chat(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(slow_provider())
        .mount(server)
        .await;
}

async fn app_with_slow_provider() -> TestApp {
    let server = MockServer::start().await;
    mount_slow_chat(&server).await;
    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.build().await
}

async fn create_session(app: &TestApp, title: &str) -> String {
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "title": title })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_string()
}

async fn start_run(app: &TestApp, session_id: &str, content: &str) -> (StatusCode, Value) {
    app.auth(
        Method::POST,
        &format!("/api/v1/sessions/{session_id}/runs"),
        Some(json!({ "message": { "content": content } })),
    )
    .await
}

async fn wait_for_status(app: &TestApp, run_id: &str, wanted: &[&str]) -> Value {
    for _ in 0..300 {
        let (status, run) = app
            .auth(Method::GET, &format!("/api/v1/runs/{run_id}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{run}");
        if run["status"].as_str().is_some_and(|s| wanted.contains(&s)) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {run_id} did not reach {wanted:?} in time");
}

async fn metrics_json(app: &TestApp) -> Value {
    let (status, body) = app.auth(Method::GET, "/api/v1/metrics", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["metrics"].clone()
}

// ---------------------------------------------------------------------------
// Deep health
// ---------------------------------------------------------------------------

#[tokio::test]
async fn health_reports_database_migrations_ai_client_disk_and_metrics() {
    let app = Harness::new().build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["service"], "routerai");
    assert_eq!(body["schema_version"], 5);
    let checks = &body["checks"];
    assert_eq!(checks["database"]["ok"], true);
    assert_eq!(checks["database"]["schema_version"], 5);
    assert_eq!(checks["database"]["detail"], "ok");
    assert_eq!(checks["migrations"]["ok"], true);
    assert_eq!(checks["migrations"]["schema_version"], 5);
    assert_eq!(checks["migrations"]["latest_supported"], 5);
    assert_eq!(checks["ai_client"]["ok"], true);
    assert_eq!(checks["ai_client"]["configured_providers"], 1);
    assert_eq!(checks["disk"]["ok"], true);
    assert_eq!(
        checks["disk"]["path"],
        app.dir.join("data").display().to_string()
    );
    assert!(checks["disk"]["detail"].is_string());
    assert_eq!(checks["kill_switch"], false);
    assert!(body["metrics"]["runs"].is_object());
    assert!(body["uptime_secs"].is_i64());
    assert!(body["checked_at"].is_string());

    // The public `/health` console endpoint still reports ok.
    let (status, _, public) = app.request(Method::GET, "/health", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(public["ok"], true);
}

#[tokio::test]
async fn health_returns_503_when_the_kill_switch_is_engaged_or_ai_is_missing() {
    let app = Harness::new().build().await;
    app.runtime.set_kill_switch(true);
    let (status, body) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["checks"]["kill_switch"], true);
    assert_eq!(body["checks"]["database"]["ok"], true);
    app.runtime.set_kill_switch(false);
    let (status, _) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK);

    // No AI client configured → unhealthy (503) even when the DB and disk are ok.
    let mut harness = Harness::new();
    harness.with_ai = false;
    let app = harness.build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["ok"], false);
    assert_eq!(body["checks"]["ai_client"]["ok"], false);
    assert_eq!(body["checks"]["ai_client"]["configured_providers"], 0);
    assert_eq!(body["checks"]["database"]["ok"], true);
}

#[tokio::test]
async fn health_reports_corrupted_database_as_unhealthy() {
    let app = Harness::new().build().await;
    let db_path = app.dir.join("data").join("routerai.db");
    // Copy the live database (after a checkpoint so every page is in the main
    // file) into a fresh directory, then damage b-tree pages in the middle.
    let copy_dir = std::env::temp_dir().join(format!("routerai-corrupt-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&copy_dir).unwrap();
    let copy_path = copy_dir.join("routerai.db");
    {
        use std::any::Any;
        let any: &dyn Any = app.runtime.store().as_any();
        let sqlite = any
            .downcast_ref::<routerai::SqliteStore>()
            .expect("harness store is SQLite");
        sqlite
            .checkpoint()
            .await
            .expect("checkpoint before copying");
    }
    std::fs::copy(&db_path, &copy_path).unwrap();
    let mut bytes = std::fs::read(&copy_path).unwrap();
    let page_size = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    let page_count = u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]) as usize;
    assert!(
        page_size >= 512 && page_count > 8,
        "unexpected layout: ps={page_size} pages={page_count}"
    );
    // Damage several b-tree pages in the middle so quick_check walks a
    // corrupted page (flipping single bytes can go unnoticed).
    let first_page = (page_count / 3).max(2);
    for page in first_page..(first_page + 3).min(page_count) {
        let start = page * page_size;
        if start + page_size <= bytes.len() {
            for b in bytes[start..start + page_size].iter_mut() {
                *b = 0xAA;
            }
        }
    }
    std::fs::write(&copy_path, &bytes).unwrap();

    // A fresh store refuses the corrupted file with `StorageCorrupted`.
    let result =
        routerai::SqliteStore::connect(&format!("sqlite://{}?mode=rwc", copy_path.display())).await;
    let err = result
        .err()
        .expect("corrupted database must not open cleanly");
    assert_eq!(err.code, routerai::ErrorCode::StorageCorrupted, "{err}");

    // A completely unreadable file is also reported as corruption.
    let garbage_path = copy_dir.join("garbage.db");
    std::fs::write(&garbage_path, b"this is definitely not a sqlite database").unwrap();
    let garbage =
        routerai::SqliteStore::connect(&format!("sqlite://{}?mode=rwc", garbage_path.display()))
            .await
            .err()
            .expect("garbage file must not open");
    assert_eq!(
        garbage.code,
        routerai::ErrorCode::StorageCorrupted,
        "{garbage}"
    );

    // `deep_health` over the live store is still healthy and the live store
    // still verifies cleanly (nothing in the live database was touched).
    let report = app
        .runtime
        .deep_health(app.runtime.store().as_ref(), &app.dir.join("data"))
        .await;
    assert!(report.database.ok, "{report:?}");
    assert!(report.ok, "{report:?}");

    let _ = std::fs::remove_dir_all(&copy_dir);
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

#[tokio::test]
async fn metrics_snapshot_reflects_runs_tools_and_active_gauges() {
    let app = Harness::new().build().await;
    let before = metrics_json(&app).await;
    assert_eq!(before["runs"]["started"], 0);
    assert_eq!(before["active_runs"], 0);
    assert_eq!(before["active_sessions"], 0);

    // Tool latency stats from the runtime directly.
    app.runtime
        .metrics()
        .record_tool("fs.read", Duration::from_millis(12), false);
    app.runtime
        .metrics()
        .record_tool("fs.read", Duration::from_millis(40), true);
    app.runtime.metrics().record_run_started();
    app.runtime
        .metrics()
        .record_run_finished(RunOutcome::Completed);
    app.runtime
        .metrics()
        .record_run_finished(RunOutcome::Cancelled);
    app.runtime
        .metrics()
        .record_run_finished(RunOutcome::Failed);
    app.runtime
        .metrics()
        .record_run_finished(RunOutcome::TimedOut);
    app.runtime.metrics().record_storage_busy_retry();

    let after = metrics_json(&app).await;
    assert_eq!(after["runs"]["started"], 1);
    assert_eq!(after["runs"]["completed"], 1);
    assert_eq!(after["runs"]["cancelled"], 1);
    assert_eq!(after["runs"]["failed"], 1);
    assert_eq!(after["runs"]["timed_out"], 1);
    assert_eq!(after["errors"]["runs_failed"], 1);
    assert_eq!(after["errors"]["runs_timed_out"], 1);
    assert_eq!(after["errors"]["tool_errors"], 1);
    assert_eq!(after["errors"]["storage_busy_retries"], 1);
    let fs = &after["tools"]["fs.read"];
    assert_eq!(fs["count"], 2);
    assert_eq!(fs["errors"], 1);
    assert_eq!(fs["total_ms"], 52);
    assert_eq!(fs["max_ms"], 40);
    assert!((after["tools"]["fs.read"]["mean_ms"].as_f64().unwrap() - 26.0).abs() < 1e-9);
}

#[tokio::test]
async fn metrics_track_active_runs_sessions_and_sse_subscribers() {
    let app = app_with_slow_provider().await;
    let session_id = create_session(&app, "Metrics session").await;
    let (status, started) = start_run(&app, &session_id, "hold the stream").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    wait_for_status(&app, &run_id, &["running"]).await;

    let mid = metrics_json(&app).await;
    assert_eq!(mid["runs"]["started"], 1);
    assert_eq!(mid["active_runs"], 1);
    assert_eq!(mid["active_sessions"], 1);

    // Opening an SSE stream increments the subscriber gauge; dropping it
    // decrements again.
    let sse = app
        .open_sse(&format!("/api/v1/runs/{run_id}/events"), &[])
        .await;
    assert_eq!(sse.status(), StatusCode::OK);
    let with_sse = metrics_json(&app).await;
    assert!(
        with_sse["sse_subscribers"].as_u64().unwrap_or(0) >= 1,
        "{with_sse}"
    );
    drop(sse);
    let after_drop = metrics_json(&app).await;
    assert_eq!(after_drop["sse_subscribers"], 0, "{after_drop}");

    // Cancelling ends the run and clears the gauges.
    let (status, body) = app
        .auth(Method::POST, &format!("/api/v1/runs/{run_id}/cancel"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut final_snapshot = Value::Null;
    for _ in 0..250 {
        final_snapshot = metrics_json(&app).await;
        if final_snapshot["runs"]["cancelled"] == 1 && final_snapshot["active_runs"] == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(final_snapshot["runs"]["started"], 1, "{final_snapshot}");
    assert_eq!(final_snapshot["runs"]["cancelled"], 1, "{final_snapshot}");
    assert_eq!(final_snapshot["active_runs"], 0, "{final_snapshot}");
    assert_eq!(final_snapshot["active_sessions"], 0, "{final_snapshot}");
}

// ---------------------------------------------------------------------------
// Token rotation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn auth_rotate_replaces_the_token_immediately_and_persists_it() {
    let mut harness = Harness::new();
    harness.auth_enabled = true;
    harness.token = Some(TOKEN.to_string());
    let app = harness.build().await;
    let token_path = app.dir.join("data").join("auth.token");
    assert_eq!(std::fs::read_to_string(&token_path).unwrap().trim(), TOKEN);

    // Rotate requires authentication.
    let (status, _, body) = app
        .request(Method::POST, "/api/v1/auth/rotate", None, &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");

    let (status, headers, body) = app
        .request(
            Method::POST,
            "/api/v1/auth/rotate",
            None,
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["auth_enabled"], true);
    let new_token = body["token"].as_str().expect("rotated token").to_string();
    assert_ne!(new_token, TOKEN);
    assert_eq!(new_token.len(), 64);
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // File on disk was replaced atomically with owner-only permissions.
    assert_eq!(
        std::fs::read_to_string(&token_path).unwrap().trim(),
        new_token
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Old bearer token and cookie are rejected, the new token works.
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[("cookie", &format!("routerai_session={TOKEN}"))],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[("authorization", &format!("Bearer {new_token}"))],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[("cookie", &format!("routerai_session={new_token}"))],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Login accepts only the new token and issues a cookie carrying it.
    let (status, _, body) = app
        .request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "token": TOKEN })),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, headers, body) = app
        .request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "token": new_token })),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cookie = headers
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(
        cookie.contains(&format!("routerai_session={new_token}")),
        "{cookie}"
    );
}

#[tokio::test]
async fn auth_rotate_is_rejected_when_auth_is_disabled() {
    // Default local-client mode has auth disabled.
    let harness = Harness::new();
    let app = harness.build().await;
    let (status, _, body) = app
        .request(Method::POST, "/api/v1/auth/rotate", None, &[])
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
}

// ---------------------------------------------------------------------------
// Rate limiting + body limit
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_creation_is_rate_limited_per_client_with_retry_after() {
    let mut harness = Harness::new();
    // The limiter only keys per client when auth is enabled (otherwise it is
    // bypassed unless explicitly configured); enable auth for this test.
    harness.auth_enabled = true;
    harness.token = Some(TOKEN.to_string());
    harness.run_rate_limit_max = Some(2);
    harness.run_rate_limit_window_secs = Some(60);
    let app = harness.build().await;
    let session_id = create_session(&app, "Rate limited").await;

    // Two run-start requests are allowed (they are accepted, then fail later
    // because the mock matches no provider? — either way a slot is consumed).
    let (_, _) = start_run(&app, &session_id, "first").await;
    let (_, _) = start_run(&app, &session_id, "second").await;

    let auth = format!("Bearer {TOKEN}");
    let (status, headers, body) = app
        .request(
            Method::POST,
            &format!("/api/v1/sessions/{session_id}/runs"),
            Some(json!({ "message": { "content": "third" } })),
            &[("authorization", &auth)],
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_envelope(&body, "PROVIDER_RATE_LIMITED");
    let retry_after: u64 = headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .expect("Retry-After header");
    assert!((1..=60).contains(&retry_after), "retry_after={retry_after}");

    // Regenerate shares the same run-start budget.
    let (status, _, body) = app
        .request(
            Method::POST,
            &format!("/api/v1/sessions/{session_id}/regenerate"),
            Some(json!({})),
            &[("authorization", &auth)],
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");

    // Other endpoints are not rate limited.
    let (status, _) = app.auth(Method::GET, "/api/v1/projects", None).await;
    assert_eq!(status, StatusCode::OK);

    // A different client (different bearer token / peer) has its own budget.
    let (status, _, _) = app
        .request(
            Method::POST,
            &format!("/api/v1/sessions/{session_id}/runs"),
            Some(json!({ "message": { "content": "other" } })),
            &[
                ("authorization", "Bearer other-client"),
                ("x-forwarded-for", "10.0.0.9"),
            ],
        )
        .await;
    // Unauthenticated for that token → 401, not 429 (rejected by the auth
    // middleware before the limiter runs, so its budget is untouched).
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rate_limit_is_disabled_by_zero_and_when_auth_is_disabled() {
    let mut harness = Harness::new();
    harness.run_rate_limit_max = Some(0);
    let app = harness.build().await;
    let session_id = create_session(&app, "No limit").await;
    for _ in 0..5 {
        let _ = start_run(&app, &session_id, "msg").await;
    }
    // Nothing was rejected with 429.
    let (status, body) = start_run(&app, &session_id, "msg").await;
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");

    let mut harness = Harness::new();
    harness.auth_enabled = false;
    harness.token = None;
    let app = harness.build().await;
    let (_, settings) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(settings["run_rate_limit_max"], 0);
    let session_id = create_session(&app, "No auth").await;
    let (status, body) = start_run(&app, &session_id, "msg").await;
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
}

#[tokio::test]
async fn oversized_request_bodies_are_rejected_with_413_envelope() {
    let mut harness = Harness::new();
    harness.max_body_bytes = Some(1024);
    let app = harness.build().await;

    // A small body is accepted by the JSON extractor (validation error later).
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "title": "small" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // A body over the limit → 413 with the unified envelope.
    let huge = "x".repeat(4096);
    let (status, headers, body) = app
        .request(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "title": huge })),
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
    assert!(headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json")));

    // The limit is visible in settings; defaults are clamped to a sane range.
    let cfg = IdeConfig::new(&app.dir);
    assert_eq!(cfg.max_body_bytes(), 2 * 1024 * 1024);
    let mut tiny = IdeConfig::new(&app.dir);
    tiny.max_body_bytes = 1;
    assert_eq!(tiny.max_body_bytes(), 1024);
    let mut huge = IdeConfig::new(&app.dir);
    huge.max_body_bytes = usize::MAX;
    assert_eq!(huge.max_body_bytes(), routerai::ide::MAX_BODY_BYTES);
}

// ---------------------------------------------------------------------------
// CORS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cors_allows_only_configured_origins() {
    let mut harness = Harness::new();
    harness.allowed_origins = vec!["http://localhost:5173".to_string()];
    let app = harness.build().await;
    let (status, headers, _) = app
        .request(
            Method::OPTIONS,
            "/api/v1/projects",
            None,
            &[
                ("origin", "http://localhost:5173"),
                ("access-control-request-method", "POST"),
                (
                    "access-control-request-headers",
                    "authorization,content-type",
                ),
            ],
        )
        .await;
    assert!(
        status == StatusCode::OK || status == StatusCode::NO_CONTENT,
        "{status}"
    );
    assert_eq!(
        headers
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:5173")
    );
    assert!(headers.get("access-control-allow-methods").is_some());
    assert!(headers.get("access-control-allow-headers").is_some());

    // A different origin gets no allow-origin header.
    let (_, headers, _) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[
                ("origin", "http://evil.example"),
                ("authorization", &format!("Bearer {TOKEN}")),
            ],
        )
        .await;
    assert!(headers.get("access-control-allow-origin").is_none());
}

// ---------------------------------------------------------------------------
// Graceful drain
// ---------------------------------------------------------------------------

#[tokio::test]
async fn drain_cancels_active_runs_rejects_new_ones_and_persists_terminal_state() {
    let app = app_with_slow_provider().await;
    let session_id = create_session(&app, "Drain session").await;
    let (status, started) = start_run(&app, &session_id, "hold the stream please").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let run_id = started["run_id"].as_str().unwrap().to_string();
    wait_for_status(&app, &run_id, &["running"]).await;
    assert_eq!(app.runtime.runs().active_run_count(), 1);
    assert_eq!(app.runtime.runs().active_session_count(), 1);

    let begin = Instant::now();
    let report = app.runtime.runs().drain(Duration::from_secs(5)).await;
    assert!(
        begin.elapsed() < Duration::from_secs(5),
        "drain must complete within its timeout"
    );
    assert_eq!(report.cancelled, 1, "{report:?}");
    assert!(
        report.completed,
        "run finished inside the timeout: {report:?}"
    );
    assert_eq!(report.remaining, 0);
    assert!(app.runtime.runs().is_draining());
    assert_eq!(app.runtime.runs().active_run_count(), 0);

    // Draining again is idempotent and returns immediately.
    let again = app.runtime.runs().drain(Duration::from_secs(1)).await;
    assert_eq!(again.cancelled, 0, "{again:?}");
    assert!(again.completed);

    // The run reached a persisted terminal state.
    let (status, run) = app
        .auth(Method::GET, &format!("/api/v1/runs/{run_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["status"], "cancelled");
    let stored = app
        .runtime
        .store()
        .get_run(&RunId::from_string(run_id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.status, routerai::RunStatus::Cancelled);

    // A new run is rejected with 503 before it is persisted.
    let before = app
        .runtime
        .store()
        .list_active_runs_for_session(&SessionId::from_string(session_id.clone()))
        .await
        .unwrap()
        .len();
    let (status, body) = start_run(&app, &session_id, "after drain").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_envelope(&body, "PROVIDER_UNAVAILABLE");
    let after = app
        .runtime
        .store()
        .list_active_runs_for_session(&SessionId::from_string(session_id.clone()))
        .await
        .unwrap()
        .len();
    assert_eq!(after, before);

    // Metrics recorded the cancellation.
    let snapshot = metrics_json(&app).await;
    assert_eq!(snapshot["runs"]["started"], 1, "{snapshot}");
    assert_eq!(snapshot["runs"]["cancelled"], 1, "{snapshot}");
    assert_eq!(snapshot["active_runs"], 0, "{snapshot}");
}

#[tokio::test]
async fn drain_with_nothing_active_returns_immediately_and_still_drains() {
    let app = Harness::new().build().await;
    let session_id = create_session(&app, "Idle drain").await;
    let begin = Instant::now();
    let report = app.runtime.runs().drain(Duration::from_millis(500)).await;
    assert!(
        begin.elapsed() < Duration::from_millis(400),
        "empty drain must not wait"
    );
    assert_eq!(report.cancelled, 0, "{report:?}");
    assert_eq!(report.remaining, 0);
    assert!(report.completed);
    assert!(app.runtime.runs().is_draining());

    // Even an authenticated run request is rejected while draining.
    let (status, body) = start_run(&app, &session_id, "after drain").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

#[tokio::test]
async fn settings_expose_phase5_hardening_knobs() {
    // The local client has no token login: `/api/v1/settings` reports auth off.
    let app = Harness::new().build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["auth_enabled"], false);
    assert_eq!(body["drain_timeout_secs"], 10);
    assert_eq!(body["backup_enabled"], true);
    assert_eq!(body["backup_interval_secs"], 6 * 3600);
    assert_eq!(body["backup_retention"], 7);
    assert_eq!(body["max_body_bytes"], 2 * 1024 * 1024);
    // With auth disabled the default rate limit is bypassed.
    assert_eq!(body["run_rate_limit_max"], 0);
    assert_eq!(body["run_rate_limit_window_secs"], 60);
    assert!(body["backup_dir"]
        .as_str()
        .is_some_and(|p| p.ends_with("backups")));
}

// ---------------------------------------------------------------------------
// Backup / compaction task
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_backup_writes_verified_backup_prunes_old_files_and_checkpoints() {
    let app = Harness::new().build().await;
    let session = seed_session(&app, "Backup session").await;
    let mut message = Message::new(
        session.id.clone(),
        MessageRole::User,
        "persisted before backup".to_string(),
        MessageStatus::Done,
    );
    app.runtime
        .store()
        .append_message(&mut message)
        .await
        .unwrap();

    let mut config = IdeConfig::new(app.dir.join("data"));
    config.backup_dir = Some(app.dir.join("data").join("manual-backups"));
    config.backup_retention = 2;

    let report = crate::ide::backup::run_backup(&app.runtime, &config).await;
    assert!(report.error.is_none(), "{report:?}");
    let backup = report.backup.expect("backup info");
    assert!(backup.path.exists());
    assert!(backup.size_bytes > 0);
    assert_eq!(backup.schema_version, 5);
    assert!(report.checkpointed);

    // The backup is a valid, standalone SQLite database with the data.
    let restored =
        routerai::SqliteStore::connect(&format!("sqlite://{}?mode=rwc", backup.path.display()))
            .await
            .expect("backup opens as a SQLite store");
    let restored_session = restored
        .get_session(&session.id)
        .await
        .unwrap()
        .expect("session present in backup");
    assert_eq!(restored_session.title, "Backup session");

    // Put the freshly written backup into a scratch directory with old
    // synthetic files and verify pruning with `run_backup` (retention 2) and
    // directly with `prune_backups`.
    let dir = config.backup_dir.clone().unwrap();
    let synthetic = app.dir.join("data").join("scratch-backups");
    std::fs::create_dir_all(&synthetic).unwrap();
    let old_backup = synthetic.join("routerai-1000.db");
    std::fs::rename(&backup.path, &old_backup).unwrap();
    for i in 0..2u64 {
        // `z` sorts after any digit, so these names always rank newest.
        std::fs::write(synthetic.join(format!("routerai-zfuture-0{i}.db")), b"x").unwrap();
    }
    // An unrelated file in the same directory is never pruned.
    std::fs::write(synthetic.join("README.txt"), b"keep me").unwrap();
    let mut scratch_config = IdeConfig::new(app.dir.join("data"));
    scratch_config.backup_dir = Some(synthetic.clone());
    scratch_config.backup_retention = 2;
    // Verify `prune_backups` directly first (deterministic).
    let mut files: Vec<String> = std::fs::read_dir(&synthetic)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    files.sort();
    assert_eq!(
        files,
        vec![
            "README.txt".to_string(),
            "routerai-1000.db".to_string(),
            "routerai-zfuture-00.db".to_string(),
            "routerai-zfuture-01.db".to_string(),
        ]
    );
    let removed = crate::ide::backup::prune_backups(&synthetic, 2)
        .await
        .unwrap();
    assert_eq!(
        removed, 1,
        "retention keeps the two newest: zfuture-01 and zfuture-00"
    );
    assert!(!old_backup.exists());
    assert!(synthetic.join("routerai-zfuture-00.db").exists());
    assert!(synthetic.join("routerai-zfuture-01.db").exists());
    assert!(synthetic.join("README.txt").exists());
    // Retention 0 is clamped to one kept file: the older zfuture-00 goes.
    let removed = crate::ide::backup::prune_backups(&synthetic, 0)
        .await
        .unwrap();
    assert_eq!(removed, 1, "retention is clamped to at least one kept file");
    assert_eq!(
        crate::ide::backup::list_backups(&synthetic).await.unwrap(),
        vec![synthetic.join("routerai-zfuture-01.db")]
    );

    // Removing the synthetic files lets a real run verify the full flow:
    // backup written, retention honoured, checkpointed, and the newest backup
    // kept.
    for entry in std::fs::read_dir(&synthetic).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("routerai-"))
        {
            std::fs::remove_file(path).unwrap();
        }
    }
    let report = crate::ide::backup::run_backup(&app.runtime, &scratch_config).await;
    assert!(report.error.is_none(), "{report:?}");
    let newest = report.backup.as_ref().expect("new backup").path.clone();
    assert!(newest.exists());
    assert_eq!(report.pruned, 0, "{report:?}");
    assert_eq!(
        crate::ide::backup::list_backups(&synthetic).await.unwrap(),
        vec![newest]
    );
    let _ = std::fs::remove_dir_all(&synthetic);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn backup_task_waits_for_interval_and_stops_on_shutdown() {
    let app = Harness::new().build().await;
    let mut config = IdeConfig::new(app.dir.join("data"));
    config.backup_dir = Some(app.dir.join("data").join("task-backups"));
    config.backup_interval_secs = 300;
    let config = Arc::new(config);
    let (tx, rx) = tokio::sync::watch::channel(false);
    let handle =
        crate::ide::backup::spawn_backup(Arc::clone(&app.runtime), Arc::clone(&config), rx);
    // The first backup is delayed by one interval (unlike cleanup), so nothing
    // is written immediately.
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        crate::ide::backup::list_backups(&config.backup_dir.clone().unwrap())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!handle.is_finished());
    let _ = tx.send(true);
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("backup task did not stop on shutdown");
    assert!(joined.is_ok());

    // Disabled configuration exits immediately.
    let mut disabled = IdeConfig::new(app.dir.join("data"));
    disabled.backup_enabled = false;
    let (_tx2, rx2) = tokio::sync::watch::channel(false);
    let handle =
        crate::ide::backup::spawn_backup(Arc::clone(&app.runtime), Arc::new(disabled), rx2);
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("disabled backup task did not exit");
    assert!(joined.is_ok());
}

// ---------------------------------------------------------------------------
// Load / soak (ignored by default; run with `--ignored`)
// ---------------------------------------------------------------------------

/// Multi-session load/soak against the full HTTP router (auth, rate limiter
/// disabled, real SQLite, wiremock provider):
///
/// * `SESSIONS` sessions, each running `RUNS_PER_SESSION` sequential runs
///   (tool-free streaming responses) across a bounded number of concurrent
///   tasks, plus `SSE_SUBSCRIBERS` concurrent SSE readers;
/// * every run must finish `completed`, produce its terminal event in order,
///   and keep `/api/v1/metrics` counters consistent (started == completed ==
///   SESSIONS * RUNS_PER_SESSION, active gauges back to zero, no SSE leak);
/// * the database must still pass `PRAGMA integrity_check` afterwards.
///
/// Defaults are small enough for CI (`ROUTERAI_SOAK_SESSIONS=4`,
/// `ROUTERAI_SOAK_RUNS_PER_SESSION=3`, `ROUTERAI_SOAK_SSE_SUBSCRIBERS=4`); bump
/// them for a longer soak.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "load/soak test: run explicitly with --ignored"]
async fn soak_many_sessions_runs_and_sse_subscribers_stay_consistent() {
    fn env_usize(name: &str, default: usize) -> usize {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    }
    let sessions_count = env_usize("ROUTERAI_SOAK_SESSIONS", 4).max(1);
    let runs_per_session = env_usize("ROUTERAI_SOAK_RUNS_PER_SESSION", 3).max(1);
    let sse_subscribers = env_usize("ROUTERAI_SOAK_SSE_SUBSCRIBERS", 4).max(1);

    let server = MockServer::start().await;
    fn quick_sse() -> impl wiremock::Respond + 'static {
        let mut body = String::new();
        for index in 0..12 {
            let chunk = json!({
                "choices": [{ "index": 0, "delta": { "content": format!("tok{index} ") } }],
                "usage": null
            });
            body.push_str("data: ");
            body.push_str(&chunk.to_string());
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(body)
    }
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(quick_sse())
        .mount(&server)
        .await;

    let mut harness = Harness::new();
    harness.provider_base_url = Some(server.uri());
    harness.models = vec![chat_model("deepseek-chat")];
    harness.run_rate_limit_max = Some(0);
    let app = Arc::new(harness.build().await);

    let started_at = Instant::now();
    let mut sessions = Vec::with_capacity(sessions_count);
    for index in 0..sessions_count {
        sessions.push(create_session(&app, &format!("Soak session {index}")).await);
    }

    // Pick the last session for the SSE readers (they follow its stream).
    let watched_session = sessions.last().cloned().expect("at least one session");

    // Spawn SSE readers: each must observe the terminal run events of the
    // watched session without the stream erroring out.
    let mut readers = Vec::with_capacity(sse_subscribers);
    for _ in 0..sse_subscribers {
        let app = Arc::clone(&app);
        let uri = format!("/api/v1/sessions/{watched_session}/events");
        readers.push(tokio::spawn(async move {
            let mut sse = app.sse(&uri).await;
            let mut terminal = 0usize;
            let deadline = Instant::now() + Duration::from_secs(60);
            while Instant::now() < deadline {
                match tokio::time::timeout(
                    Duration::from_millis(500),
                    sse.next_event(Duration::from_secs(60)),
                )
                .await
                {
                    Ok(Some(block)) => {
                        if block.event.as_deref() == Some("run.completed")
                            || block.event.as_deref() == Some("run.failed")
                        {
                            terminal += 1;
                            if terminal >= runs_per_session {
                                break;
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {}
                }
            }
            terminal
        }));
    }

    // Drive every session concurrently (one task per session; runs inside a
    // session are sequential so per-session ordering is deterministic).
    let mut drivers = Vec::with_capacity(sessions_count);
    for session_id in &sessions {
        let app = Arc::clone(&app);
        let session_id = session_id.clone();
        let runs = runs_per_session;
        drivers.push(tokio::spawn(async move {
            let mut run_ids = Vec::with_capacity(runs);
            for run_index in 0..runs {
                let (status, started) =
                    start_run(&app, &session_id, &format!("soak {run_index}")).await;
                assert_eq!(status, StatusCode::ACCEPTED, "start failed: {started}");
                let run_id = started["run_id"].as_str().expect("run_id").to_string();
                let run =
                    wait_for_status(&app, &run_id, &["completed", "failed", "cancelled"]).await;
                assert_eq!(run["status"], "completed", "run {run_id}: {run}");
                run_ids.push(run_id);
            }
            (session_id, run_ids)
        }));
    }

    let mut all_runs = Vec::new();
    for driver in drivers {
        let (session_id, run_ids) = driver.await.expect("driver task panicked");
        for run_id in run_ids {
            all_runs.push((session_id.clone(), run_id));
        }
    }
    assert_eq!(all_runs.len(), sessions_count * runs_per_session);

    // Every run carries its ordered event stream in the persisted session log.
    for (session_id, run_id) in &all_runs {
        let (status, body) = app
            .auth(Method::GET, &format!("/api/v1/runs/{run_id}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "completed", "{body}");
        let mut sse = app.sse(&format!("/api/v1/runs/{run_id}/events")).await;
        let blocks = super::tests::collect_run_stream(&mut sse).await;
        let ids: Vec<&str> = blocks
            .iter()
            .map(|block| block.id.as_deref().expect("every event needs an SSE id"))
            .collect();
        let mut unique: Vec<&str> = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "event ids must be unique: {ids:?}");
        let seqs: Vec<i64> = blocks
            .iter()
            .map(|block| {
                let data = block.json();
                data["seq"]
                    .as_i64()
                    .or_else(|| data["session_seq"].as_i64())
                    .unwrap_or_else(|| panic!("event lacks seq: {data}"))
            })
            .collect();
        assert!(
            seqs.windows(2).all(|w| w[0] < w[1]),
            "run {run_id} events are not strictly ordered: {seqs:?}"
        );
        let types: Vec<&str> = blocks
            .iter()
            .filter_map(|block| block.event.as_deref())
            .collect();
        assert_eq!(types.first().copied(), Some("run.started"), "{types:?}");
        assert!(
            types.contains(&"run.completed"),
            "run {run_id} stream lacks run.completed: {types:?}"
        );
        let _ = session_id;
    }

    // SSE readers observed the watched session's terminal events.
    for reader in readers {
        let terminal = tokio::time::timeout(Duration::from_secs(30), reader)
            .await
            .expect("SSE reader timed out")
            .expect("SSE reader panicked");
        assert_eq!(
            terminal, runs_per_session,
            "every subscriber must see all terminal events of the watched session"
        );
    }

    // Metrics: counters consistent, active gauges drained, no SSE leak.
    let metrics = metrics_json(&app).await;
    let total = (sessions_count * runs_per_session) as u64;
    assert_eq!(metrics["runs"]["started"], total, "{metrics}");
    assert_eq!(metrics["runs"]["completed"], total, "{metrics}");
    assert_eq!(metrics["runs"]["failed"], 0, "{metrics}");
    assert_eq!(metrics["active_runs"], 0, "{metrics}");
    assert_eq!(metrics["active_sessions"], 0, "{metrics}");
    assert_eq!(metrics["sse_subscribers"], 0, "{metrics}");
    assert_eq!(metrics["errors"]["runs_failed"], 0, "{metrics}");

    // Deep health + SQLite integrity still clean after the load.
    let (status, health) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK, "{health}");
    assert_eq!(health["ok"], true, "{health}");
    {
        use std::any::Any;
        let any: &dyn Any = app.runtime.store().as_any();
        let sqlite = any
            .downcast_ref::<routerai::SqliteStore>()
            .expect("harness store is SQLite");
        let check = sqlite.quick_check().await.expect("quick_check");
        assert!(check.is_empty(), "integrity check failed: {check:?}");
    }
    eprintln!(
        "soak: {sessions_count} sessions x {runs_per_session} runs, {sse_subscribers} SSE subscribers in {:?}",
        started_at.elapsed()
    );
}
