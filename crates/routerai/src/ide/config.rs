//! Effective IDE configuration (non-secret).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Context-window preset selected for a model.
///
/// `Low`/`Medium`/`High` override the model's declared context window when
/// resolving the run budget (`ContextBudget::resolve`); `Default` keeps the
/// model metadata (falling back to
/// [`crate::ide::context::DEFAULT_CONTEXT_WINDOW`]). In the UI `default`
/// is labelled «150К».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextLevel {
    /// Default window (model metadata; UI label «150К»).
    #[default]
    Default,
    /// Low window: 100K tokens.
    Low,
    /// Medium window: 200K tokens.
    Medium,
    /// High window: 500K tokens.
    High,
}

impl ContextLevel {
    /// Wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Parse a wire string (case-insensitive, trimmed).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    /// Context window in tokens for this level.
    pub fn tokens(&self) -> u64 {
        match self {
            Self::Default => CONTEXT_LEVEL_DEFAULT_TOKENS,
            Self::Low => CONTEXT_LEVEL_LOW_TOKENS,
            Self::Medium => CONTEXT_LEVEL_MEDIUM_TOKENS,
            Self::High => CONTEXT_LEVEL_HIGH_TOKENS,
        }
    }
}

/// Context window for the `default` level: 150K tokens.
pub const CONTEXT_LEVEL_DEFAULT_TOKENS: u64 = 150_000;
/// Context window for the `low` level: 100K tokens.
pub const CONTEXT_LEVEL_LOW_TOKENS: u64 = 100_000;
/// Context window for the `medium` level: 200K tokens.
pub const CONTEXT_LEVEL_MEDIUM_TOKENS: u64 = 200_000;
/// Context window for the `high` level: 500K tokens.
pub const CONTEXT_LEVEL_HIGH_TOKENS: u64 = 500_000;

/// A provider/model pair selected for a session, plus the context level.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelRef {
    /// Provider id (`deepseek`, `openai`, …).
    pub provider: String,
    /// Model id within the provider.
    pub model: String,
    /// Context-window preset (defaults to [`ContextLevel::Default`]).
    #[serde(default)]
    pub context_level: ContextLevel,
}

impl ModelRef {
    /// Create with the default context level.
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            context_level: ContextLevel::Default,
        }
    }

    /// Create with an explicit context level.
    pub fn with_level(
        provider: impl Into<String>,
        model: impl Into<String>,
        level: ContextLevel,
    ) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            context_level: level,
        }
    }

    /// `"provider/model"` display form (matches Click `Message.model`).
    pub fn display(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    /// Whether provider and model are non-empty.
    pub fn is_valid(&self) -> bool {
        !self.provider.trim().is_empty() && !self.model.trim().is_empty()
    }
}

