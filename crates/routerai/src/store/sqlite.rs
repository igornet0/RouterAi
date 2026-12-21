//! SQLite persistence for RouterAi.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use sqlx::Row;

use crate::adapter::SinkTarget;
use crate::agent::Agent;
use crate::audit::AuditEntry;
use crate::eval::{Dataset, TestCase};
use crate::event::Event;
use crate::handler::Handler;
use crate::ide::{IdeEvent, Message, MessageRole, Project, Session, SessionStatus};
use crate::ids::{AgentId, EventId, HandlerId, MessageId, ProjectId, RunId, ScheduleId, SessionId};
use crate::run::{AgentRun, RunStatus};
use crate::scheduler::Schedule;
use crate::store::{storage_err, Store};
use routerai_errors::{ErrorCategory, ErrorCode, ErrorSeverity, Result, UnifiedError};

/// Current schema version (`PRAGMA user_version`).
pub const SCHEMA_VERSION: i64 = 5;

/// Run one SQLite write operation with a short bounded retry on transient lock
/// contention.
///
/// The pool holds a single connection and write transactions start with
/// `BEGIN IMMEDIATE`, so in-process contention is normally queued by the pool
/// and inter-process writers wait on `busy_timeout`. This retry is the last
/// line of defence for the remaining cases (e.g. a WAL checkpoint or another
/// process holding an exclusive lock longer than `busy_timeout`). Retrying is
/// safe because an operation that reported `SQLITE_BUSY` /
/// `SQLITE_BUSY_SNAPSHOT` / `SQLITE_LOCKED` was rolled back / not applied: the
/// closure re-runs the whole statement or transaction.
async fn retry_busy<T, F>(op: F) -> Result<T>
where
    F: Fn() -> futures::future::BoxFuture<'static, Result<T>>,
{
    const ATTEMPTS: u32 = 6;
    let mut last_err: Option<UnifiedError> = None;
    for attempt in 0..ATTEMPTS {
        match op().await {
            Ok(value) => return Ok(value),
            Err(err) if attempt + 1 < ATTEMPTS && crate::store::is_transient_sqlite_lock(&err) => {
                on_busy_retry();
                last_err = Some(err);
                // 10, 20, 40, 80, 160 ms: long enough for the contending writer
                // to commit, short enough to stay within an HTTP request.
                let backoff = std::time::Duration::from_millis(10 << attempt.min(4));
                tokio::time::sleep(backoff).await;
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| UnifiedError::storage("SQLite retry loop exhausted")))
}

/// Global hook notified whenever `retry_busy` retries after a transient lock.
///
/// The runtime installs a hook that increments
/// `metrics.errors.storage_busy_retries`; `None` means retries are only logged.
static BUSY_RETRY_HOOK: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

/// Install the process-wide callback invoked on every SQLite busy retry
/// (first registration wins). Called by the runtime when it is built.
pub fn set_busy_retry_hook(hook: impl Fn() + Send + Sync + 'static) {
    let _ = BUSY_RETRY_HOOK.set(Box::new(hook));
}

fn on_busy_retry() {
    if let Some(hook) = BUSY_RETRY_HOOK.get() {
        hook();
    }
}

/// Maximum number of automatic backup files kept in the backup directory.
pub const DEFAULT_BACKUP_RETENTION: usize = 7;

/// Result of [`SqliteStore::backup_to`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    /// Destination file of the backup.
    pub path: std::path::PathBuf,
    /// Size of the backup file in bytes.
    pub size_bytes: u64,
    /// Schema version observed in the backup after it was written.
    pub schema_version: i64,
}

/// SQLite-backed store.
#[derive(Clone)]
pub struct SqliteStore {
    pool: SqlitePool,
}

impl SqliteStore {
    /// Connect and migrate.
    ///
    /// Opens the database with WAL journaling, foreign keys, a busy timeout and
    /// synchronous=NORMAL, then applies versioned migrations up to
    /// [`SCHEMA_VERSION`]. A database written by a newer schema version is
    /// refused rather than modified.
    pub async fn connect(url: &str) -> Result<Self> {
        let options = sqlx::sqlite::SqliteConnectOptions::from_str(url)
            .map_err(storage_err)?
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            // One connection: SQLite allows a single writer at a time anyway,
            // and a single connection removes in-process lock contention
            // between concurrent requests of the same server. Write
            // serialization is done by the pool queue; readers wait briefly.
            .max_connections(1)
            .connect_with(options)
            .await
            .map_err(|err| {
                // sqlx opens the file and reads the schema while connecting, so
                // a non-database or damaged file surfaces here as
                // `SQLITE_NOTADB` / `SQLITE_CORRUPT`; classify it as corruption.
                let mapped = storage_err(err);
                if is_corruption_error(&mapped) {
                    corruption_error(mapped.message)
                } else {
                    mapped
                }
            })?;
        let s = Self { pool };
        s.verify_integrity().await?;
        if let Err(err) = s.migrate().await {
            if is_corruption_error(&err) {
                return Err(corruption_error(err.to_string()));
            }
            return Err(err);
        }
        // Additive, idempotent expression indexes that may be introduced after
        // the schema version that created the table (kept outside versioned
        // migrations so old and new databases converge without a rebuild).
        for statement in ADDITIVE_INDEXES {
            if let Err(err) = sqlx::query(statement).execute(&s.pool).await {
                let err = storage_err(err);
                if is_corruption_error(&err) {
                    return Err(corruption_error(err.to_string()));
                }
                return Err(err);
            }
        }
        Ok(s)
    }

    /// Schema version currently stored in the database.
    pub async fn schema_version(&self) -> Result<i64> {
        read_user_version(&self.pool).await
    }

    /// Underlying connection pool (for diagnostics and migrations).
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Run SQLite's `PRAGMA quick_check` and return the reported problems
    /// (empty when the database is healthy).
    pub async fn quick_check(&self) -> Result<Vec<String>> {
        let rows = sqlx::query("PRAGMA quick_check")
            .fetch_all(&self.pool)
            .await
            .map_err(classify_integrity_error)?;
        let mut problems = Vec::new();
        for row in rows {
            let value: String = row.get::<String, _>(0);
            if !value.eq_ignore_ascii_case("ok") {
                problems.push(value);
            }
        }
        Ok(problems)
    }

    /// Whether an integrity check failure found inside SQLite is a genuine
    /// corruption error (as opposed to e.g. `SQLITE_BUSY`).
    pub fn is_corruption_error(err: &UnifiedError) -> bool {
        is_corruption_error(err)
    }

