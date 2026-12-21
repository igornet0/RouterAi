//! IDE backend domain: projects, sessions, messages, events and configuration.
//!
//! This module sits on top of the existing RouterAi runtime (agent runs, tools,
//! event bus, SQLite store) and does not duplicate any of it. Phase 1 provides
//! the persistent project/session/message domain model; Phase 2 adds
//! [`IdeEvent`], retention configuration and the runtime event bus used by the
//! replayable SSE transport. Later phases (runs, permissions) build on it.

pub mod config;
pub mod context;
pub mod event;
pub mod metrics;
pub mod permissions;
pub mod project;
pub mod run_manager;
pub mod session;

pub use config::{
    ContextLevel, IdeConfig, ModelRef, CONTEXT_LEVEL_DEFAULT_TOKENS, CONTEXT_LEVEL_HIGH_TOKENS,
    CONTEXT_LEVEL_LOW_TOKENS, CONTEXT_LEVEL_MEDIUM_TOKENS, DEFAULT_BACKUP_INTERVAL_SECS,
    DEFAULT_BACKUP_RETENTION, DEFAULT_DRAIN_TIMEOUT_SECS, DEFAULT_MAX_BODY_BYTES,
    DEFAULT_RUN_RATE_LIMIT_MAX, DEFAULT_RUN_RATE_LIMIT_WINDOW_SECS, MAX_BACKUP_RETENTION,
    MAX_BODY_BYTES, MAX_DRAIN_TIMEOUT_SECS, MAX_RATE_LIMIT_CLIENTS, MIN_BACKUP_INTERVAL_SECS,
};
pub use context::{
    attachment_text, build_context, estimate_message_tokens, estimate_tokens, format_user_content,
    truncate_tool_output, ContextBudget,
};
pub use event::IdeEvent;
pub use metrics::{
    ErrorCounters, Metrics, MetricsSnapshot, RunCounters, RunOutcome, SharedMetrics,
    ToolLatencyStats,
};
pub use permissions::{
    PermissionManager, PermissionOutcome, DEFAULT_APPROVAL_TIMEOUT_SECS,
    MAX_ARGUMENTS_SUMMARY_CHARS,
};
pub use project::{Project, ProjectStoreError};
pub use run_manager::{
    CancelResult, DrainReport, NewRunMessage, RegenerateRequest, RunManager, SessionRunRequest,
    StartedRun, DEFAULT_MAX_CONCURRENT_RUNS,
};
pub use session::{Message, MessageRole, MessageStatus, Session, SessionStatus, ToolCallStatus};