/// IDE-facing settings derived from CLI flags, environment and defaults.
///
/// Secrets (API keys, auth token value, encrypted store) are never part of this
/// structure; only the path to the token file is kept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeConfig {
    /// Data directory (SQLite DB, credentials, auth token, pricing sheet).
    pub data_dir: PathBuf,
    /// Optional allow-list root: projects must live inside it when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    /// Maximum concurrent agent runs (bounded concurrency).
    pub max_concurrent_runs: usize,
    /// Maximum messages returned by one list request.
    pub max_page_size: usize,
    /// Default model used when a session does not specify one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<ModelRef>,
    /// Whether bearer-token authentication is enforced on `/api/v1/*`.
    pub auth_enabled: bool,
    /// Path to the local bearer token (`<data_dir>/auth.token`, mode 0600).
    pub auth_token_path: PathBuf,
    /// Explicit CORS origins. Empty means same-origin only (no cross-origin
    /// `Access-Control-Allow-Origin` header is sent).
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// Database schema version observed at startup.
    pub schema_version: i64,
    /// Days every IDE event is retained before the cleanup job prunes it.
    #[serde(default = "default_event_retention_days")]
    pub event_retention_days: u64,
    /// Grace window after a run becomes terminal before its ephemeral events
    /// (`message.delta`, `tool_call.updated`, `plan.updated`) are pruned.
    #[serde(default = "default_ephemeral_event_grace_secs")]
    pub ephemeral_event_grace_secs: u64,
    /// Interval between IDE event retention cleanup runs.
    #[serde(default = "default_event_cleanup_interval_secs")]
    pub event_cleanup_interval_secs: u64,
    /// How long an operator has to answer a `permission.requested` prompt
    /// before the request expires and the tool call is denied.
    #[serde(default = "default_approval_timeout_secs")]
    pub approval_timeout_secs: u64,
    /// How long graceful shutdown waits for active runs to cancel and persist
    /// their terminal state before exiting.
    #[serde(default = "default_drain_timeout_secs")]
    pub drain_timeout_secs: u64,
    /// Whether the background SQLite backup/compaction job is enabled.
    #[serde(default = "default_backup_enabled")]
    pub backup_enabled: bool,
    /// Directory where SQLite backups are written (default
    /// `<data_dir>/backups`). `None` disables backups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<PathBuf>,
    /// Interval between backup + compaction cycles, in seconds.
    #[serde(default = "default_backup_interval_secs")]
    pub backup_interval_secs: u64,
    /// Number of newest backups kept in `backup_dir` (older ones are deleted).
    #[serde(default = "default_backup_retention")]
    pub backup_retention: usize,
    /// Maximum request body size accepted by `/api/v1/*`, in bytes.
    #[serde(default = "default_max_body_bytes")]
    pub max_body_bytes: usize,
    /// Maximum run-start requests (`POST .../runs`, `POST .../regenerate`)
    /// allowed per client within `run_rate_limit_window_secs`. `0` disables
    /// the limiter.
    #[serde(default = "default_run_rate_limit_max")]
    pub run_rate_limit_max: u64,
    /// Sliding window for the run-start rate limiter, in seconds.
    #[serde(default = "default_run_rate_limit_window_secs")]
    pub run_rate_limit_window_secs: u64,
    /// Phase 6: external MCP servers (Streamable HTTP). Never serialize the
    /// raw struct (`token` is skipped); API responses use `public_json()`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<routerai_mcp::McpServerConfig>,
    /// Phase 6: LSP servers for the `diagnostics.lsp` tool, keyed by file
    /// extension. Passed to the tool through `ROUTERAI_LSP_SERVERS`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lsp_servers: rtools::diagnostics::lsp::LspServerMap,
}

/// Default event retention window in days.
pub const DEFAULT_EVENT_RETENTION_DAYS: u64 = 30;
/// Default grace window for ephemeral events of terminal runs, in seconds.
pub const DEFAULT_EPHEMERAL_EVENT_GRACE_SECS: u64 = 3600;
/// Default cleanup interval in seconds.
pub const DEFAULT_EVENT_CLEANUP_INTERVAL_SECS: u64 = 3600;
/// Upper bound on retention days (100 years) to avoid date overflow.
pub const MAX_EVENT_RETENTION_DAYS: u64 = 36500;
/// Upper bound on grace/cleanup durations (1 year) to avoid timer overflow.
pub const MAX_EVENT_DURATION_SECS: u64 = 365 * 24 * 3600;
/// Default approval timeout for `permission.requested`, in seconds.
pub const DEFAULT_APPROVAL_TIMEOUT_SECS: u64 = 300;
/// Default graceful-shutdown drain timeout, in seconds.
pub const DEFAULT_DRAIN_TIMEOUT_SECS: u64 = 10;
/// Upper bound on the drain timeout (5 minutes).
pub const MAX_DRAIN_TIMEOUT_SECS: u64 = 300;
/// Default SQLite backup + compaction interval (6 hours).
pub const DEFAULT_BACKUP_INTERVAL_SECS: u64 = 6 * 3600;
/// Minimum backup interval (5 minutes).
pub const MIN_BACKUP_INTERVAL_SECS: u64 = 300;
/// Default number of backups kept.
pub const DEFAULT_BACKUP_RETENTION: usize = 7;
/// Upper bound on retained backups.
pub const MAX_BACKUP_RETENTION: usize = 100;
/// Default request body limit for `/api/v1/*`: 2 MiB.
pub const DEFAULT_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Maximum accepted request body size: 64 MiB.
pub const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
/// Default run-start rate limit: 30 requests per client per window.
pub const DEFAULT_RUN_RATE_LIMIT_MAX: u64 = 30;
/// Default run-start rate-limit window, in seconds.
pub const DEFAULT_RUN_RATE_LIMIT_WINDOW_SECS: u64 = 60;
/// Maximum number of tracked rate-limit clients (bounds memory).
pub const MAX_RATE_LIMIT_CLIENTS: usize = 10_000;

