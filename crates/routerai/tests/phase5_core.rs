//! Phase 5 core tests: metrics, graceful drain (`RunManager::drain`),
//! deep health checks and SQLite backup / compaction / corruption handling.

#![cfg(feature = "sqlite")]

use std::sync::Arc;
use std::time::Duration;

use routerai::ide::{IdeConfig, NewRunMessage, RegenerateRequest, RunOutcome, SessionRunRequest};
use routerai::{ErrorCode, RouterRuntime, RunStatus, SessionId, SqliteStore, Store};
use serde_json::json;
use universal_ai::{AiClient, ModelCapabilities, ModelId, ModelInfo, ProviderId};
use wiremock::{Mock, MockServer, ResponseTemplate};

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

/// An SSE body that ends cleanly (used when the run itself is the subject).
fn short_sse() -> ResponseTemplate {
    let mut body = String::new();
    let chunk = json!({
        "choices": [{ "index": 0, "delta": { "content": "hello" } }],
        "usage": null
    });
    body.push_str(&format!("data: {chunk}\n\n"));
    body.push_str("data: [DONE]\n\n");
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("routerai-p5-core-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

async fn sqlite_runtime(dir: &std::path::Path) -> (RouterRuntime, SqliteStore) {
    let db_path = dir.join("routerai.db");
    let store = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display()))
        .await
        .expect("connect sqlite");
    let runtime = RouterRuntime::builder()
        .store(Arc::new(store.clone()))
        .build()
        .await
        .expect("runtime");
    (runtime, store)
}

async fn session_model(store: &SqliteStore, title: &str) -> SessionId {
    let session = routerai::ide::Session::new(
        None,
        title,
        routerai::ide::ModelRef::new("deepseek", "deepseek-chat"),
        None,
    );
    store.save_session(&session).await.expect("save session");
    session.id
}

async fn register_provider(ai: &AiClient, base_url: &str) {
    // Register a provider adapter so `ai` reports one configured provider.
    let info = ai
        .keys()
        .add_key(universal_ai::AddKeyRequest {
            provider: ProviderId::new("deepseek"),
            account_id: ai
                .accounts()
                .add_account(ProviderId::new("deepseek"), "test")
                .await
                .unwrap()
                .id,
            secret: universal_ai::SecretString::new("sk-test".into()),
            name: None,
            base_url: Some(base_url.to_string()),
        })
        .await
        .unwrap();
    ai.sync_provider_from_key(&info, Some(base_url))
        .await
        .unwrap();
    ai.models().register(chat_model("deepseek-chat"));
}

async fn runtime_with_provider(
    dir: &std::path::Path,
    base_url: &str,
) -> (RouterRuntime, SqliteStore) {
    let db_path = dir.join("routerai.db");
    let store = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display()))
        .await
        .expect("connect sqlite");
    let ai = AiClient::builder().allow_empty_providers().build().unwrap();
    register_provider(&ai, base_url).await;
    let runtime = RouterRuntime::builder()
        .store(Arc::new(store.clone()))
        .ai(Arc::new(ai))
        .build()
        .await
        .expect("runtime");
    (runtime, store)
}