    /// Verify database integrity, mapping corruption to
    /// [`ErrorCode::StorageCorrupted`].
    ///
    /// Returns `Ok(schema_version)` on success; used by `connect` (at startup)
    /// and the deep health check.
    pub async fn verify_integrity(&self) -> Result<i64> {
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            Box::pin(async move {
                let problems = store.quick_check().await?;
                if !problems.is_empty() {
                    return Err(corruption_error(format!(
                        "database integrity check failed: {}",
                        problems.join("; ")
                    )));
                }
                let version = read_user_version(&store.pool).await?;
                if version > SCHEMA_VERSION {
                    return Err(corruption_error(format!(
                        "database schema version {version} is newer than supported {SCHEMA_VERSION}"
                    )));
                }
                Ok(version)
            })
        })
        .await
    }

    /// `(freelist_count, page_count)` from SQLite pragmas: the number of free
    /// pages and the total number of pages, used to decide when a `VACUUM` is
    /// worthwhile.
    pub async fn page_stats(&self) -> Result<(i64, i64)> {
        let free: (i64,) = sqlx::query_as("PRAGMA freelist_count")
            .fetch_one(&self.pool)
            .await
            .map_err(storage_err)?;
        let total: (i64,) = sqlx::query_as("PRAGMA page_count")
            .fetch_one(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok((free.0, total.0))
    }

    /// Run a full `VACUUM` (rebuilds the database file and reclaims free
    /// pages). Blocked while another connection holds a read transaction.
    pub async fn vacuum(&self) -> Result<()> {
        let store = self.clone();
        let started = std::time::Instant::now();
        retry_busy(move || {
            let store = store.clone();
            Box::pin(async move {
                sqlx::query("VACUUM")
                    .execute(&store.pool)
                    .await
                    .map_err(classify_integrity_error)?;
                Ok(())
            })
        })
        .await?;
        tracing::info!(
            duration_ms = started.elapsed().as_millis() as u64,
            "SQLite VACUUM complete"
        );
        Ok(())
    }

    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` to flush and shrink the WAL file.
    pub async fn checkpoint(&self) -> Result<()> {
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    /// Write a consistent online backup of the whole database to `dest` using
    /// `VACUUM INTO`.
    ///
    /// `dest` must not exist (SQLite refuses to overwrite); an existing file
    /// is reported as a storage error. The backup is verified with
    /// `PRAGMA quick_check` and its `user_version` before being returned, and
    /// any partial file left behind on failure is removed.
    pub async fn backup_to(&self, dest: &std::path::Path) -> Result<BackupInfo> {
        if dest.exists() {
            return Err(UnifiedError::storage(format!(
                "backup destination already exists: {}",
                dest.display()
            )));
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|err| {
                UnifiedError::storage(format!(
                    "cannot create backup directory {}: {err}",
                    parent.display()
                ))
            })?;
        }
        let dest_str = dest.to_str().ok_or_else(|| {
            UnifiedError::storage(format!(
                "backup path is not valid UTF-8: {}",
                dest.display()
            ))
        })?;
        let vacuum_sql = format!("VACUUM INTO '{}'", dest_str.replace('\'', "''"));
        if let Err(err) = sqlx::query(&vacuum_sql).execute(&self.pool).await {
            let _ = tokio::fs::remove_file(dest).await;
            return Err(storage_err(err));
        }
        match verify_backup_file(dest).await {
            Ok(schema_version) => {
                let size_bytes = tokio::fs::metadata(dest)
                    .await
                    .map(|meta| meta.len())
                    .map_err(|err| UnifiedError::storage(format!("backup stat failed: {err}")))?;
                Ok(BackupInfo {
                    path: dest.to_path_buf(),
                    size_bytes,
                    schema_version,
                })
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(dest).await;
                Err(err)
            }
        }
    }

    async fn migrate(&self) -> Result<()> {
        let current = read_user_version(&self.pool).await?;
        if current > SCHEMA_VERSION {
            return Err(UnifiedError::new(
                ErrorCode::StorageCorrupted,
                ErrorCategory::Storage,
                ErrorSeverity::Error,
                format!(
                    "database schema version {current} is newer than supported {SCHEMA_VERSION}"
                ),
            ));
        }
        if current == SCHEMA_VERSION {
            return Ok(());
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(storage_err)?;
        if current < 1 {
            // v0 → v1: the original RouterAi tables (idempotent, additive) plus
            // the IDE domain tables.
            for statement in V1_STATEMENTS {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
            }
        }
        if current < 2 {
            // v1 → v2: sequenced, replayable IDE events (additive; existing
            // tables and rows are left untouched).
            for statement in V2_STATEMENTS {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
            }
        }
        if current < 3 {
            // v2 → v3: permission requests and grants (additive).
            for statement in V3_STATEMENTS {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
            }
        }
        if current < 4 {
            // v3 → v4: long-lived agent state and memory (additive).
            for statement in V4_STATEMENTS {
                sqlx::query(statement)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
            }
        }
        if current < 5 {
            // v4 → v5: per-session context level (`default|low|medium|high`).
            // `ALTER TABLE … ADD COLUMN` has no `IF NOT EXISTS` in SQLite; the
            // duplicate-column error is ignored so a partially migrated file is
            // still accepted.
            let alter = sqlx::query(
                "ALTER TABLE sessions ADD COLUMN context_level TEXT NOT NULL DEFAULT 'default'",
            )
            .execute(&mut *tx)
            .await;
            if let Err(err) = alter {
                let msg = err.to_string();
                if !msg.contains("duplicate column name") {
                    return Err(storage_err(err));
                }
            }
        }
        sqlx::query(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
            .execute(&mut *tx)
            .await
            .map_err(storage_err)?;
        tx.commit().await.map_err(storage_err)?;
        Ok(())
    }
}

use std::str::FromStr;

/// v1 schema. Every statement is idempotent (`IF NOT EXISTS`).
const V1_STATEMENTS: &[&str] = &[
    // --- original RouterAi tables (v0) ---
    "CREATE TABLE IF NOT EXISTS events (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS handlers (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS agents (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS runs (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL,
        started_at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS schedules (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS sink_targets (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS test_cases (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS datasets (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS audit_log (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL,
        at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    )",
    // --- IDE domain (v1) ---
    "CREATE TABLE IF NOT EXISTS projects (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        root_path TEXT NOT NULL UNIQUE,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_projects_root_path ON projects(root_path)",
    "CREATE TABLE IF NOT EXISTS sessions (
        id TEXT PRIMARY KEY,
        project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        model_provider TEXT NOT NULL,
        model_name TEXT NOT NULL,
        agent_id TEXT,
        status TEXT NOT NULL DEFAULT 'idle',
        context_level TEXT NOT NULL DEFAULT 'default',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_sessions_project ON sessions(project_id)",
    "CREATE INDEX IF NOT EXISTS idx_sessions_updated ON sessions(updated_at DESC)",
    "CREATE TABLE IF NOT EXISTS messages (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        run_id TEXT,
        seq INTEGER NOT NULL,
        role TEXT NOT NULL,
        content TEXT NOT NULL,
        status TEXT NOT NULL,
        model TEXT,
        created_at TEXT NOT NULL,
        attachments_json TEXT NOT NULL DEFAULT '[]',
        tool_calls_json TEXT NOT NULL DEFAULT '[]',
        UNIQUE(session_id, seq)
    )",
    "CREATE INDEX IF NOT EXISTS idx_messages_session_seq ON messages(session_id, seq)",
    "CREATE INDEX IF NOT EXISTS idx_runs_started_at ON runs(started_at DESC)",
];

/// v2 schema: sequenced IDE events. Every statement is idempotent.
///
/// `seq` is unique per run (and per session for session-only events where
/// `run_id IS NULL`); `session_seq` orders every session-scoped event across
/// runs. SQLite treats `NULL`s as distinct in unique indexes, hence the partial
/// indexes.
const V2_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS ide_events (
        id TEXT PRIMARY KEY,
        session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
        run_id TEXT,
        seq INTEGER NOT NULL,
        session_seq INTEGER,
        type TEXT NOT NULL,
        timestamp TEXT NOT NULL,
        payload_json TEXT NOT NULL
    )",
    "CREATE UNIQUE INDEX IF NOT EXISTS idx_ide_events_run_seq
        ON ide_events(run_id, seq) WHERE run_id IS NOT NULL",
    "CREATE UNIQUE INDEX IF NOT EXISTS idx_ide_events_session_session_seq
        ON ide_events(session_id, session_seq) WHERE session_id IS NOT NULL",
    "CREATE UNIQUE INDEX IF NOT EXISTS idx_ide_events_session_only_seq
        ON ide_events(session_id, seq) WHERE session_id IS NOT NULL AND run_id IS NULL",
    "CREATE INDEX IF NOT EXISTS idx_ide_events_session ON ide_events(session_id)",
    "CREATE INDEX IF NOT EXISTS idx_ide_events_timestamp ON ide_events(timestamp)",
];

/// v3 schema: permission requests and grants. Every statement is idempotent.
///
/// `permission_requests` rows cascade with their session (`ON DELETE CASCADE`);
/// `permission_grants` are independent of sessions so `allow_project` /
/// `always` grants survive session deletion and are removed explicitly (or
/// when a project is deleted).
const V3_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS permission_requests (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        run_id TEXT NOT NULL,
        json TEXT NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL,
        expires_at TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_permission_requests_session
        ON permission_requests(session_id)",
    "CREATE INDEX IF NOT EXISTS idx_permission_requests_run
        ON permission_requests(run_id)",
    "CREATE INDEX IF NOT EXISTS idx_permission_requests_status_created
        ON permission_requests(status, created_at DESC)",
    "CREATE INDEX IF NOT EXISTS idx_permission_requests_expires
        ON permission_requests(expires_at)",
    "CREATE TABLE IF NOT EXISTS permission_grants (
        id TEXT PRIMARY KEY,
        json TEXT NOT NULL,
        permission TEXT NOT NULL,
        session_id TEXT,
        project_id TEXT,
        created_at TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_permission_grants_permission
        ON permission_grants(permission)",
    "CREATE INDEX IF NOT EXISTS idx_permission_grants_session
        ON permission_grants(session_id)",
    "CREATE INDEX IF NOT EXISTS idx_permission_grants_project
        ON permission_grants(project_id)",
];

/// v4 schema: long-lived agent state and memory. Every statement is idempotent.
///
/// `agent_states` is keyed by `(agent_id, subject_id)`; `agent_memory` rows
/// keep the item id as primary key with the subject and creation time indexed
/// for listing. Both are independent of sessions/agents rows so documents and
/// facts survive agent edits and session cleanup until removed explicitly.
const V4_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS agent_states (
        agent_id TEXT NOT NULL,
        subject_id TEXT NOT NULL,
        json TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (agent_id, subject_id)
    )",
    "CREATE INDEX IF NOT EXISTS idx_agent_states_agent ON agent_states(agent_id)",
    "CREATE INDEX IF NOT EXISTS idx_agent_states_updated ON agent_states(updated_at DESC)",
    "CREATE TABLE IF NOT EXISTS agent_memory (
        id TEXT PRIMARY KEY,
        agent_id TEXT NOT NULL,
        subject_id TEXT,
        json TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_agent_memory_agent ON agent_memory(agent_id, created_at)",
    "CREATE INDEX IF NOT EXISTS idx_agent_memory_agent_subject
        ON agent_memory(agent_id, subject_id)",
];

/// Additive, idempotent indexes applied on every connect independently of
/// `PRAGMA user_version`. They only accelerate existing queries.
const ADDITIVE_INDEXES: &[&str] = &[
    // Active-run lookup by session (`list_active_runs_for_session`).
    "CREATE INDEX IF NOT EXISTS idx_runs_session_id
        ON runs(json_extract(json, '$.input.session_id'))",
];

/// Error message used when SQLite reports a corrupted database file.
pub fn is_corruption_error(err: &UnifiedError) -> bool {
    err.code == ErrorCode::StorageCorrupted
        || err.message.contains("database disk image is malformed")
        || err.message.contains("file is not a database")
        || err.message.contains("database malformed")
        || err.message.contains("SQLITE_CORRUPT")
        || err.message.contains("(code: 11)")
        || err.message.contains("(code: 26)")
}

fn corruption_error(message: impl Into<String>) -> UnifiedError {
    UnifiedError::storage_corrupted(message)
}

fn classify_integrity_error(err: sqlx::Error) -> UnifiedError {
    let mapped = storage_err(err);
    if is_corruption_error(&mapped) {
        corruption_error(mapped.message)
    } else {
        mapped
    }
}

/// Open a backup file independently and verify it with `PRAGMA quick_check`
/// and `PRAGMA user_version`.
async fn verify_backup_file(path: &std::path::Path) -> Result<i64> {
    let url = format!("sqlite://{}?mode=ro", path.display());
    let opts = sqlx::sqlite::SqliteConnectOptions::from_str(&url)
        .map_err(storage_err)?
        .create_if_missing(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .map_err(classify_integrity_error)?;
    let check: std::result::Result<Vec<String>, sqlx::Error> = async {
        let rows = sqlx::query("PRAGMA quick_check").fetch_all(&pool).await?;
        let mut problems = Vec::new();
        for row in rows {
            let value: String = row.get::<String, _>(0);
            if !value.eq_ignore_ascii_case("ok") {
                problems.push(value);
            }
        }
        Ok(problems)
    }
    .await;
    let version = read_user_version(&pool).await;
    pool.close().await;
    let problems = check.map_err(classify_integrity_error)?;
    if !problems.is_empty() {
        return Err(corruption_error(format!(
            "backup integrity check failed: {}",
            problems.join("; ")
        )));
    }
    version
}

async fn read_user_version(pool: &SqlitePool) -> Result<i64> {
    let row = sqlx::query("PRAGMA user_version")
        .fetch_one(pool)
        .await
        .map_err(storage_err)?;
    Ok(row.get::<i64, _>(0))
}

fn decode_json<T: serde::de::DeserializeOwned>(json: &str) -> Result<T> {
    serde_json::from_str(json).map_err(storage_err)
}

#[async_trait]
impl Store for SqliteStore {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    async fn schema_version(&self) -> Result<i64> {
        read_user_version(&self.pool).await
    }

    async fn save_event(&self, event: &Event) -> Result<()> {
        let json = serde_json::to_string(event).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO events (id, json, created_at) VALUES (?, ?, ?)")
            .bind(event.id.to_string())
            .bind(json)
            .bind(event.timestamp.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_events(&self, limit: usize) -> Result<Vec<Event>> {
        let rows = sqlx::query("SELECT json FROM events ORDER BY created_at DESC LIMIT ?")
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(decode_json(&row.get::<String, _>("json"))?);
        }
        out.reverse();
        Ok(out)
    }

    async fn get_event(&self, id: &EventId) -> Result<Option<Event>> {
        let row = sqlx::query("SELECT json FROM events WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(match row {
            Some(r) => Some(decode_json(&r.get::<String, _>("json"))?),
            None => None,
        })
    }

    async fn save_handler(&self, handler: &Handler) -> Result<()> {
        let json = serde_json::to_string(handler).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO handlers (id, json) VALUES (?, ?)")
            .bind(handler.id.to_string())
            .bind(json)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_handlers(&self) -> Result<Vec<Handler>> {
        let rows = sqlx::query("SELECT json FROM handlers")
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn get_handler(&self, id: &HandlerId) -> Result<Option<Handler>> {
        let row = sqlx::query("SELECT json FROM handlers WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(match row {
            Some(r) => Some(decode_json(&r.get::<String, _>("json"))?),
            None => None,
        })
    }

    async fn delete_handler(&self, id: &HandlerId) -> Result<()> {
        sqlx::query("DELETE FROM handlers WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_agent(&self, agent: &Agent) -> Result<()> {
        let json = serde_json::to_string(agent).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO agents (id, json) VALUES (?, ?)")
            .bind(agent.id.to_string())
            .bind(json)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_agents(&self) -> Result<Vec<Agent>> {
        let rows = sqlx::query("SELECT json FROM agents")
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn get_agent(&self, id: &AgentId) -> Result<Option<Agent>> {
        let row = sqlx::query("SELECT json FROM agents WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(match row {
            Some(r) => Some(decode_json(&r.get::<String, _>("json"))?),
            None => None,
        })
    }

    async fn delete_agent(&self, id: &AgentId) -> Result<()> {
        sqlx::query("DELETE FROM agents WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_run(&self, run: &AgentRun) -> Result<()> {
        let run_for_retry = run.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let run = run_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let json = serde_json::to_string(&run).map_err(storage_err)?;
                sqlx::query("INSERT OR REPLACE INTO runs (id, json, started_at) VALUES (?, ?, ?)")
                    .bind(run.id.to_string())
                    .bind(json)
                    .bind(run.started_at.to_rfc3339())
                    .execute(&store.pool)
                    .await
                    .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }
    async fn list_runs(&self, limit: usize) -> Result<Vec<AgentRun>> {
        let rows = sqlx::query("SELECT json FROM runs ORDER BY started_at DESC LIMIT ?")
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn get_run(&self, id: &RunId) -> Result<Option<AgentRun>> {
        let row = sqlx::query("SELECT json FROM runs WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(match row {
            Some(r) => Some(decode_json(&r.get::<String, _>("json"))?),
            None => None,
        })
    }

    async fn delete_run(&self, id: &RunId) -> Result<()> {
        let id_for_retry = id.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let id = id_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let mut tx = store
                    .pool
                    .begin_with("BEGIN IMMEDIATE")
                    .await
                    .map_err(storage_err)?;
                sqlx::query("DELETE FROM ide_events WHERE run_id = ?")
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
                sqlx::query("DELETE FROM runs WHERE id = ?")
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }
    async fn save_schedule(&self, schedule: &Schedule) -> Result<()> {
        let json = serde_json::to_string(schedule).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO schedules (id, json) VALUES (?, ?)")
            .bind(schedule.id.to_string())
            .bind(json)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_schedules(&self) -> Result<Vec<Schedule>> {
        let rows = sqlx::query("SELECT json FROM schedules")
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn delete_schedule(&self, id: &ScheduleId) -> Result<()> {
        sqlx::query("DELETE FROM schedules WHERE id = ?")
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_sink_target(&self, target: &SinkTarget) -> Result<()> {
        let json = serde_json::to_string(target).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO sink_targets (id, json) VALUES (?, ?)")
            .bind(&target.id)
            .bind(json)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_sink_targets(&self) -> Result<Vec<SinkTarget>> {
        let rows = sqlx::query("SELECT json FROM sink_targets")
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn delete_sink_target(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM sink_targets WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_test_case(&self, case: &TestCase) -> Result<()> {
        let json = serde_json::to_string(case).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO test_cases (id, json) VALUES (?, ?)")
            .bind(&case.id)
            .bind(json)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_test_cases(&self) -> Result<Vec<TestCase>> {
        let rows = sqlx::query("SELECT json FROM test_cases")
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn delete_test_case(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM test_cases WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_dataset(&self, dataset: &Dataset) -> Result<()> {
        let json = serde_json::to_string(dataset).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO datasets (id, json) VALUES (?, ?)")
            .bind(&dataset.id)
            .bind(json)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_datasets(&self) -> Result<Vec<Dataset>> {
        let rows = sqlx::query("SELECT json FROM datasets")
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn delete_dataset(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM datasets WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_audit(&self, entry: &AuditEntry) -> Result<()> {
        let json = serde_json::to_string(entry).map_err(storage_err)?;
        sqlx::query("INSERT OR REPLACE INTO audit_log (id, json, at) VALUES (?, ?, ?)")
            .bind(&entry.id)
            .bind(json)
            .bind(entry.at.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>> {
        let rows = sqlx::query("SELECT json FROM audit_log ORDER BY at DESC LIMIT ?")
            .bind(limit as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?;
        rows.into_iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let row = sqlx::query("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(row.map(|r| r.get::<String, _>("value")))
    }

    async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
            .bind(key)
            .bind(value)
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn save_project(&self, project: &Project) -> Result<()> {
        let project_for_retry = project.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let project = project_for_retry.clone();
            Box::pin(async move {
                let store = &store;
        // Upsert by id so a root_path conflict with another project is an error
        // (OR REPLACE would silently delete the conflicting row and cascade its
        // sessions). The `root_path` UNIQUE constraint still rejects duplicates.
        sqlx::query(
            "INSERT INTO projects (id, name, root_path, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
               name = excluded.name, root_path = excluded.root_path, updated_at = excluded.updated_at",
        )
        .bind(project.id.to_string())
        .bind(&project.name)
        .bind(&project.root_path)
        .bind(project.created_at.to_rfc3339())
        .bind(project.updated_at.to_rfc3339())
        .execute(&store.pool)
        .await
        .map_err(storage_err)?;
        Ok(())
            })
        })
        .await
    }
    async fn list_projects(&self) -> Result<Vec<Project>> {
        let rows = sqlx::query(
            "SELECT id, name, root_path, created_at, updated_at FROM projects \
             ORDER BY created_at DESC, id DESC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        rows.iter().map(row_to_project).collect()
    }

    async fn get_project(&self, id: &ProjectId) -> Result<Option<Project>> {
        let row = sqlx::query(
            "SELECT id, name, root_path, created_at, updated_at FROM projects WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage_err)?;
        row.as_ref().map(row_to_project).transpose()
    }

    async fn delete_project(&self, id: &ProjectId) -> Result<()> {
        let id_for_retry = id.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let id = id_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                sqlx::query("DELETE FROM projects WHERE id = ?")
                    .bind(id.to_string())
                    .execute(&store.pool)
                    .await
                    .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn save_session(&self, session: &Session) -> Result<()> {
        let session_for_retry = session.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let session = session_for_retry.clone();
            Box::pin(async move {
                let store = &store;
        // Upsert in place: `INSERT OR REPLACE` deletes the existing row first,
        // which would fire ON DELETE CASCADE and wipe the session's messages
        // and IDE events on every update.
        sqlx::query(
            "INSERT INTO sessions \
             (id, project_id, title, model_provider, model_name, agent_id, status, context_level, created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
               project_id = excluded.project_id, \
               title = excluded.title, \
               model_provider = excluded.model_provider, \
               model_name = excluded.model_name, \
               agent_id = excluded.agent_id, \
               status = excluded.status, \
               context_level = excluded.context_level, \
               created_at = excluded.created_at, \
               updated_at = excluded.updated_at",
        )
        .bind(session.id.to_string())
        .bind(session.project_id.as_ref().map(|p| p.to_string()))
        .bind(&session.title)
        .bind(&session.model.provider)
        .bind(&session.model.model)
        .bind(&session.agent_id)
        .bind(session.status.as_str())
        .bind(session.model.context_level.as_str())
        .bind(session.created_at.to_rfc3339())
        .bind(session.updated_at.to_rfc3339())
        .execute(&store.pool)
        .await
        .map_err(storage_err)?;
        Ok(())
            })
        })
        .await
    }
    async fn list_sessions(
        &self,
        project_id: Option<&ProjectId>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Session>> {
        const COLS: &str = "id, project_id, title, model_provider, model_name, agent_id, status, context_level, created_at, updated_at";
        let rows = match project_id {
            Some(pid) => sqlx::query(&format!(
                "SELECT {COLS} FROM sessions WHERE project_id = ? \
                 ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
            ))
            .bind(pid.to_string())
            .bind(limit as i64)
            .bind(offset as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?,
            None => sqlx::query(&format!(
                "SELECT {COLS} FROM sessions ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
            ))
            .bind(limit as i64)
            .bind(offset as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?,
        };
        rows.iter().map(row_to_session).collect()
    }

    async fn get_session(&self, id: &SessionId) -> Result<Option<Session>> {
        let row = sqlx::query(
            "SELECT id, project_id, title, model_provider, model_name, agent_id, status, context_level, created_at, updated_at \
             FROM sessions WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage_err)?;
        row.as_ref().map(row_to_session).transpose()
    }

    async fn delete_session(&self, id: &SessionId) -> Result<()> {
        let id_for_retry = id.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let id = id_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                sqlx::query("DELETE FROM sessions WHERE id = ?")
                    .bind(id.to_string())
                    .execute(&store.pool)
                    .await
                    .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }
    async fn append_message(&self, message: &mut Message) -> Result<()> {
        let seed = message.clone();
        let store = self.clone();
        let appended = retry_busy(move || {
            let mut message = seed.clone();
            let store = store.clone();
            Box::pin(async move {
                let mut tx = store.pool.begin_with("BEGIN IMMEDIATE").await.map_err(storage_err)?;
                // Reading the session first also proves the parent row exists inside the
                // same transaction; `row_to_session` expects every session column.
                let session_row = sqlx::query(
                    "SELECT id, project_id, title, model_provider, model_name, agent_id, status, context_level, created_at, updated_at \
                     FROM sessions WHERE id = ?",
                )
                .bind(message.session_id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(storage_err)?;
                let Some(session_row) = session_row else {
                    return Err(UnifiedError::not_found(format!(
                        "session {}",
                        message.session_id
                    )));
                };
                let mut session = row_to_session(&session_row)?;
                let max_seq: Option<i64> =
                    sqlx::query("SELECT MAX(seq) FROM messages WHERE session_id = ?")
                        .bind(message.session_id.to_string())
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(storage_err)?
                        .get(0);
                let seq = max_seq.unwrap_or(0) + 1;
                message.seq = seq;
                if session.is_untitled() && message.role == MessageRole::User {
                    session.title = Session::title_from_message(&message.content);
                }
                session.touch();
                sqlx::query(
                    "INSERT INTO messages \
                     (id, session_id, run_id, seq, role, content, status, model, created_at, attachments_json, tool_calls_json) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(message.id.to_string())
                .bind(message.session_id.to_string())
                .bind(message.run_id.as_ref().map(|r| r.to_string()))
                .bind(message.seq)
                .bind(message.role.as_str())
                .bind(&message.content)
                .bind(message.status.as_str())
                .bind(&message.model)
                .bind(message.created_at.to_rfc3339())
                .bind(serde_json::to_string(&message.attachments).map_err(storage_err)?)
                .bind(serde_json::to_string(&message.tool_calls).map_err(storage_err)?)
                .execute(&mut *tx)
                .await
                .map_err(storage_err)?;
                sqlx::query("UPDATE sessions SET title = ?, updated_at = ? WHERE id = ?")
                    .bind(&session.title)
                    .bind(session.updated_at.to_rfc3339())
                    .bind(session.id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(storage_err)?;
                tx.commit().await.map_err(storage_err)?;
                Ok(message)
            })
        })
        .await?;
        message.seq = appended.seq;
        Ok(())
    }

    async fn save_message(&self, message: &Message) -> Result<()> {
        let message_for_retry = message.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let message = message_for_retry.clone();
            Box::pin(async move {
                let store = &store;
        // Upsert by id preserving session_id / seq / created_at (assigned by
        // `append_message`) when updating an existing message.
        sqlx::query(
            "INSERT INTO messages \
             (id, session_id, run_id, seq, role, content, status, model, created_at, attachments_json, tool_calls_json) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(id) DO UPDATE SET \
               run_id = excluded.run_id, \
               role = excluded.role, \
               content = excluded.content, \
               status = excluded.status, \
               model = excluded.model, \
               attachments_json = excluded.attachments_json, \
               tool_calls_json = excluded.tool_calls_json",
        )
        .bind(message.id.to_string())
        .bind(message.session_id.to_string())
        .bind(message.run_id.as_ref().map(|r| r.to_string()))
        .bind(message.seq)
        .bind(message.role.as_str())
        .bind(&message.content)
        .bind(message.status.as_str())
        .bind(&message.model)
        .bind(message.created_at.to_rfc3339())
        .bind(serde_json::to_string(&message.attachments).map_err(storage_err)?)
        .bind(serde_json::to_string(&message.tool_calls).map_err(storage_err)?)
        .execute(&store.pool)
        .await
        .map_err(storage_err)?;
        Ok(())
            })
        })
        .await
    }
    async fn list_messages(
        &self,
        session_id: &SessionId,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let rows = sqlx::query(
            "SELECT id, session_id, run_id, seq, role, content, status, model, created_at, \
                    attachments_json, tool_calls_json \
             FROM messages WHERE session_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?",
        )
        .bind(session_id.to_string())
        .bind(after_seq)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        rows.iter().map(row_to_message).collect()
    }

    async fn get_message(&self, id: &MessageId) -> Result<Option<Message>> {
        let row = sqlx::query(
            "SELECT id, session_id, run_id, seq, role, content, status, model, created_at, \
                    attachments_json, tool_calls_json \
             FROM messages WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage_err)?;
        row.as_ref().map(row_to_message).transpose()
    }

    async fn delete_messages(&self, session_id: &SessionId) -> Result<()> {
        sqlx::query("DELETE FROM messages WHERE session_id = ?")
            .bind(session_id.to_string())
            .execute(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(())
    }

    async fn append_ide_event(&self, event: &mut IdeEvent) -> Result<()> {
        let seed = event.clone();
        let store = self.clone();
        let appended = retry_busy(move || {
            let store = store.clone();
            let mut event = seed.clone();
            Box::pin(async move {
                append_ide_event_once(&store, &mut event).await?;
                Ok(event)
            })
        })
        .await?;
        event.seq = appended.seq;
        event.session_seq = appended.session_seq;
        Ok(())
    }

    async fn get_ide_event(&self, id: &EventId) -> Result<Option<IdeEvent>> {
        let row = sqlx::query(
            "SELECT id, session_id, run_id, seq, session_seq, type, timestamp, payload_json \
             FROM ide_events WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await
        .map_err(storage_err)?;
        row.as_ref().map(row_to_ide_event).transpose()
    }

    async fn list_ide_run_events(
        &self,
        run_id: &RunId,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<IdeEvent>> {
        let rows = sqlx::query(
            "SELECT id, session_id, run_id, seq, session_seq, type, timestamp, payload_json \
             FROM ide_events WHERE run_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?",
        )
        .bind(run_id.to_string())
        .bind(after_seq)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        rows.iter().map(row_to_ide_event).collect()
    }

    async fn list_ide_session_events(
        &self,
        session_id: &SessionId,
        after_session_seq: i64,
        limit: usize,
    ) -> Result<Vec<IdeEvent>> {
        let rows = sqlx::query(
            "SELECT id, session_id, run_id, seq, session_seq, type, timestamp, payload_json \
             FROM ide_events WHERE session_id = ? AND session_seq IS NOT NULL AND session_seq > ? \
             ORDER BY session_seq ASC LIMIT ?",
        )
        .bind(session_id.to_string())
        .bind(after_session_seq)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        rows.iter().map(row_to_ide_event).collect()
    }

    async fn prune_ide_events(
        &self,
        older_than: DateTime<Utc>,
        ephemeral_older_than: DateTime<Utc>,
    ) -> Result<u64> {
        let older_than_for_retry = older_than;
        let ephemeral_older_than_for_retry = ephemeral_older_than;
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let older_than = older_than_for_retry;
            let ephemeral_older_than = ephemeral_older_than_for_retry;
            Box::pin(async move {
                let store = &store;
                let older = older_than.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let ephemeral =
                    ephemeral_older_than.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                // The `IN (SELECT …)` form lets SQLite use the automatic index on
                // `ide_events(run_id)` without the correlated `EXISTS` subquery; on a
                // large `ide_events` table the correlated form scans instead.
                let result = sqlx::query(
                    "DELETE FROM ide_events \
             WHERE timestamp < ? \
                OR (timestamp < ? \
                    AND type IN ('message.delta', 'tool_call.updated', 'plan.updated') \
                    AND run_id IN ( \
                        SELECT id FROM runs \
                        WHERE json_extract(json, '$.status') IN \
                              ('completed', 'failed', 'cancelled', 'timed_out') \
                    ))",
                )
                .bind(&older)
                .bind(&ephemeral)
                .execute(&store.pool)
                .await
                .map_err(storage_err)?;
                Ok(result.rows_affected())
            })
        })
        .await
    }
    async fn list_active_runs(&self, _limit: usize) -> Result<Vec<AgentRun>> {
        // SQLite `json_extract` filters in the database so recovery sees every
        // interrupted run, not only the newest page.
        let rows = sqlx::query(
            "SELECT json FROM runs \
             WHERE json_extract(json, '$.status') IN ('pending', 'running', 'waiting_for_permission') \
             ORDER BY started_at ASC",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let run: AgentRun = decode_json(&row.get::<String, _>("json"))?;
            if matches!(
                run.status,
                RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
            ) {
                out.push(run);
            }
        }
        Ok(out)
    }

    async fn list_active_runs_for_session(&self, session_id: &SessionId) -> Result<Vec<AgentRun>> {
        // Uses `idx_runs_session_id` (expression index on the session id) and
        // filters non-terminal status in the database.
        let rows = sqlx::query(
            "SELECT json FROM runs \
             WHERE json_extract(json, '$.input.session_id') = ? \
               AND json_extract(json, '$.status') IN ('pending', 'running', 'waiting_for_permission') \
             ORDER BY started_at ASC",
        )
        .bind(session_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let run: AgentRun = decode_json(&row.get::<String, _>("json"))?;
            if matches!(
                run.status,
                RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
            ) && run.input.get("session_id").and_then(|v| v.as_str())
                == Some(session_id.as_str())
            {
                out.push(run);
            }
        }
        Ok(out)
    }

    async fn list_runs_for_session(&self, session_id: &SessionId) -> Result<Vec<AgentRun>> {
        // Uses `idx_runs_session_id` (expression index on the session id).
        let rows = sqlx::query(
            "SELECT json FROM runs \
             WHERE json_extract(json, '$.input.session_id') = ? \
             ORDER BY started_at ASC",
        )
        .bind(session_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        rows.into_iter()
            .map(|row| decode_json(&row.get::<String, _>("json")))
            .collect()
    }

    async fn save_permission_request(
        &self,
        request: &routerai_security::PermissionRequest,
    ) -> Result<()> {
        let request_for_retry = request.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let request = request_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let json = serde_json::to_string(&request).map_err(storage_err)?;
                sqlx::query(
                    "INSERT OR REPLACE INTO permission_requests \
             (id, session_id, run_id, json, status, created_at, expires_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&request.id)
                .bind(&request.session_id)
                .bind(&request.run_id)
                .bind(json)
                .bind(request.status.as_str())
                .bind(request.created_at.to_rfc3339())
                .bind(request.expires_at.to_rfc3339())
                .execute(&store.pool)
                .await
                .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }
    async fn get_permission_request(
        &self,
        id: &str,
    ) -> Result<Option<routerai_security::PermissionRequest>> {
        let row = sqlx::query("SELECT json FROM permission_requests WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(match row {
            Some(r) => Some(decode_json(&r.get::<String, _>("json"))?),
            None => None,
        })
    }

    async fn list_permission_requests(
        &self,
        status: Option<routerai_security::PermissionRequestStatus>,
        session_id: Option<&SessionId>,
        limit: usize,
    ) -> Result<Vec<routerai_security::PermissionRequest>> {
        let rows = sqlx::query(
            "SELECT json FROM permission_requests \
             WHERE (? IS NULL OR status = ?) AND (? IS NULL OR session_id = ?) \
             ORDER BY created_at DESC, id DESC LIMIT ?",
        )
        .bind(status.map(|s| s.as_str()))
        .bind(status.map(|s| s.as_str()))
        .bind(session_id.map(ToString::to_string))
        .bind(session_id.map(ToString::to_string))
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(storage_err)?;
        rows.iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn save_permission_grant(
        &self,
        grant: &routerai_security::PermissionGrant,
    ) -> Result<()> {
        let grant_for_retry = grant.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let grant = grant_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let json = serde_json::to_string(&grant).map_err(storage_err)?;
                sqlx::query(
                    "INSERT OR REPLACE INTO permission_grants \
             (id, json, permission, session_id, project_id, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(&grant.id)
                .bind(json)
                .bind(
                    serde_json::to_value(grant.permission)
                        .map_err(storage_err)?
                        .as_str()
                        .map(str::to_string),
                )
                .bind(&grant.session_id)
                .bind(&grant.project_id)
                .bind(grant.created_at.to_rfc3339())
                .execute(&store.pool)
                .await
                .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }
    async fn get_permission_grant(
        &self,
        id: &str,
    ) -> Result<Option<routerai_security::PermissionGrant>> {
        let row = sqlx::query("SELECT json FROM permission_grants WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_err)?;
        Ok(match row {
            Some(r) => Some(decode_json(&r.get::<String, _>("json"))?),
            None => None,
        })
    }

    async fn list_permission_grants(&self) -> Result<Vec<routerai_security::PermissionGrant>> {
        let rows =
            sqlx::query("SELECT json FROM permission_grants ORDER BY created_at DESC, id DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(storage_err)?;
        rows.iter()
            .map(|r| decode_json(&r.get::<String, _>("json")))
            .collect()
    }

    async fn delete_permission_grant(&self, id: &str) -> Result<bool> {
        let id_for_retry = id.to_string();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let id = id_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let result = sqlx::query("DELETE FROM permission_grants WHERE id = ?")
                    .bind(id)
                    .execute(&store.pool)
                    .await
                    .map_err(storage_err)?;
                Ok(result.rows_affected() > 0)
            })
        })
        .await
    }

    async fn save_agent_state(&self, state: &crate::state::AgentState) -> Result<()> {
        let state_for_retry = state.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let state = state_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let json = serde_json::to_string(&state).map_err(storage_err)?;
                sqlx::query(
                    "INSERT OR REPLACE INTO agent_states \
             (agent_id, subject_id, json, updated_at) VALUES (?, ?, ?, ?)",
                )
                .bind(state.agent_id.as_str())
                .bind(&state.subject_id)
                .bind(json)
                .bind(state.updated_at.to_rfc3339())
                .execute(&store.pool)
                .await
                .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn get_agent_state(
        &self,
        agent_id: &AgentId,
        subject_id: &str,
    ) -> Result<Option<crate::state::AgentState>> {
        let row =
            sqlx::query("SELECT json FROM agent_states WHERE agent_id = ? AND subject_id = ?")
                .bind(agent_id.as_str())
                .bind(subject_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(storage_err)?;
        match row {
            Some(row) => Ok(Some(decode_json(&row.get::<String, _>("json"))?)),
            None => Ok(None),
        }
    }

    async fn list_agent_states(&self, agent_id: &AgentId) -> Result<Vec<crate::state::AgentState>> {
        let rows =
            sqlx::query("SELECT json FROM agent_states WHERE agent_id = ? ORDER BY subject_id ASC")
                .bind(agent_id.as_str())
                .fetch_all(&self.pool)
                .await
                .map_err(storage_err)?;
        rows.iter()
            .map(|row| decode_json(&row.get::<String, _>("json")))
            .collect()
    }

    async fn delete_agent_state(&self, agent_id: &AgentId, subject_id: &str) -> Result<()> {
        let agent_for_retry = agent_id.clone();
        let subject_for_retry = subject_id.to_string();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let agent_id = agent_for_retry.clone();
            let subject_id = subject_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                sqlx::query("DELETE FROM agent_states WHERE agent_id = ? AND subject_id = ?")
                    .bind(agent_id.as_str())
                    .bind(subject_id)
                    .execute(&store.pool)
                    .await
                    .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn save_memory_item(&self, item: &crate::memory::MemoryItem) -> Result<()> {
        let item_for_retry = item.clone();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let item = item_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let json = serde_json::to_string(&item).map_err(storage_err)?;
                sqlx::query(
                    "INSERT OR REPLACE INTO agent_memory \
             (id, agent_id, subject_id, json, created_at) VALUES (?, ?, ?, ?, ?)",
                )
                .bind(&item.id)
                .bind(item.agent_id.as_str())
                .bind(&item.subject_id)
                .bind(json)
                .bind(item.created_at.to_rfc3339())
                .execute(&store.pool)
                .await
                .map_err(storage_err)?;
                Ok(())
            })
        })
        .await
    }

    async fn list_memory_items(
        &self,
        agent_id: &AgentId,
        subject_id: Option<&str>,
    ) -> Result<Vec<crate::memory::MemoryItem>> {
        let rows = match subject_id {
            Some(subject) => sqlx::query(
                "SELECT json FROM agent_memory \
                     WHERE agent_id = ? AND subject_id = ? \
                     ORDER BY created_at ASC, id ASC",
            )
            .bind(agent_id.as_str())
            .bind(subject)
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?,
            None => sqlx::query(
                "SELECT json FROM agent_memory \
                     WHERE agent_id = ? ORDER BY created_at ASC, id ASC",
            )
            .bind(agent_id.as_str())
            .fetch_all(&self.pool)
            .await
            .map_err(storage_err)?,
        };
        rows.iter()
            .map(|row| decode_json(&row.get::<String, _>("json")))
            .collect()
    }

    async fn delete_memory_item(&self, id: &str) -> Result<bool> {
        let id_for_retry = id.to_string();
        let store = self.clone();
        retry_busy(move || {
            let store = store.clone();
            let id = id_for_retry.clone();
            Box::pin(async move {
                let store = &store;
                let result = sqlx::query("DELETE FROM agent_memory WHERE id = ?")
                    .bind(id)
                    .execute(&store.pool)
                    .await
                    .map_err(storage_err)?;
                Ok(result.rows_affected() > 0)
            })
        })
        .await
    }
}

/// Insert one IDE event row, assigning `seq` / `session_seq`, without retry.
async fn append_ide_event_once(store: &SqliteStore, event: &mut IdeEvent) -> Result<()> {
    if event.session_id.is_none() && event.run_id.is_none() {
        return Err(UnifiedError::invalid(
            "IDE event requires a session_id or run_id",
        ));
    }
    let timestamp = event
        .timestamp
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let payload_json = serde_json::to_string(&event.payload).map_err(storage_err)?;
    let session_id = event.session_id.as_ref().map(ToString::to_string);
    let run_id = event.run_id.as_ref().map(ToString::to_string);
    // One INSERT statement reads the current maxima and writes the row under
    // SQLite's single writer, so concurrent appends cannot race for a seq.
    let row = sqlx::query(
        "INSERT INTO ide_events \
            (id, session_id, run_id, seq, session_seq, type, timestamp, payload_json) \
         VALUES (?, ?, ?, \
            CASE WHEN ? IS NOT NULL \
                THEN COALESCE((SELECT MAX(seq) FROM ide_events WHERE run_id = ?), 0) + 1 \
                ELSE COALESCE((SELECT MAX(seq) FROM ide_events \
                               WHERE session_id = ? AND run_id IS NULL), 0) + 1 \
            END, \
            CASE WHEN ? IS NULL THEN NULL \
                ELSE COALESCE((SELECT MAX(session_seq) FROM ide_events \
                               WHERE session_id = ?), 0) + 1 \
            END, \
            ?, ?, ?) \
         RETURNING seq, session_seq",
    )
    .bind(event.id.to_string())
    .bind(session_id.as_deref())
    .bind(run_id.as_deref())
    .bind(run_id.as_deref())
    .bind(run_id.as_deref())
    .bind(session_id.as_deref())
    .bind(session_id.as_deref())
    .bind(session_id.as_deref())
    .bind(&event.event_type)
    .bind(&timestamp)
    .bind(&payload_json)
    .fetch_one(&store.pool)
    .await
    .map_err(storage_err)?;
    event.seq = row.get::<i64, _>("seq");
    event.session_seq = row.get::<Option<i64>, _>("session_seq").unwrap_or(0);
    Ok(())
}

fn parse_ts(raw: &str, column: &str) -> Result<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .map_err(|e| storage_err(format!("invalid {column} timestamp {raw:?}: {e}")))
}

fn row_to_project(row: &sqlx::sqlite::SqliteRow) -> Result<Project> {
    Ok(Project {
        id: ProjectId::from_string(row.get::<String, _>("id")),
        name: row.get::<String, _>("name"),
        root_path: row.get::<String, _>("root_path"),
        created_at: parse_ts(&row.get::<String, _>("created_at"), "projects.created_at")?,
        updated_at: parse_ts(&row.get::<String, _>("updated_at"), "projects.updated_at")?,
    })
}

fn row_to_session(row: &sqlx::sqlite::SqliteRow) -> Result<Session> {
    let status_raw: String = row.get("status");
    let status = SessionStatus::parse(&status_raw)
        .ok_or_else(|| storage_err(format!("invalid session status {status_raw:?}")))?;
    let level_raw: String = row.get("context_level");
    let context_level = crate::ide::ContextLevel::parse(&level_raw).ok_or_else(|| {
        storage_err(format!("invalid session context_level {level_raw:?}"))
    })?;
    Ok(Session {
        id: SessionId::from_string(row.get::<String, _>("id")),
        project_id: row
            .get::<Option<String>, _>("project_id")
            .map(ProjectId::from_string),
        title: row.get::<String, _>("title"),
        model: crate::ide::ModelRef::with_level(
            row.get::<String, _>("model_provider"),
            row.get::<String, _>("model_name"),
            context_level,
        ),
        agent_id: row.get::<Option<String>, _>("agent_id"),
        status,
        created_at: parse_ts(&row.get::<String, _>("created_at"), "sessions.created_at")?,
        updated_at: parse_ts(&row.get::<String, _>("updated_at"), "sessions.updated_at")?,
    })
}

fn row_to_ide_event(row: &sqlx::sqlite::SqliteRow) -> Result<IdeEvent> {
    let payload_json: String = row.get("payload_json");
    Ok(IdeEvent {
        id: EventId::from_string(row.get::<String, _>("id")),
        seq: row.get::<i64, _>("seq"),
        session_id: row
            .get::<Option<String>, _>("session_id")
            .map(SessionId::from_string),
        run_id: row
            .get::<Option<String>, _>("run_id")
            .map(RunId::from_string),
        timestamp: parse_ts(&row.get::<String, _>("timestamp"), "ide_events.timestamp")?,
        event_type: row.get::<String, _>("type"),
        payload: decode_json(&payload_json)?,
        session_seq: row.get::<Option<i64>, _>("session_seq").unwrap_or(0),
    })
}

fn row_to_message(row: &sqlx::sqlite::SqliteRow) -> Result<Message> {
    let role_raw: String = row.get("role");
    let role = crate::ide::MessageRole::parse(&role_raw)
        .ok_or_else(|| storage_err(format!("invalid message role {role_raw:?}")))?;
    let status_raw: String = row.get("status");
    let status = crate::ide::MessageStatus::parse(&status_raw)
        .ok_or_else(|| storage_err(format!("invalid message status {status_raw:?}")))?;
    let attachments_json: String = row.get("attachments_json");
    let tool_calls_json: String = row.get("tool_calls_json");
    Ok(Message {
        id: MessageId::from_string(row.get::<String, _>("id")),
        session_id: SessionId::from_string(row.get::<String, _>("session_id")),
        run_id: row
            .get::<Option<String>, _>("run_id")
            .map(RunId::from_string),
        seq: row.get::<i64, _>("seq"),
        role,
        content: row.get::<String, _>("content"),
        status,
        model: row.get::<Option<String>, _>("model"),
        created_at: parse_ts(&row.get::<String, _>("created_at"), "messages.created_at")?,
        attachments: decode_json(&attachments_json)?,
        tool_calls: decode_json(&tool_calls_json)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    fn temp_db() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("routerai-sqlite-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("routerai.db")
    }

    fn db_url(path: &std::path::Path) -> String {
        format!("sqlite://{}?mode=rwc", path.display())
    }

    #[test]
    fn transient_sqlite_lock_codes_are_classified() {
        use crate::store::{is_transient_sqlite_lock, transient_sqlite_lock_code};
        for code in ["5", "517", "6"] {
            let err = UnifiedError::storage(format!(
                "error returned from database: (code: {code}) database is locked"
            ));
            assert_eq!(transient_sqlite_lock_code(&err).as_deref(), Some(code));
            assert!(is_transient_sqlite_lock(&err));
        }
        let constraint = UnifiedError::storage(
            "error returned from database: (code: 2067) UNIQUE constraint failed",
        );
        assert_eq!(transient_sqlite_lock_code(&constraint), None);
        assert!(!is_transient_sqlite_lock(&constraint));
        assert!(!is_transient_sqlite_lock(&UnifiedError::storage(
            "plain error"
        )));
    }

    #[tokio::test]
    async fn fresh_database_migrates_to_v5_with_pragmas_and_tables() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(SCHEMA_VERSION, 5);
        assert_eq!(store.schema_version().await.unwrap(), 5);
        let mode: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        let fk: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(fk, 1);
        for table in [
            "projects",
            "sessions",
            "messages",
            "ide_events",
            "permission_requests",
            "permission_grants",
            "runs",
            "agents",
            "events",
            "agent_states",
            "agent_memory",
        ] {
            let exists: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(store.pool())
            .await
            .unwrap();
            assert_eq!(exists, 1, "table {table} exists");
        }
        // Reconnecting is a no-op and keeps the version.
        drop(store);
        let again = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(again.schema_version().await.unwrap(), 5);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn v4_database_is_upgraded_to_v5_with_default_context_level() {
        let path = temp_db();
        {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true);
            let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
            for statement in V1_STATEMENTS
                .iter()
                .chain(V2_STATEMENTS.iter())
                .chain(V3_STATEMENTS.iter())
                .chain(V4_STATEMENTS.iter())
            {
                sqlx::query(statement).execute(&pool).await.unwrap();
            }
            sqlx::query("PRAGMA user_version = 4")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO sessions (id, project_id, title, model_provider, model_name, agent_id, status, created_at, updated_at) \
                 VALUES ('ses_v4', NULL, 'v4 chat', 'deepseek', 'deepseek-chat', NULL, 'idle', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            )
            .execute(&pool)
            .await
            .unwrap();
            pool.close().await;
        }
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(store.schema_version().await.unwrap(), 5);
        let session_id = SessionId::from_string("ses_v4");
        let session = store.get_session(&session_id).await.unwrap().unwrap();
        assert_eq!(session.title, "v4 chat");
        assert_eq!(session.model.context_level, crate::ide::ContextLevel::Default);
        // The new column is writable after the migration.
        let mut session = session;
        session.model.context_level = crate::ide::ContextLevel::Medium;
        store.save_session(&session).await.unwrap();
        let reloaded = store.get_session(&session_id).await.unwrap().unwrap();
        assert_eq!(reloaded.model.context_level, crate::ide::ContextLevel::Medium);
        // A partially migrated file (column already present) still opens.
        sqlx::query("PRAGMA user_version = 4")
            .execute(store.pool())
            .await
            .unwrap();
        drop(store);
        let again = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(again.schema_version().await.unwrap(), 5);
        let reloaded = again.get_session(&session_id).await.unwrap().unwrap();
        assert_eq!(reloaded.model.context_level, crate::ide::ContextLevel::Medium);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn legacy_v0_database_is_upgraded_additively() {
        let path = temp_db();
        // Create a v0 database with only the original tables and one settings row.
        {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true);
            let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
            for statement in &V1_STATEMENTS[..10] {
                // Original v0 tables only (before the IDE domain section).
                sqlx::query(statement).execute(&pool).await.unwrap();
            }
            assert!(V1_STATEMENTS[9].contains("settings"));
            assert!(V1_STATEMENTS[10].contains("projects"));
            sqlx::query("INSERT INTO settings (key, value) VALUES ('legacy', 'kept')")
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(store.schema_version().await.unwrap(), 5);
        assert_eq!(
            store.get_setting("legacy").await.unwrap().as_deref(),
            Some("kept")
        );
        for table in [
            "projects",
            "sessions",
            "messages",
            "ide_events",
            "permission_requests",
            "permission_grants",
            "agent_states",
            "agent_memory",
        ] {
            let exists: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(store.pool())
            .await
            .unwrap();
            assert_eq!(exists, 1, "table {table} exists");
        }
        let projects: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM projects")
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(projects, 0);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn legacy_v1_database_is_upgraded_without_losing_rows() {
        let path = temp_db();
        let session_id;
        // Build a genuine v1 database (v0 tables + IDE domain tables).
        {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true);
            let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
            for statement in V1_STATEMENTS {
                sqlx::query(statement).execute(&pool).await.unwrap();
            }
            sqlx::query("PRAGMA user_version = 1")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO projects (id, name, root_path, created_at, updated_at) \
                 VALUES ('prj_1', 'legacy', '/tmp/legacy', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO sessions (id, project_id, title, model_provider, model_name, agent_id, status, created_at, updated_at) \
                 VALUES ('ses_legacy', 'prj_1', 'Legacy chat', 'deepseek', 'deepseek-chat', NULL, 'idle', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            )
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO messages (id, session_id, run_id, seq, role, content, status, model, created_at) \
                 VALUES ('msg_legacy', 'ses_legacy', NULL, 1, 'user', 'hello from v1', 'done', NULL, '2026-01-01T00:00:00.000Z')",
            )
            .execute(&pool)
            .await
            .unwrap();
            session_id = SessionId::from_string("ses_legacy");
            pool.close().await;
        }
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(store.schema_version().await.unwrap(), SCHEMA_VERSION);
        assert_eq!(
            store
                .get_project(&ProjectId::from_string("prj_1"))
                .await
                .unwrap()
                .unwrap()
                .name,
            "legacy"
        );
        let session = store.get_session(&session_id).await.unwrap().unwrap();
        assert_eq!(session.title, "Legacy chat");
        let messages = store.list_messages(&session_id, 0, 10).await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "hello from v1");
        // The new table is usable after migration.
        let mut event = IdeEvent::new(
            "session.updated",
            Some(session_id.clone()),
            None,
            serde_json::json!({"title": "Legacy chat"}),
        )
        .unwrap();
        store.append_ide_event(&mut event).await.unwrap();
        assert_eq!(event.seq, 1);
        assert_eq!(event.session_seq, 1);
        // Reconnecting at the latest schema is a no-op.
        drop(store);
        let again = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(again.schema_version().await.unwrap(), 5);
        assert_eq!(
            again
                .list_ide_session_events(&session_id, 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn newer_schema_version_is_refused() {
        let path = temp_db();
        {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true);
            let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
            sqlx::query("PRAGMA user_version = 99")
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }
        let err = match SqliteStore::connect(&db_url(&path)).await {
            Ok(_) => panic!("a newer schema version must be refused"),
            Err(err) => err,
        };
        assert_eq!(err.code, ErrorCode::StorageCorrupted);
        assert!(err.message.contains("newer than supported"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn sample_session(project_id: Option<ProjectId>) -> Session {
        let session = Session::new(
            project_id,
            crate::ide::session::DEFAULT_SESSION_TITLE,
            crate::ide::ModelRef::new("deepseek", "deepseek-chat"),
            None,
        );
        let mut session = session;
        session.touch();
        session
    }

    #[tokio::test]
    async fn project_session_message_roundtrip_and_cascade() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let store: Arc<dyn Store> = Arc::new(store);

        let project = Project::new("demo", "/tmp/demo");
        store.save_project(&project).await.unwrap();
        assert_eq!(store.list_projects().await.unwrap().len(), 1);
        assert_eq!(
            store.get_project(&project.id).await.unwrap().unwrap().name,
            "demo"
        );
        // Duplicate canonical root is rejected by the UNIQUE constraint.
        let dup = Project::new("demo2", "/tmp/demo");
        assert!(store.save_project(&dup).await.is_err());

        let session = sample_session(Some(project.id.clone()));
        store.save_session(&session).await.unwrap();

        // First user message assigns seq 1 and derives the title.
        let mut first = Message::new(
            session.id.clone(),
            MessageRole::User,
            "  Привет   мир  ",
            crate::ide::MessageStatus::Done,
        );
        store.append_message(&mut first).await.unwrap();
        assert_eq!(first.seq, 1);
        // Second message gets seq 2 and keeps the derived title.
        let mut second = Message::new(
            session.id.clone(),
            MessageRole::Assistant,
            "Здравствуйте",
            crate::ide::MessageStatus::Done,
        );
        store.append_message(&mut second).await.unwrap();
        assert_eq!(second.seq, 2);

        let reloaded = store.get_session(&session.id).await.unwrap().unwrap();
        assert_eq!(reloaded.title, "Привет мир");
        assert!(reloaded.updated_at >= session.updated_at);

        let msgs = store.list_messages(&session.id, 0, 10).await.unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].content, "  Привет   мир  ");
        assert_eq!(msgs[1].seq, 2);
        assert_eq!(
            store.list_messages(&session.id, 1, 10).await.unwrap().len(),
            1
        );
        assert_eq!(
            store.list_messages(&session.id, 0, 1).await.unwrap().len(),
            1
        );

        // Deleting the session cascades to messages.
        store.delete_session(&session.id).await.unwrap();
        assert!(store.get_session(&session.id).await.unwrap().is_none());
        assert!(store
            .list_messages(&session.id, 0, 10)
            .await
            .unwrap()
            .is_empty());

        // Deleting the project cascades to its sessions.
        let mut child = sample_session(Some(project.id.clone()));
        store.save_session(&child).await.unwrap();
        let mut m = Message::new(
            child.id.clone(),
            MessageRole::User,
            "hi",
            crate::ide::MessageStatus::Done,
        );
        store.append_message(&mut m).await.unwrap();
        store.delete_project(&project.id).await.unwrap();
        assert!(store.get_session(&child.id).await.unwrap().is_none());
        assert!(store
            .list_messages(&child.id, 0, 10)
            .await
            .unwrap()
            .is_empty());
        child.title = "changed".into();
        let _ = child;
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn list_active_runs_returns_all_non_terminal_runs() {
        use crate::ids::AgentId;
        use crate::run::AgentRun;
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let agent_id = AgentId::new();
        let mut pending = AgentRun::new(agent_id.clone(), serde_json::json!({"a": 1}), None);
        pending.status = RunStatus::Pending;
        let mut running = AgentRun::new(agent_id.clone(), serde_json::json!({"b": 2}), None);
        running.status = RunStatus::Running;
        let mut waiting = AgentRun::new(agent_id.clone(), serde_json::json!({"d": 4}), None);
        waiting.status = RunStatus::WaitingForPermission;
        let mut done = AgentRun::new(agent_id, serde_json::json!({"c": 3}), None);
        done.status = RunStatus::Completed;
        for run in [&pending, &running, &waiting, &done] {
            store.save_run(run).await.unwrap();
        }
        let active = store.list_active_runs(1).await.unwrap();
        assert_eq!(
            active.len(),
            3,
            "limit is ignored: all active runs are returned"
        );
        let ids: Vec<_> = active.iter().map(|r| r.id.clone()).collect();
        assert!(ids.contains(&pending.id));
        assert!(ids.contains(&running.id));
        assert!(ids.contains(&waiting.id));
        assert!(!ids.contains(&done.id));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn sample_ide_event(
        event_type: &str,
        session: Option<&SessionId>,
        run: Option<&RunId>,
        payload: serde_json::Value,
    ) -> IdeEvent {
        IdeEvent::new(event_type, session.cloned(), run.cloned(), payload).unwrap()
    }

    #[tokio::test]
    async fn ide_events_assign_run_and_session_sequences_and_query_by_cursor() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let session = sample_session(None);
        let other_session = sample_session(None);
        store.save_session(&session).await.unwrap();
        store.save_session(&other_session).await.unwrap();
        let run_a = RunId::new();
        let run_b = RunId::new();

        // run A in a session: run seq 1..3, session_seq 1..3. A caller-supplied
        // seq is overwritten by the store.
        for (i, kind) in ["run.started", "message.delta", "run.completed"]
            .iter()
            .enumerate()
        {
            let mut event =
                sample_ide_event(kind, Some(&session.id), Some(&run_a), json!({ "i": i }));
            event.seq = 999;
            store.append_ide_event(&mut event).await.unwrap();
            assert_eq!(event.seq, i as i64 + 1);
            assert_eq!(event.session_seq(), i as i64 + 1);
        }
        // run B in the same session restarts its own run seq at 1 while
        // session_seq keeps increasing.
        let mut b1 = sample_ide_event(
            "run.started",
            Some(&session.id),
            Some(&run_b),
            json!({ "run": "b" }),
        );
        store.append_ide_event(&mut b1).await.unwrap();
        assert_eq!(b1.seq, 1);
        assert_eq!(b1.session_seq(), 4);

        // Session-only events have their own per-session seq and a session_seq.
        let mut s1 = sample_ide_event(
            "session.updated",
            Some(&session.id),
            None,
            json!({ "title": "t" }),
        );
        store.append_ide_event(&mut s1).await.unwrap();
        assert_eq!(s1.seq, 1);
        assert_eq!(s1.session_seq(), 5);
        let mut s2 = sample_ide_event(
            "session.updated",
            Some(&session.id),
            None,
            json!({ "title": "t2" }),
        );
        store.append_ide_event(&mut s2).await.unwrap();
        assert_eq!(s2.seq, 2);
        assert_eq!(s2.session_seq(), 6);

        // Another session numbers independently.
        let mut o1 = sample_ide_event("session.updated", Some(&other_session.id), None, json!({}));
        store.append_ide_event(&mut o1).await.unwrap();
        assert_eq!(o1.seq, 1);
        assert_eq!(o1.session_seq(), 1);

        // A run-only event (no session) still gets a per-run seq and no session_seq.
        let mut r_only = sample_ide_event("run.started", None, Some(&run_b), json!({}));
        store.append_ide_event(&mut r_only).await.unwrap();
        assert_eq!(r_only.seq, 2);
        assert_eq!(r_only.session_seq(), 0);
        assert!(r_only.session_id.is_none());

        // Get by id round-trips the envelope; timestamps are millisecond UTC.
        let fetched = store.get_ide_event(&b1.id).await.unwrap().unwrap();
        assert_eq!(fetched.id, b1.id);
        assert_eq!(fetched.event_type, "run.started");
        assert_eq!(fetched.seq, 1);
        assert_eq!(fetched.session_seq(), 4);
        assert_eq!(fetched.payload, json!({ "run": "b" }));
        assert_eq!(fetched.session_id.as_ref(), Some(&session.id));
        assert_eq!(fetched.run_id.as_ref(), Some(&run_b));
        assert_eq!(
            fetched
                .timestamp
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            b1.timestamp
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        );
        assert_eq!(fetched.session_seq, 4);
        assert!(store
            .get_ide_event(&EventId::from_string("evt_missing"))
            .await
            .unwrap()
            .is_none());

        // Run replay is ordered by seq with cursor + limit.
        let a_events = store.list_ide_run_events(&run_a, 0, 10).await.unwrap();
        assert_eq!(
            a_events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(a_events[1].event_type, "message.delta");
        assert_eq!(
            store
                .list_ide_run_events(&run_a, 1, 10)
                .await
                .unwrap()
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert_eq!(
            store
                .list_ide_run_events(&run_a, 0, 2)
                .await
                .unwrap()
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            store
                .list_ide_run_events(&run_b, 0, 10)
                .await
                .unwrap()
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert!(store
            .list_ide_run_events(&RunId::new(), 0, 10)
            .await
            .unwrap()
            .is_empty());

        // Session replay is ordered by session_seq across runs and session events.
        let sess_events = store
            .list_ide_session_events(&session.id, 0, 100)
            .await
            .unwrap();
        assert_eq!(
            sess_events
                .iter()
                .map(|e| e.session_seq())
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6]
        );
        assert_eq!(
            sess_events
                .iter()
                .map(|e| e.event_type.as_str())
                .collect::<Vec<_>>(),
            vec![
                "run.started",
                "message.delta",
                "run.completed",
                "run.started",
                "session.updated",
                "session.updated"
            ]
        );
        assert_eq!(
            store
                .list_ide_session_events(&session.id, 3, 100)
                .await
                .unwrap()
                .iter()
                .map(|e| e.session_seq())
                .collect::<Vec<_>>(),
            vec![4, 5, 6]
        );
        assert_eq!(
            store
                .list_ide_session_events(&session.id, 0, 2)
                .await
                .unwrap()
                .iter()
                .map(|e| e.session_seq())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        let other = store
            .list_ide_session_events(&other_session.id, 0, 10)
            .await
            .unwrap();
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].session_seq(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn ide_event_store_enforces_scope_fk_and_uniqueness() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let session = sample_session(None);
        store.save_session(&session).await.unwrap();
        let run_id = RunId::new();

        // No scope at all is rejected before touching SQLite (bypass the
        // constructor check to exercise the store-level guard).
        let mut orphan = sample_ide_event("run.started", None, Some(&run_id), json!({}));
        orphan.run_id = None;
        let err = store.append_ide_event(&mut orphan).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::ConfigurationInvalid);

        // Unknown session is rejected by the foreign key.
        let mut bad_session = sample_ide_event(
            "session.updated",
            Some(&SessionId::from_string("ses_missing")),
            None,
            json!({}),
        );
        let err = store.append_ide_event(&mut bad_session).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageOperationFailed);

        // Duplicate event id is rejected by the primary key.
        let mut first =
            sample_ide_event("run.started", Some(&session.id), Some(&run_id), json!({}));
        store.append_ide_event(&mut first).await.unwrap();
        let mut duplicate =
            sample_ide_event("run.completed", Some(&session.id), Some(&run_id), json!({}));
        duplicate.id = first.id.clone();
        let err = store.append_ide_event(&mut duplicate).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::StorageOperationFailed);

        // Failed appends did not advance the run's sequence.
        let mut second =
            sample_ide_event("run.completed", Some(&session.id), Some(&run_id), json!({}));
        store.append_ide_event(&mut second).await.unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(second.session_seq(), 2);

        // The partial unique indexes guard (run_id, seq), (session_id, session_seq)
        // and (session_id, seq) for session-only events at the SQL layer.
        let raw_dup_run = sqlx::query(
            "INSERT INTO ide_events (id, session_id, run_id, seq, session_seq, type, timestamp, payload_json) \
             VALUES ('evt_raw1', ?, ?, 1, 99, 'x.y', '2026-01-01T00:00:00.000Z', '{}')",
        )
        .bind(session.id.to_string())
        .bind(run_id.to_string())
        .execute(store.pool())
        .await;
        assert!(
            raw_dup_run.is_err(),
            "duplicate (run_id, seq) must be rejected"
        );
        let raw_dup_session = sqlx::query(
            "INSERT INTO ide_events (id, session_id, run_id, seq, session_seq, type, timestamp, payload_json) \
             VALUES ('evt_raw2', ?, NULL, 7, 1, 'x.y', '2026-01-01T00:00:00.000Z', '{}')",
        )
        .bind(session.id.to_string())
        .execute(store.pool())
        .await;
        assert!(
            raw_dup_session.is_err(),
            "duplicate (session_id, session_seq) must be rejected"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn deleting_session_or_project_cascades_ide_events() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let project = Project::new("demo", "/tmp/demo-cascade");
        store.save_project(&project).await.unwrap();
        let session = sample_session(Some(project.id.clone()));
        store.save_session(&session).await.unwrap();
        let run_id = RunId::new();
        let mut e1 = sample_ide_event("run.started", Some(&session.id), Some(&run_id), json!({}));
        store.append_ide_event(&mut e1).await.unwrap();
        let mut e2 = sample_ide_event("session.updated", Some(&session.id), None, json!({}));
        store.append_ide_event(&mut e2).await.unwrap();
        assert_eq!(
            store
                .list_ide_session_events(&session.id, 0, 10)
                .await
                .unwrap()
                .len(),
            2
        );

        // Deleting the project cascades through sessions to events.
        store.delete_project(&project.id).await.unwrap();
        assert!(store.get_ide_event(&e1.id).await.unwrap().is_none());
        assert!(store.get_ide_event(&e2.id).await.unwrap().is_none());
        assert!(store
            .list_ide_session_events(&session.id, 0, 10)
            .await
            .unwrap()
            .is_empty());

        // Direct session delete also cascades.
        let session2 = sample_session(None);
        store.save_session(&session2).await.unwrap();
        let mut e3 = sample_ide_event("session.updated", Some(&session2.id), None, json!({}));
        store.append_ide_event(&mut e3).await.unwrap();
        store.delete_session(&session2.id).await.unwrap();
        assert!(store.get_ide_event(&e3.id).await.unwrap().is_none());

        // Appending to a deleted session is rejected.
        let mut late = sample_ide_event("session.updated", Some(&session2.id), None, json!({}));
        assert!(store.append_ide_event(&mut late).await.is_err());

        // Run-only events have no FK on run_id and are not tied to a session.
        let mut run_only = sample_ide_event("run.failed", None, Some(&run_id), json!({}));
        store.append_ide_event(&mut run_only).await.unwrap();
        assert!(store.get_ide_event(&run_only.id).await.unwrap().is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn updating_session_in_place_preserves_messages_and_events() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let project = Project::new("demo", "/tmp/demo-session-upsert");
        store.save_project(&project).await.unwrap();
        let mut session = sample_session(Some(project.id.clone()));
        store.save_session(&session).await.unwrap();

        let mut user = Message::new(
            session.id.clone(),
            MessageRole::User,
            "hello",
            crate::ide::MessageStatus::Done,
        );
        store.append_message(&mut user).await.unwrap();
        let run_id = RunId::new();
        let mut first =
            sample_ide_event("run.started", Some(&session.id), Some(&run_id), json!({}));
        store.append_ide_event(&mut first).await.unwrap();
        let mut second = sample_ide_event("session.updated", Some(&session.id), None, json!({}));
        store.append_ide_event(&mut second).await.unwrap();
        let created_at = session.created_at;

        // Updating the same session id must UPDATE in place rather than delete
        // and reinsert the row (`ON DELETE CASCADE` would wipe children).
        session.title = "Renamed".into();
        session.model = crate::ide::ModelRef::with_level(
            "openai",
            "gpt-4o",
            crate::ide::ContextLevel::High,
        );
        session.agent_id = Some("agent-1".into());
        session.status = SessionStatus::Running;
        session.updated_at = Utc::now() + chrono::Duration::seconds(1);
        store.save_session(&session).await.unwrap();

        let loaded = store.get_session(&session.id).await.unwrap().unwrap();
        assert_eq!(loaded.title, "Renamed");
        assert_eq!(loaded.model.provider, "openai");
        assert_eq!(loaded.model.model, "gpt-4o");
        assert_eq!(loaded.model.context_level, crate::ide::ContextLevel::High);
        assert_eq!(loaded.agent_id.as_deref(), Some("agent-1"));
        // The list query returns the persisted context level too.
        let listed = store.list_sessions(None, 10, 0).await.unwrap();
        let listed_loaded = listed
            .iter()
            .find(|s| s.id == session.id)
            .expect("session listed");
        assert_eq!(
            listed_loaded.model.context_level,
            crate::ide::ContextLevel::High
        );
        assert_eq!(loaded.status, SessionStatus::Running);
        assert_eq!(loaded.created_at, created_at);
        assert_eq!(loaded.updated_at, session.updated_at);

        let messages = store.list_messages(&session.id, 0, 10).await.unwrap();
        assert_eq!(messages.len(), 1, "messages survive the session update");
        assert_eq!(messages[0].id, user.id);
        assert_eq!(messages[0].content, "hello");
        let events = store
            .list_ide_session_events(&session.id, 0, 10)
            .await
            .unwrap();
        assert_eq!(events.len(), 2, "events survive the session update");
        assert_eq!(events[0].id, first.id);
        assert_eq!(events[1].id, second.id);

        // Sequences continue after the update instead of restarting.
        let mut third = sample_ide_event("session.updated", Some(&session.id), None, json!({}));
        store.append_ide_event(&mut third).await.unwrap();
        assert_eq!(third.seq, 2, "session-only seq continues");
        assert_eq!(third.session_seq(), 3, "session_seq continues");

        // Updating a sibling session does not touch this session's children.
        let mut other = sample_session(Some(project.id.clone()));
        store.save_session(&other).await.unwrap();
        other.title = "Other renamed".into();
        store.save_session(&other).await.unwrap();
        assert_eq!(
            store.get_session(&other.id).await.unwrap().unwrap().title,
            "Other renamed"
        );
        assert_eq!(
            store.list_messages(&other.id, 0, 10).await.unwrap().len(),
            0
        );
        assert_eq!(
            store
                .list_ide_session_events(&session.id, 0, 10)
                .await
                .unwrap()
                .len(),
            3
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn prune_ide_events_keeps_criticals_and_active_ephemerals() {
        use crate::ids::AgentId;
        use crate::run::AgentRun;

        async fn add(
            store: &SqliteStore,
            event_type: &str,
            session: &SessionId,
            run: Option<&RunId>,
            timestamp: &str,
        ) -> EventId {
            let mut event =
                IdeEvent::new(event_type, Some(session.clone()), run.cloned(), json!({})).unwrap();
            store.append_ide_event(&mut event).await.unwrap();
            sqlx::query("UPDATE ide_events SET timestamp = ? WHERE id = ?")
                .bind(timestamp)
                .bind(event.id.to_string())
                .execute(store.pool())
                .await
                .unwrap();
            event.id
        }

        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let session = sample_session(None);
        store.save_session(&session).await.unwrap();
        let agent_id = AgentId::new();
        let mut run_ids = std::collections::HashMap::new();
        for (key, status) in [
            ("completed", RunStatus::Completed),
            ("running", RunStatus::Running),
            ("failed", RunStatus::Failed),
            ("cancelled", RunStatus::Cancelled),
            ("timed_out", RunStatus::TimedOut),
            ("pending", RunStatus::Pending),
        ] {
            let mut run = AgentRun::new(agent_id.clone(), json!({}), None);
            run.status = status;
            store.save_run(&run).await.unwrap();
            run_ids.insert(key, run.id);
        }

        let now = Utc::now();
        let old =
            (now - chrono::Duration::hours(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let recent = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let ancient =
            (now - chrono::Duration::days(40)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

        // Deleted early: ephemeral events of terminal runs past the grace window.
        let del_completed = add(
            &store,
            "message.delta",
            &session.id,
            Some(&run_ids["completed"]),
            &old,
        )
        .await;
        let del_failed = add(
            &store,
            "plan.updated",
            &session.id,
            Some(&run_ids["failed"]),
            &old,
        )
        .await;
        let del_cancelled = add(
            &store,
            "tool_call.updated",
            &session.id,
            Some(&run_ids["cancelled"]),
            &old,
        )
        .await;
        let del_timed_out = add(
            &store,
            "message.delta",
            &session.id,
            Some(&run_ids["timed_out"]),
            &old,
        )
        .await;
        // Deleted by age regardless of type/state.
        let del_ancient = add(&store, "session.updated", &session.id, None, &ancient).await;
        let del_ancient_ephemeral = add(
            &store,
            "message.delta",
            &session.id,
            Some(&run_ids["running"]),
            &ancient,
        )
        .await;

        // Kept: terminal run ephemeral still inside the grace window.
        let keep_recent = add(
            &store,
            "message.delta",
            &session.id,
            Some(&run_ids["completed"]),
            &recent,
        )
        .await;
        // Kept: active (non-terminal) runs keep ephemeral events.
        let keep_running = add(
            &store,
            "message.delta",
            &session.id,
            Some(&run_ids["running"]),
            &old,
        )
        .await;
        let keep_pending = add(
            &store,
            "plan.updated",
            &session.id,
            Some(&run_ids["pending"]),
            &old,
        )
        .await;
        // Kept: critical events inside the retention window, including unknown types.
        let keep_critical = add(
            &store,
            "run.started",
            &session.id,
            Some(&run_ids["completed"]),
            &old,
        )
        .await;
        let keep_unknown = add(
            &store,
            "future.event",
            &session.id,
            Some(&run_ids["completed"]),
            &old,
        )
        .await;
        // Kept: ephemeral session-only event or event whose run no longer exists.
        let keep_session_only = add(&store, "message.delta", &session.id, None, &old).await;
        let missing_run = RunId::new();
        let keep_missing_run = add(
            &store,
            "message.delta",
            &session.id,
            Some(&missing_run),
            &old,
        )
        .await;

        let deleted = store
            .prune_ide_events(
                now - chrono::Duration::days(30),
                now - chrono::Duration::hours(1),
            )
            .await
            .unwrap();
        assert_eq!(deleted, 6);

        for gone in [
            del_completed,
            del_failed,
            del_cancelled,
            del_timed_out,
            del_ancient,
            del_ancient_ephemeral,
        ] {
            assert!(
                store.get_ide_event(&gone).await.unwrap().is_none(),
                "event {gone} should have been pruned"
            );
        }
        for kept in [
            keep_recent,
            keep_running,
            keep_pending,
            keep_critical,
            keep_unknown,
            keep_session_only,
            keep_missing_run,
        ] {
            assert!(
                store.get_ide_event(&kept).await.unwrap().is_some(),
                "event {kept} should have been retained"
            );
        }
        // Second prune is a no-op.
        assert_eq!(
            store
                .prune_ide_events(
                    now - chrono::Duration::days(30),
                    now - chrono::Duration::hours(1),
                )
                .await
                .unwrap(),
            0
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn delete_run_removes_run_and_events_and_save_message_upserts_in_place() {
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let session = Session::new(
            None,
            "Chat",
            crate::ide::ModelRef::new("deepseek", "deepseek-chat"),
            None,
        );
        store.save_session(&session).await.unwrap();
        let agent_id = AgentId::new();
        let mut run = AgentRun::new(agent_id.clone(), json!({}), None);
        run.status = RunStatus::Completed;
        let mut other = AgentRun::new(agent_id, json!({}), None);
        other.status = RunStatus::Completed;
        store.save_run(&run).await.unwrap();
        store.save_run(&other).await.unwrap();
        for (run_id, kind) in [
            (&run.id, "run.started"),
            (&run.id, "run.completed"),
            (&other.id, "run.started"),
        ] {
            let mut event = IdeEvent::new(
                kind,
                Some(session.id.clone()),
                Some(run_id.clone()),
                json!({}),
            )
            .unwrap();
            store.append_ide_event(&mut event).await.unwrap();
        }
        store.delete_run(&run.id).await.unwrap();
        assert!(store.get_run(&run.id).await.unwrap().is_none());
        assert!(store
            .list_ide_run_events(&run.id, 0, 100)
            .await
            .unwrap()
            .is_empty());
        assert!(store.get_run(&other.id).await.unwrap().is_some());
        assert_eq!(
            store
                .list_ide_run_events(&other.id, 0, 100)
                .await
                .unwrap()
                .len(),
            1
        );

        let mut message = Message::new(
            session.id.clone(),
            MessageRole::Assistant,
            "",
            crate::ide::MessageStatus::Streaming,
        );
        store.append_message(&mut message).await.unwrap();
        let original_seq = message.seq;
        let original_created = message.created_at;
        message.content = "final".to_string();
        message.status = crate::ide::MessageStatus::Done;
        message.session_id = SessionId::new();
        message.seq = 99;
        message.created_at = chrono::Utc::now() + chrono::Duration::hours(1);
        store.save_message(&message).await.unwrap();
        let stored = store.list_messages(&session.id, 0, 10).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].content, "final");
        assert_eq!(stored[0].status, crate::ide::MessageStatus::Done);
        assert_eq!(stored[0].session_id, session.id);
        assert_eq!(stored[0].seq, original_seq);
        assert_eq!(stored[0].created_at, original_created);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn concurrent_ide_event_appends_get_contiguous_run_seq() {
        let path = temp_db();
        let store = Arc::new(SqliteStore::connect(&db_url(&path)).await.unwrap());
        let run_id = RunId::new();
        let mut handles = Vec::new();
        for task in 0..20u64 {
            let store = Arc::clone(&store);
            let run_id = run_id.clone();
            handles.push(tokio::spawn(async move {
                for i in 0..5u64 {
                    let mut event = IdeEvent::new(
                        "message.delta",
                        None,
                        Some(run_id.clone()),
                        json!({ "task": task, "i": i }),
                    )
                    .unwrap();
                    store.append_ide_event(&mut event).await.unwrap();
                    assert_eq!(event.session_seq(), 0);
                }
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        let events = store.list_ide_run_events(&run_id, 0, 1000).await.unwrap();
        assert_eq!(events.len(), 100);
        assert_eq!(
            events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            (1..=100).collect::<Vec<_>>()
        );
        let mut seen = std::collections::HashSet::new();
        for event in &events {
            let key = (
                event.payload["task"].as_u64().unwrap(),
                event.payload["i"].as_u64().unwrap(),
            );
            assert!(seen.insert(key), "duplicate payload {key:?}");
        }
        assert_eq!(seen.len(), 100);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn sample_permission_request(
        session: &Session,
        status: routerai_security::PermissionRequestStatus,
    ) -> routerai_security::PermissionRequest {
        use routerai_security::{
            Permission, PermissionRequest, PermissionResource, PermissionRisk,
        };
        let now = Utc::now();
        PermissionRequest {
            id: format!("perm_{}", uuid::Uuid::new_v4().simple()),
            session_id: session.id.to_string(),
            run_id: RunId::new().to_string(),
            project_id: session.project_id.as_ref().map(ToString::to_string),
            tool_call_id: "call_1".to_string(),
            tool_id: "fs.write".to_string(),
            permission: Permission::FsWrite,
            resource: PermissionResource::for_path("src/main.rs"),
            arguments_summary: "fs.write path=src/main.rs".to_string(),
            risk: PermissionRisk::Medium,
            status,
            created_at: now,
            expires_at: now + chrono::Duration::seconds(300),
            reason: None,
            mode: None,
            resolved_at: None,
        }
    }

    fn sample_permission_grant(
        mode: routerai_security::ApprovalMode,
        session_id: Option<&SessionId>,
        project_id: Option<&ProjectId>,
    ) -> routerai_security::PermissionGrant {
        use routerai_security::{Permission, PermissionGrant};
        PermissionGrant {
            id: format!("grant_{}", uuid::Uuid::new_v4().simple()),
            permission: Permission::FsWrite,
            tool_id: "fs.write".to_string(),
            mode,
            resource_pattern: "src/**".to_string(),
            session_id: session_id.map(ToString::to_string),
            project_id: project_id.map(ToString::to_string),
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn permission_requests_roundtrip_filter_and_cascade() {
        use routerai_security::PermissionRequestStatus;
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let project = Project::new("demo", "/tmp/demo-perm");
        store.save_project(&project).await.unwrap();
        let session = sample_session(Some(project.id.clone()));
        store.save_session(&session).await.unwrap();
        let other = sample_session(None);
        store.save_session(&other).await.unwrap();

        let pending = sample_permission_request(&session, PermissionRequestStatus::Pending);
        let approved = sample_permission_request(&session, PermissionRequestStatus::Approved);
        let other_pending = sample_permission_request(&other, PermissionRequestStatus::Pending);
        for request in [&pending, &approved, &other_pending] {
            store.save_permission_request(request).await.unwrap();
        }

        let fetched = store
            .get_permission_request(&pending.id)
            .await
            .unwrap()
            .expect("request persisted");
        assert_eq!(fetched, pending);

        let all = store
            .list_permission_requests(None, None, 50)
            .await
            .unwrap();
        assert_eq!(all.len(), 3);

        let pending_only = store
            .list_permission_requests(Some(PermissionRequestStatus::Pending), None, 50)
            .await
            .unwrap();
        assert_eq!(pending_only.len(), 2);
        assert!(pending_only.iter().all(|r| r.is_pending()));

        let session_pending = store
            .list_permission_requests(
                Some(PermissionRequestStatus::Pending),
                Some(&session.id),
                50,
            )
            .await
            .unwrap();
        assert_eq!(session_pending.len(), 1);
        assert_eq!(session_pending[0].id, pending.id);

        let limited = store.list_permission_requests(None, None, 1).await.unwrap();
        assert_eq!(limited.len(), 1);

        // Updating a request in place keeps one row.
        let mut resolved = pending.clone();
        resolved.status = PermissionRequestStatus::Denied;
        resolved.reason = Some("no".into());
        store.save_permission_request(&resolved).await.unwrap();
        let fetched = store
            .get_permission_request(&pending.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(fetched.status, PermissionRequestStatus::Denied);
        assert_eq!(fetched.reason.as_deref(), Some("no"));

        // Deleting the session cascades to its requests only.
        store.delete_session(&session.id).await.unwrap();
        assert!(store
            .get_permission_request(&pending.id)
            .await
            .unwrap()
            .is_none());
        assert!(store
            .get_permission_request(&approved.id)
            .await
            .unwrap()
            .is_none());
        assert!(store
            .get_permission_request(&other_pending.id)
            .await
            .unwrap()
            .is_some());

        // Deleting the project cascades through its sessions.
        let second = sample_session(Some(project.id.clone()));
        store.save_session(&second).await.unwrap();
        let cascaded = sample_permission_request(&second, PermissionRequestStatus::Pending);
        store.save_permission_request(&cascaded).await.unwrap();
        store.delete_project(&project.id).await.unwrap();
        assert!(store
            .get_permission_request(&cascaded.id)
            .await
            .unwrap()
            .is_none());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn permission_grants_roundtrip_list_and_delete() {
        use routerai_security::ApprovalMode;
        let path = temp_db();
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        let project = Project::new("demo", "/tmp/demo-grant");
        store.save_project(&project).await.unwrap();
        let session = sample_session(Some(project.id.clone()));
        store.save_session(&session).await.unwrap();

        let session_grant =
            sample_permission_grant(ApprovalMode::AllowSession, Some(&session.id), None);
        let project_grant =
            sample_permission_grant(ApprovalMode::AllowProject, None, Some(&project.id));
        let always_grant = sample_permission_grant(ApprovalMode::Always, None, None);
        for grant in [&session_grant, &project_grant, &always_grant] {
            store.save_permission_grant(grant).await.unwrap();
        }

        let fetched = store
            .get_permission_grant(&session_grant.id)
            .await
            .unwrap()
            .expect("grant persisted");
        assert_eq!(fetched, session_grant);
        assert_eq!(store.list_permission_grants().await.unwrap().len(), 3);

        assert!(store
            .delete_permission_grant(&session_grant.id)
            .await
            .unwrap());
        assert!(!store
            .delete_permission_grant(&session_grant.id)
            .await
            .unwrap());
        assert!(store
            .get_permission_grant(&session_grant.id)
            .await
            .unwrap()
            .is_none());
        assert_eq!(store.list_permission_grants().await.unwrap().len(), 2);

        // Session deletion leaves project/always grants intact.
        store.delete_session(&session.id).await.unwrap();
        assert_eq!(store.list_permission_grants().await.unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn v2_database_is_upgraded_to_v4_additively() {
        let path = temp_db();
        {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true);
            let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
            for statement in V1_STATEMENTS.iter().chain(V2_STATEMENTS.iter()) {
                sqlx::query(statement).execute(&pool).await.unwrap();
            }
            sqlx::query("PRAGMA user_version = 2")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO sessions (id, project_id, title, model_provider, model_name, agent_id, status, created_at, updated_at) \
                 VALUES ('ses_v2', NULL, 'v2 chat', 'deepseek', 'deepseek-chat', NULL, 'idle', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            )
            .execute(&pool)
            .await
            .unwrap();
            pool.close().await;
        }
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(store.schema_version().await.unwrap(), 5);
        let session_id = SessionId::from_string("ses_v2");
        let session = store.get_session(&session_id).await.unwrap().unwrap();
        assert_eq!(session.title, "v2 chat");

        // v3 tables are usable after the migration.
        let request = sample_permission_request(
            &session,
            routerai_security::PermissionRequestStatus::Pending,
        );
        store.save_permission_request(&request).await.unwrap();
        assert_eq!(
            store
                .get_permission_request(&request.id)
                .await
                .unwrap()
                .unwrap(),
            request
        );
        let grant = sample_permission_grant(routerai_security::ApprovalMode::Always, None, None);
        store.save_permission_grant(&grant).await.unwrap();
        assert_eq!(store.list_permission_grants().await.unwrap().len(), 1);

        // v4 tables are usable after the migration too.
        let agent_id = AgentId::new();
        let mut state = crate::state::AgentState::new(agent_id.clone(), "subject-a");
        state.data = json!({"step": 2});
        store.save_agent_state(&state).await.unwrap();
        assert_eq!(
            store
                .get_agent_state(&agent_id, "subject-a")
                .await
                .unwrap()
                .unwrap()
                .data,
            json!({"step": 2})
        );
        let item = crate::memory::MemoryItem {
            id: "mem_v2".to_string(),
            agent_id: agent_id.clone(),
            subject_id: Some("subject-a".to_string()),
            content: "remember me".to_string(),
            tags: vec!["t".to_string()],
            created_at: chrono::Utc::now(),
        };
        store.save_memory_item(&item).await.unwrap();
        assert_eq!(
            store
                .list_memory_items(&agent_id, None)
                .await
                .unwrap()
                .len(),
            1
        );

        // Reconnecting at the latest schema is a no-op.
        drop(store);
        let again = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(again.schema_version().await.unwrap(), 5);
        assert!(again
            .get_permission_request(&request.id)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            again
                .get_agent_state(&agent_id, "subject-a")
                .await
                .unwrap()
                .unwrap()
                .data,
            json!({"step": 2})
        );
        assert_eq!(
            again
                .list_memory_items(&agent_id, None)
                .await
                .unwrap()
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[tokio::test]
    async fn v3_database_is_upgraded_to_v4_and_state_memory_roundtrip() {
        let path = temp_db();
        {
            let opts = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&path)
                .create_if_missing(true)
                .foreign_keys(true);
            let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
            for statement in V1_STATEMENTS
                .iter()
                .chain(V2_STATEMENTS.iter())
                .chain(V3_STATEMENTS.iter())
            {
                sqlx::query(statement).execute(&pool).await.unwrap();
            }
            sqlx::query("PRAGMA user_version = 3")
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }
        let store = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(store.schema_version().await.unwrap(), 5);

        let agent_id = AgentId::new();
        let other_agent = AgentId::new();
        for (subject, step) in [("zeta", 1), ("alpha", 2)] {
            let mut state = crate::state::AgentState::new(agent_id.clone(), subject);
            state.data = json!({"step": step});
            store.save_agent_state(&state).await.unwrap();
        }
        // Upsert replaces the document of the same (agent, subject).
        let mut updated = crate::state::AgentState::new(agent_id.clone(), "zeta");
        updated.data = json!({"step": 10});
        store.save_agent_state(&updated).await.unwrap();
        let mut foreign = crate::state::AgentState::new(other_agent.clone(), "alpha");
        foreign.data = json!({"foreign": true});
        store.save_agent_state(&foreign).await.unwrap();

        let listed = store.list_agent_states(&agent_id).await.unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].subject_id, "alpha");
        assert_eq!(listed[0].data, json!({"step": 2}));
        assert_eq!(listed[1].subject_id, "zeta");
        assert_eq!(listed[1].data, json!({"step": 10}));
        assert_eq!(
            store.list_agent_states(&other_agent).await.unwrap().len(),
            1
        );

        store.delete_agent_state(&agent_id, "zeta").await.unwrap();
        assert!(store
            .get_agent_state(&agent_id, "zeta")
            .await
            .unwrap()
            .is_none());
        assert_eq!(store.list_agent_states(&agent_id).await.unwrap().len(), 1);
        // Deleting a missing document is a no-op.
        store
            .delete_agent_state(&agent_id, "missing")
            .await
            .unwrap();

        // Memory items: insert, filter by subject, ordering, delete.
        let mut ids = Vec::new();
        for (idx, subject) in [None, Some("alpha"), Some("alpha"), Some("zeta")]
            .into_iter()
            .enumerate()
        {
            let item = crate::memory::MemoryItem {
                id: format!("mem_{idx}"),
                agent_id: agent_id.clone(),
                subject_id: subject.map(str::to_string),
                content: format!("fact {idx}"),
                tags: vec!["tag".to_string()],
                created_at: chrono::DateTime::parse_from_rfc3339(&format!(
                    "2026-01-01T00:00:0{idx}Z"
                ))
                .unwrap()
                .with_timezone(&chrono::Utc),
            };
            ids.push(item.id.clone());
            store.save_memory_item(&item).await.unwrap();
        }
        let foreign_item = crate::memory::MemoryItem {
            id: "mem_foreign".to_string(),
            agent_id: other_agent.clone(),
            subject_id: Some("alpha".to_string()),
            content: "other".to_string(),
            tags: Vec::new(),
            created_at: chrono::Utc::now(),
        };
        store.save_memory_item(&foreign_item).await.unwrap();
        // Upsert by id.
        let mut replaced = crate::memory::MemoryItem {
            id: "mem_0".to_string(),
            agent_id: agent_id.clone(),
            subject_id: None,
            content: "fact 0 updated".to_string(),
            tags: vec!["tag".to_string(), "more".to_string()],
            created_at: chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        };
        store.save_memory_item(&replaced).await.unwrap();

        let all = store.list_memory_items(&agent_id, None).await.unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].content, "fact 0 updated");
        assert_eq!(all[0].tags, vec!["tag".to_string(), "more".to_string()]);
        let alpha = store
            .list_memory_items(&agent_id, Some("alpha"))
            .await
            .unwrap();
        assert_eq!(alpha.len(), 2);
        assert!(alpha
            .iter()
            .all(|item| item.subject_id.as_deref() == Some("alpha")));
        assert_eq!(
            store
                .list_memory_items(&other_agent, Some("alpha"))
                .await
                .unwrap()
                .len(),
            1
        );

        assert!(store.delete_memory_item("mem_1").await.unwrap());
        assert!(!store.delete_memory_item("mem_1").await.unwrap());
        assert_eq!(
            store
                .list_memory_items(&agent_id, None)
                .await
                .unwrap()
                .len(),
            3
        );
        assert!(store.delete_memory_item(&ids[2]).await.unwrap());

        // Round-trip through a fresh connection.
        drop(store);
        let again = SqliteStore::connect(&db_url(&path)).await.unwrap();
        assert_eq!(again.schema_version().await.unwrap(), 5);
        assert_eq!(again.list_agent_states(&agent_id).await.unwrap().len(), 1);
        assert_eq!(
            again
                .list_memory_items(&agent_id, None)
                .await
                .unwrap()
                .len(),
            2
        );
        replaced.content.clear();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