fn default_event_retention_days() -> u64 {
    DEFAULT_EVENT_RETENTION_DAYS
}

fn default_ephemeral_event_grace_secs() -> u64 {
    DEFAULT_EPHEMERAL_EVENT_GRACE_SECS
}

fn default_event_cleanup_interval_secs() -> u64 {
    DEFAULT_EVENT_CLEANUP_INTERVAL_SECS
}

fn default_approval_timeout_secs() -> u64 {
    DEFAULT_APPROVAL_TIMEOUT_SECS
}

fn default_drain_timeout_secs() -> u64 {
    DEFAULT_DRAIN_TIMEOUT_SECS
}

fn default_backup_enabled() -> bool {
    true
}

fn default_backup_interval_secs() -> u64 {
    DEFAULT_BACKUP_INTERVAL_SECS
}

fn default_backup_retention() -> usize {
    DEFAULT_BACKUP_RETENTION
}

fn default_max_body_bytes() -> usize {
    DEFAULT_MAX_BODY_BYTES
}

fn default_run_rate_limit_max() -> u64 {
    DEFAULT_RUN_RATE_LIMIT_MAX
}

fn default_run_rate_limit_window_secs() -> u64 {
    DEFAULT_RUN_RATE_LIMIT_WINDOW_SECS
}