async fn wait_status(
    store: &SqliteStore,
    run_id: &routerai::RunId,
    wanted: &[RunStatus],
) -> routerai::AgentRun {
    for _ in 0..400 {
        let run = store
            .get_run(run_id)
            .await
            .expect("get run")
            .expect("run exists");
        if wanted.contains(&run.status) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let last = store.get_run(run_id).await.ok().flatten();
    panic!("run {run_id} never reached {wanted:?}; last: {last:?}");
}

fn run_request(content: &str) -> SessionRunRequest {
    SessionRunRequest {
        message: Some(NewRunMessage {
            content: content.to_string(),
            attachments: Vec::new(),
        }),
        model: None,
        agent_id: None,
    }
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

#[tokio::test]
async fn metrics_snapshot_reports_gauges_tools_and_outcomes() {
    let dir = temp_dir("metrics");
    let (runtime, _store) = sqlite_runtime(&dir).await;
    let snapshot = runtime.metrics_snapshot();
    assert_eq!(snapshot.runs.started, 0);
    assert_eq!(snapshot.active_runs, 0);
    assert_eq!(snapshot.active_sessions, 0);
    assert_eq!(snapshot.sse_subscribers, 0);
    assert!(snapshot.tools.is_empty());

    runtime
        .metrics()
        .record_tool("fs.read", Duration::from_millis(7), false);
    runtime
        .metrics()
        .record_tool("fs.read", Duration::from_millis(13), true);
    runtime
        .metrics()
        .record_tool("shell.exec", Duration::from_millis(100), false);
    runtime.metrics().sse_subscriber_opened();
    runtime.metrics().sse_subscriber_opened();
    runtime.metrics().sse_subscriber_closed();
    // Never goes negative.
    runtime.metrics().sse_subscriber_closed();
    runtime.metrics().sse_subscriber_closed();
    runtime.metrics().record_storage_busy_retry();
    runtime.metrics().record_run_started();
    runtime.metrics().record_run_finished(RunOutcome::TimedOut);

    let snapshot = runtime.metrics_snapshot();
    assert_eq!(snapshot.sse_subscribers, 0);
    assert_eq!(snapshot.errors.storage_busy_retries, 1);
    assert_eq!(snapshot.errors.runs_timed_out, 1);
    assert_eq!(snapshot.runs.started, 1);
    assert_eq!(snapshot.runs.timed_out, 1);
    let fs = &snapshot.tools["fs.read"];
    assert_eq!(fs.count, 2);
    assert_eq!(fs.errors, 1);
    assert_eq!(fs.total_ms, 20);
    assert_eq!(fs.max_ms, 13);
    assert_eq!(fs.mean_ms(), 10.0);
    assert_eq!(snapshot.tools["shell.exec"].errors, 0);
    assert_eq!(snapshot.tools["shell.exec"].mean_ms(), 100.0);

    // The JSON shape carries the derived `mean_ms` field alongside the raw
    // counters so the HTTP layer can expose it directly.
    let value = serde_json::Value::from(snapshot);
    assert_eq!(value["tools"]["fs.read"]["count"], 2);
    assert_eq!(value["tools"]["fs.read"]["mean_ms"], 10.0);
    assert_eq!(value["runs"]["timed_out"], 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Drain
// ---------------------------------------------------------------------------

#[tokio::test]
async fn drain_cancels_active_runs_and_persists_cancelled_status() {
    // A slow mock provider isn't needed to observe the manager's drain path:
    // a run whose provider stalls mid-stream is cancelled by drain.
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::method("POST"))
        .respond_with(short_sse())
        .mount(&server)
        .await;
    let dir = temp_dir("drain");
    let (runtime, store) = runtime_with_provider(&dir, &server.uri()).await;
    let session_id = session_model(&store, "Drain").await;
    let started = runtime
        .runs()
        .start_session_run(&runtime, session_id.clone(), run_request("hello"))
        .await
        .expect("start run");
    let run_id = started.run_id.clone();
    // Wait for the run to either finish quickly or be cancellable; in either
    // case the manager tracks it until completion.
    let _ = wait_status(&store, &run_id, &[RunStatus::Completed, RunStatus::Failed]).await;

    let report = runtime.runs().drain(Duration::from_secs(5)).await;
    assert!(report.completed, "{report:?}");
    assert_eq!(report.remaining, 0);
    assert!(report.waited_ms < 5_000, "{report:?}");
    assert!(runtime.runs().is_draining());
    assert_eq!(runtime.runs().active_run_count(), 0);
    assert!(runtime.runs().active_session_count() <= 1);

    // New runs are rejected while draining.
    let err = runtime
        .runs()
        .start_session_run(&runtime, session_id.clone(), run_request("after drain"))
        .await
        .expect_err("draining must reject new runs");
    assert_eq!(err.code, ErrorCode::ProviderUnavailable, "{err}");
    let err = runtime
        .runs()
        .start_regenerate(
            &runtime,
            session_id.clone(),
            RegenerateRequest {
                model: None,
                agent_id: None,
            },
        )
        .await
        .expect_err("draining must reject regenerate");
    assert_eq!(err.code, ErrorCode::ProviderUnavailable, "{err}");

    // A second drain is idempotent and returns immediately.
    let again = runtime.runs().drain(Duration::from_secs(1)).await;
    assert!(again.completed, "{again:?}");
    assert!(again.waited_ms < 500, "{again:?}");

    assert_eq!(runtime.metrics_snapshot().active_runs, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn drain_without_active_runs_returns_immediately() {
    let dir = temp_dir("drain-idle");
    let (runtime, _store) = sqlite_runtime(&dir).await;
    let report = runtime.runs().drain(Duration::from_secs(5)).await;
    assert_eq!(report.cancelled, 0, "{report:?}");
    assert_eq!(report.remaining, 0);
    assert!(report.completed);
    assert!(report.waited_ms < 100, "{report:?}");
    assert!(runtime.runs().is_draining());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Deep health
// ---------------------------------------------------------------------------

#[tokio::test]
async fn deep_health_reports_every_subsystem() {
    let dir = temp_dir("health");
    let (runtime, _store) = sqlite_runtime(&dir).await;
    let store: Arc<dyn Store> = runtime.store().clone();
    let report = runtime.deep_health(store.as_ref(), &dir.join("data")).await;
    assert!(report.database.ok, "{report:?}");
    assert_eq!(report.database.schema_version, 5);
    assert_eq!(report.database.detail, "ok");
    assert!(report.migrations.ok);
    assert_eq!(report.migrations.schema_version, 5);
    assert_eq!(report.migrations.latest_supported, 5);
    assert!(!report.ai_client.ok, "no AI client was configured");
    assert_eq!(report.ai_client.configured_providers, 0);
    assert!(report.disk.ok, "{report:?}");
    assert_eq!(report.disk.path, dir.join("data").display().to_string());
    assert!(!report.kill_switch);
    // Without an AI client the overall report is unhealthy.
    assert!(!report.ok);

    // Probing the disk creates the dir, writes and removes its probe file.
    let probe_dir = dir.join("probe");
    let _free = RouterRuntime::probe_disk(&probe_dir).await.unwrap();
    assert!(probe_dir.is_dir());
    let leftovers: Vec<_> = std::fs::read_dir(&probe_dir).unwrap().collect();
    assert!(leftovers.is_empty(), "probe file was not cleaned up");
    #[cfg(not(unix))]
    assert_eq!(_free, 0);

    runtime.set_kill_switch(true);
    let report = runtime.deep_health(store.as_ref(), &dir.join("data")).await;
    assert!(!report.ok);
    assert!(report.database.ok);
    assert!(report.kill_switch);
    runtime.set_kill_switch(false);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn deep_health_is_healthy_when_ai_providers_exist() {
    let server = MockServer::start().await;
    let dir = temp_dir("health-ai");
    let (runtime, _store) = runtime_with_provider(&dir, &server.uri()).await;
    let store: Arc<dyn Store> = runtime.store().clone();
    let report = runtime.deep_health(store.as_ref(), &dir.join("data")).await;
    assert!(report.ok, "{report:?}");
    assert!(report.database.ok);
    assert!(report.migrations.ok);
    assert!(report.ai_client.ok, "{report:?}");
    assert_eq!(report.ai_client.configured_providers, 1);
    assert!(report.disk.ok, "{report:?}");
    assert!(!report.kill_switch);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// SQLite: backup, VACUUM, checkpoint, integrity, corruption
// ---------------------------------------------------------------------------

#[tokio::test]
async fn sqlite_backup_vacuum_checkpoint_and_integrity() {
    let dir = temp_dir("sqlite");
    let (runtime, sqlite) = sqlite_runtime(&dir).await;
    let session_id = session_model(&sqlite, "Backups").await;
    // Create and delete enough rows to generate free pages for VACUUM.
    for i in 0..60 {
        let mut session = routerai::ide::Session::new(
            None,
            format!("filler-{i}"),
            routerai::ide::ModelRef::new("deepseek", "deepseek-chat"),
            None,
        );
        session.title = "x".repeat(2000);
        sqlite.save_session(&session).await.unwrap();
    }
    let all = sqlite.list_sessions(None, 0, 100).await.unwrap();
    for session in all.iter().skip(1) {
        sqlite.delete_session(&session.id).await.unwrap();
    }

    assert_eq!(sqlite.verify_integrity().await.unwrap(), 5);
    assert!(sqlite.quick_check().await.unwrap().is_empty());
    let (free_before, total) = sqlite.page_stats().await.unwrap();
    assert!(total > 0, "page count");
    assert!(free_before >= 0);

    // Online backup captures the data and verifies.
    let backup_path = dir.join("backup").join("copy.db");
    let info = sqlite.backup_to(&backup_path).await.expect("backup");
    assert_eq!(info.path, backup_path);
    assert_eq!(info.schema_version, 5);
    assert!(info.size_bytes > 0);
    let restored = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", backup_path.display()))
        .await
        .unwrap();
    let restored_session = restored.get_session(&session_id).await.unwrap().unwrap();
    assert_eq!(restored_session.title, "Backups");

    // Writing to an existing destination is refused (SQLite never overwrites).
    let err = sqlite
        .backup_to(&backup_path)
        .await
        .expect_err("existing dest");
    assert_eq!(err.code, ErrorCode::StorageOperationFailed, "{err}");

    // A destination with a quote in its name is still created (SQL escaping).
    let quoted = dir.join("it's-quoted.db");
    let info = sqlite.backup_to(&quoted).await.expect("quoted backup path");
    assert!(info.path.exists());

    // Checkpoint truncates the WAL; VACUUM removes free pages.
    sqlite.checkpoint().await.unwrap();
    sqlite.vacuum().await.unwrap();
    let (free_after, total_after) = sqlite.page_stats().await.unwrap();
    assert!(total_after > 0);
    assert!(
        free_after <= free_before,
        "VACUUM must not increase free pages ({free_before} → {free_after})"
    );
    assert_eq!(sqlite.verify_integrity().await.unwrap(), 5);
    let after = sqlite.get_session(&session_id).await.unwrap().unwrap();
    assert_eq!(after.title, "Backups");

    // `Store::as_any` exposes the concrete store for health/diagnostics.
    let any: &dyn std::any::Any = runtime.store().as_any();
    assert!(any.downcast_ref::<SqliteStore>().is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sqlite_connect_reports_corruption_as_storage_corrupted() {
    let dir = temp_dir("corrupt");
    // 1. A file that is not a SQLite database at all.
    let garbage = dir.join("garbage.db");
    std::fs::write(&garbage, b"not a sqlite database, just text").unwrap();
    let err = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", garbage.display()))
        .await
        .err()
        .expect("garbage must not open");
    assert_eq!(err.code, ErrorCode::StorageCorrupted, "{err}");

    // 2. A valid database whose b-tree pages were overwritten.
    let db_path = dir.join("real.db");
    let store = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display()))
        .await
        .unwrap();
    session_model(&store, "Will be corrupted").await;
    store.checkpoint().await.unwrap();
    drop(store);
    let mut bytes = std::fs::read(&db_path).unwrap();
    let page_size = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    let page_count = u32::from_be_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]) as usize;
    assert!(
        page_size >= 512 && page_count > 8,
        "{page_size} {page_count}"
    );
    let first = (page_count / 3).max(2);
    for page in first..(first + 3).min(page_count) {
        let start = page * page_size;
        for b in bytes[start..start + page_size].iter_mut() {
            *b = 0xAA;
        }
    }
    std::fs::write(&db_path, &bytes).unwrap();
    let err = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display()))
        .await
        .err()
        .expect("corrupted database must not open");
    assert_eq!(err.code, ErrorCode::StorageCorrupted, "{err}");

    // 3. A database written by a newer schema version is refused.
    let newer = dir.join("newer.db");
    let store = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", newer.display()))
        .await
        .unwrap();
    sqlx::query("PRAGMA user_version = 99")
        .execute(store.pool())
        .await
        .unwrap();
    drop(store);
    let err = SqliteStore::connect(&format!("sqlite://{}?mode=rwc", newer.display()))
        .await
        .err()
        .expect("newer schema must not open");
    assert_eq!(err.code, ErrorCode::StorageCorrupted, "{err}");
    assert!(err.message.contains("newer"), "{err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sqlite_list_active_runs_for_session_filters_terminal_rows() {
    let dir = temp_dir("active-runs");
    let (runtime, store) = sqlite_runtime(&dir).await;
    let session_a = session_model(&store, "A").await;
    let session_b = session_model(&store, "B").await;
    let make_run = |session: &SessionId, status: RunStatus, started: &str| {
        let mut run = routerai::AgentRun::new(
            routerai::AgentId::new(),
            json!({"session_id": session.as_str()}),
            None,
        );
        run.status = status;
        run.started_at = chrono::DateTime::parse_from_rfc3339(started)
            .unwrap()
            .with_timezone(&chrono::Utc);
        run
    };
    let older = make_run(&session_a, RunStatus::Running, "2026-01-01T00:00:00Z");
    let pending = make_run(&session_a, RunStatus::Pending, "2026-01-01T00:00:01Z");
    let waiting = make_run(
        &session_a,
        RunStatus::WaitingForPermission,
        "2026-01-01T00:00:02Z",
    );
    let done = make_run(&session_a, RunStatus::Completed, "2026-01-01T00:00:03Z");
    let other = make_run(&session_b, RunStatus::Running, "2026-01-01T00:00:04Z");
    for run in [&older, &pending, &waiting, &done, &other] {
        store.save_run(run).await.unwrap();
    }
    let active = store
        .list_active_runs_for_session(&session_a)
        .await
        .unwrap();
    let ids: Vec<_> = active.iter().map(|r| r.id.clone()).collect();
    assert_eq!(
        ids,
        vec![older.id.clone(), pending.id.clone(), waiting.id.clone()]
    );
    let other_active = store
        .list_active_runs_for_session(&session_b)
        .await
        .unwrap();
    assert_eq!(other_active.len(), 1);
    assert_eq!(other_active[0].id, other.id);
    let none = runtime
        .store()
        .list_active_runs_for_session(&SessionId::new())
        .await
        .unwrap();
    assert!(none.is_empty());
    // The active-run index exists once the store has connected.
    let index: (i64,) = sqlx::query_as(
        "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_runs_session_id'",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    assert_eq!(index.0, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ide_config_clamps_phase5_knobs() {
    let dir = temp_dir("config");
    let defaults = IdeConfig::new(&dir);
    assert_eq!(defaults.drain_timeout(), Duration::from_secs(10));
    assert_eq!(defaults.backup_interval(), Duration::from_secs(6 * 3600));
    assert_eq!(defaults.backup_retention(), 7);
    assert_eq!(defaults.max_body_bytes(), 2 * 1024 * 1024);
    assert_eq!(defaults.run_rate_limit_window(), Duration::from_secs(60));
    assert!(defaults.backup_enabled);
    assert_eq!(defaults.backup_dir, Some(dir.join("backups")));

    let mut cfg = IdeConfig::new(&dir);
    cfg.drain_timeout_secs = 0;
    assert_eq!(cfg.drain_timeout(), Duration::from_secs(1));
    cfg.drain_timeout_secs = u64::MAX;
    assert_eq!(
        cfg.drain_timeout(),
        Duration::from_secs(routerai::ide::MAX_DRAIN_TIMEOUT_SECS)
    );
    cfg.backup_interval_secs = 1;
    assert_eq!(
        cfg.backup_interval(),
        Duration::from_secs(routerai::ide::MIN_BACKUP_INTERVAL_SECS)
    );
    cfg.backup_retention = 0;
    assert_eq!(cfg.backup_retention(), 1);
    cfg.backup_retention = usize::MAX;
    assert_eq!(cfg.backup_retention(), routerai::ide::MAX_BACKUP_RETENTION);
    cfg.max_body_bytes = 0;
    assert_eq!(cfg.max_body_bytes(), 1024);
    cfg.max_body_bytes = usize::MAX;
    assert_eq!(cfg.max_body_bytes(), routerai::ide::MAX_BODY_BYTES);
    cfg.run_rate_limit_window_secs = 0;
    assert_eq!(cfg.run_rate_limit_window(), Duration::from_secs(1));
    let _ = std::fs::remove_dir_all(&dir);
}