impl IdeConfig {
    /// Build configuration for a data directory with defaults.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let auth_token_path = data_dir.join("auth.token");
        let backup_dir = Some(data_dir.join("backups"));
        Self {
            data_dir,
            workspace_root: None,
            max_concurrent_runs: 4,
            max_page_size: 200,
            default_model: None,
            // Local client by default: no token login required on `/api/v1/*`.
            auth_enabled: false,
            auth_token_path,
            allowed_origins: Vec::new(),
            schema_version: 0,
            event_retention_days: DEFAULT_EVENT_RETENTION_DAYS,
            ephemeral_event_grace_secs: DEFAULT_EPHEMERAL_EVENT_GRACE_SECS,
            event_cleanup_interval_secs: DEFAULT_EVENT_CLEANUP_INTERVAL_SECS,
            approval_timeout_secs: DEFAULT_APPROVAL_TIMEOUT_SECS,
            drain_timeout_secs: DEFAULT_DRAIN_TIMEOUT_SECS,
            backup_enabled: true,
            backup_dir,
            backup_interval_secs: DEFAULT_BACKUP_INTERVAL_SECS,
            backup_retention: DEFAULT_BACKUP_RETENTION,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            run_rate_limit_max: DEFAULT_RUN_RATE_LIMIT_MAX,
            run_rate_limit_window_secs: DEFAULT_RUN_RATE_LIMIT_WINDOW_SECS,
            mcp_servers: Vec::new(),
            lsp_servers: BTreeMap::new(),
        }
    }

    /// Effective event retention window (clamped to [`MAX_EVENT_RETENTION_DAYS`]).
    pub fn event_retention(&self) -> chrono::Duration {
        let days = self.event_retention_days.clamp(1, MAX_EVENT_RETENTION_DAYS) as i64;
        chrono::Duration::days(days)
    }

    /// Effective grace window for ephemeral events of terminal runs
    /// (clamped to [`MAX_EVENT_DURATION_SECS`]).
    pub fn ephemeral_grace(&self) -> chrono::Duration {
        let secs = self.ephemeral_event_grace_secs.min(MAX_EVENT_DURATION_SECS) as i64;
        chrono::Duration::seconds(secs)
    }

    /// Effective cleanup interval (at least one second, at most
    /// [`MAX_EVENT_DURATION_SECS`]).
    pub fn cleanup_interval(&self) -> std::time::Duration {
        let secs = self
            .event_cleanup_interval_secs
            .clamp(1, MAX_EVENT_DURATION_SECS);
        std::time::Duration::from_secs(secs)
    }

    /// Effective approval timeout (at least one second, at most
    /// [`MAX_EVENT_DURATION_SECS`]).
    pub fn approval_timeout(&self) -> std::time::Duration {
        let secs = self.approval_timeout_secs.clamp(1, MAX_EVENT_DURATION_SECS);
        std::time::Duration::from_secs(secs)
    }

    /// Effective graceful-shutdown drain timeout (at least one second, at most
    /// [`MAX_DRAIN_TIMEOUT_SECS`]).
    pub fn drain_timeout(&self) -> std::time::Duration {
        let secs = self.drain_timeout_secs.clamp(1, MAX_DRAIN_TIMEOUT_SECS);
        std::time::Duration::from_secs(secs)
    }

    /// Effective backup + compaction interval (at least
    /// [`MIN_BACKUP_INTERVAL_SECS`], at most [`MAX_EVENT_DURATION_SECS`]).
    pub fn backup_interval(&self) -> std::time::Duration {
        let secs = self
            .backup_interval_secs
            .clamp(MIN_BACKUP_INTERVAL_SECS, MAX_EVENT_DURATION_SECS);
        std::time::Duration::from_secs(secs)
    }

    /// Effective number of backups kept (at least 1, at most
    /// [`MAX_BACKUP_RETENTION`]).
    pub fn backup_retention(&self) -> usize {
        self.backup_retention.clamp(1, MAX_BACKUP_RETENTION)
    }

    /// Effective request body limit (at least 1 KiB, at most [`MAX_BODY_BYTES`]).
    pub fn max_body_bytes(&self) -> usize {
        self.max_body_bytes.clamp(1024, MAX_BODY_BYTES)
    }

    /// Effective run-start rate-limit window.
    pub fn run_rate_limit_window(&self) -> std::time::Duration {
        std::time::Duration::from_secs(
            self.run_rate_limit_window_secs
                .clamp(1, MAX_EVENT_DURATION_SECS),
        )
    }

    /// Parse a positive integer env override; `None` (or zero/non-numeric) when
    /// the value should be ignored in favour of the default.
    pub fn parse_positive_u64(raw: &str) -> Option<u64> {
        raw.trim().parse::<u64>().ok().filter(|v| *v > 0)
    }

    /// Override the workspace allow-list root.
    pub fn with_workspace_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.workspace_root = Some(root.into());
        self
    }

    /// Override the default model (default context level).
    pub fn with_default_model(
        mut self,
        provider: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        self.default_model = Some(ModelRef::new(provider, model));
        self
    }

    /// Override the default model together with its context level.
    pub fn with_default_model_and_level(
        mut self,
        provider: impl Into<String>,
        model: impl Into<String>,
        level: ContextLevel,
    ) -> Self {
        self.default_model = Some(ModelRef::with_level(provider, model, level));
        self
    }

    /// Parse a comma-separated origin list (`ROUTERAI_ALLOWED_ORIGINS`).
    pub fn parse_origins(raw: &str) -> Vec<String> {
        raw.split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_end_matches('/').to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_trimmed_and_deduplicated_by_caller() {
        let origins = IdeConfig::parse_origins("http://localhost:5173/, https://app.example.com ,");
        assert_eq!(
            origins,
            vec![
                "http://localhost:5173".to_string(),
                "https://app.example.com".to_string()
            ]
        );
    }

    #[test]
    fn model_ref_display_and_validity() {
        let m = ModelRef::new("deepseek", "deepseek-chat");
        assert_eq!(m.display(), "deepseek/deepseek-chat");
        assert!(m.is_valid());
        assert!(!ModelRef::new("", "x").is_valid());
        assert_eq!(m.context_level, ContextLevel::Default);
    }

    #[test]
    fn model_ref_serde_defaults_level_and_roundtrips() {
        let legacy: ModelRef =
            serde_json::from_str(r#"{"provider":"deepseek","model":"deepseek-chat"}"#).unwrap();
        assert_eq!(legacy.context_level, ContextLevel::Default);
        let high = ModelRef::with_level("deepseek", "deepseek-chat", ContextLevel::High);
        let wire = serde_json::to_string(&high).unwrap();
        assert!(wire.contains(r#""context_level":"high""#), "{wire}");
        let back: ModelRef = serde_json::from_str(&wire).unwrap();
        assert_eq!(back, high);
    }

    #[test]
    fn context_levels_map_to_expected_windows() {
        assert_eq!(ContextLevel::Default.tokens(), 150_000);
        assert_eq!(ContextLevel::Low.tokens(), 100_000);
        assert_eq!(ContextLevel::Medium.tokens(), 200_000);
        assert_eq!(ContextLevel::High.tokens(), 500_000);
        assert_eq!(ContextLevel::parse(" High "), Some(ContextLevel::High));
        assert_eq!(ContextLevel::parse("medium"), Some(ContextLevel::Medium));
        assert_eq!(ContextLevel::parse("low"), Some(ContextLevel::Low));
        assert_eq!(ContextLevel::parse("default"), Some(ContextLevel::Default));
        assert_eq!(ContextLevel::parse("turbo"), None);
    }

    #[test]
    fn retention_defaults_and_clamps() {
        let cfg = IdeConfig::new("/tmp/x");
        assert_eq!(cfg.event_retention_days, DEFAULT_EVENT_RETENTION_DAYS);
        assert_eq!(
            cfg.ephemeral_event_grace_secs,
            DEFAULT_EPHEMERAL_EVENT_GRACE_SECS
        );
        assert_eq!(
            cfg.event_cleanup_interval_secs,
            DEFAULT_EVENT_CLEANUP_INTERVAL_SECS
        );
        assert_eq!(cfg.event_retention(), chrono::Duration::days(30));
        assert_eq!(cfg.ephemeral_grace(), chrono::Duration::seconds(3600));
        assert_eq!(cfg.cleanup_interval(), std::time::Duration::from_secs(3600));

        let mut wild = cfg.clone();
        wild.event_retention_days = u64::MAX;
        wild.ephemeral_event_grace_secs = u64::MAX;
        wild.event_cleanup_interval_secs = u64::MAX;
        assert_eq!(
            wild.event_retention(),
            chrono::Duration::days(MAX_EVENT_RETENTION_DAYS as i64)
        );
        assert_eq!(
            wild.ephemeral_grace(),
            chrono::Duration::seconds(MAX_EVENT_DURATION_SECS as i64)
        );
        assert_eq!(
            wild.cleanup_interval(),
            std::time::Duration::from_secs(MAX_EVENT_DURATION_SECS)
        );

        let mut zero = cfg.clone();
        zero.event_retention_days = 0;
        zero.ephemeral_event_grace_secs = 0;
        zero.event_cleanup_interval_secs = 0;
        assert_eq!(zero.event_retention(), chrono::Duration::days(1));
        assert_eq!(zero.ephemeral_grace(), chrono::Duration::seconds(0));
        assert_eq!(zero.cleanup_interval(), std::time::Duration::from_secs(1));

        // Deserialization fills the retention defaults.
        let parsed: IdeConfig = serde_json::from_value(serde_json::json!({
            "data_dir": "/tmp/x",
            "max_concurrent_runs": 4,
            "max_page_size": 200,
            "auth_enabled": true,
            "auth_token_path": "/tmp/x/auth.token",
            "schema_version": 2
        }))
        .unwrap();
        assert_eq!(parsed.event_retention_days, DEFAULT_EVENT_RETENTION_DAYS);
        assert_eq!(
            parsed.ephemeral_event_grace_secs,
            DEFAULT_EPHEMERAL_EVENT_GRACE_SECS
        );
        assert_eq!(
            parsed.event_cleanup_interval_secs,
            DEFAULT_EVENT_CLEANUP_INTERVAL_SECS
        );
        assert_eq!(parsed.approval_timeout_secs, DEFAULT_APPROVAL_TIMEOUT_SECS);
        assert_eq!(
            parsed.approval_timeout(),
            std::time::Duration::from_secs(300)
        );

        let mut zero_timeout = cfg.clone();
        zero_timeout.approval_timeout_secs = 0;
        assert_eq!(
            zero_timeout.approval_timeout(),
            std::time::Duration::from_secs(1)
        );
        zero_timeout.approval_timeout_secs = u64::MAX;
        assert_eq!(
            zero_timeout.approval_timeout(),
            std::time::Duration::from_secs(MAX_EVENT_DURATION_SECS)
        );
    }

    #[test]
    fn env_override_parsing_rejects_zero_and_garbage() {
        assert_eq!(IdeConfig::parse_positive_u64(" 7 "), Some(7));
        assert_eq!(IdeConfig::parse_positive_u64("0"), None);
        assert_eq!(IdeConfig::parse_positive_u64("-3"), None);
        assert_eq!(IdeConfig::parse_positive_u64("abc"), None);
        assert_eq!(IdeConfig::parse_positive_u64(""), None);
    }
}
