//! IDE sessions and messages.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ide::config::ModelRef;
use crate::ids::{MessageId, ProjectId, RunId, SessionId};

/// Default title for a new session (matches Click frontend).
pub const DEFAULT_SESSION_TITLE: &str = "Новый чат";

/// Session lifecycle state as seen by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// No active run.
    Idle,
    /// A run is executing.
    Running,
    /// A run is waiting for a permission decision.
    WaitingPermission,
    /// The last run failed.
    Error,
}

impl SessionStatus {
    /// Wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::WaitingPermission => "waiting_permission",
            Self::Error => "error",
        }
    }

    /// Parse wire string.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "idle" => Some(Self::Idle),
            "running" => Some(Self::Running),
            "waiting_permission" => Some(Self::WaitingPermission),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// An IDE chat session bound to an optional project.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    /// Id (`ses_…`).
    pub id: SessionId,
    /// Owning project, if any. `None` = chat-only session without a workspace.
    pub project_id: Option<ProjectId>,
    /// Title (defaults to `"Новый чат"`).
    pub title: String,
    /// Selected model.
    pub model: ModelRef,
    /// Optional agent configuration id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Lifecycle state.
    pub status: SessionStatus,
    /// Created timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Updated timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

impl Session {
    /// Create a new session with a fresh id.
    pub fn new(
        project_id: Option<ProjectId>,
        title: impl Into<String>,
        model: ModelRef,
        agent_id: Option<String>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: SessionId::new(),
            project_id,
            title: title.into(),
            model,
            agent_id,
            status: SessionStatus::Idle,
            created_at: now,
            updated_at: now,
        }
    }

    /// Epoch milliseconds of creation (Click frontend `createdAt`).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at.timestamp_millis()
    }

    /// Epoch milliseconds of last update (Click frontend `updatedAt`).
    pub fn updated_at_ms(&self) -> i64 {
        self.updated_at.timestamp_millis()
    }

    /// Touch `updated_at`.
    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }

    /// True when the session has the default (untitled) title.
    pub fn is_untitled(&self) -> bool {
        self.title.trim().is_empty() || self.title == DEFAULT_SESSION_TITLE
    }

    /// Derive a title from the first user message (first 40 chars + `…`).
    ///
    /// Mirrors the Click frontend's chat title behaviour.
    pub fn title_from_message(content: &str) -> String {
        let trimmed = content.trim();
        let collapsed: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
        let chars: Vec<char> = collapsed.chars().collect();
        if chars.is_empty() {
            return DEFAULT_SESSION_TITLE.to_string();
        }
        if chars.len() <= 40 {
            collapsed
        } else {
            let mut out: String = chars.into_iter().take(40).collect();
            out.push('…');
            out
        }
    }
}

/// Author of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    /// End user.
    User,
    /// Model.
    Assistant,
    /// Tool result.
    Tool,
    /// System prompt / instruction.
    System,
}

impl MessageRole {
    /// Wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::System => "system",
        }
    }

    /// Parse wire string.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            "tool" => Some(Self::Tool),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

/// Delivery state of a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    /// Accepted, not started.
    Pending,
    /// Streaming / generating.
    Streaming,
    /// Complete.
    Done,
    /// Failed.
    Error,
}

impl MessageStatus {
    /// Wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Streaming => "streaming",
            Self::Done => "done",
            Self::Error => "error",
        }
    }

    /// Parse wire string.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "streaming" => Some(Self::Streaming),
            "done" => Some(Self::Done),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Status of a tool call attached to an assistant message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    /// Requested by the model.
    Pending,
    /// Executing.
    Running,
    /// Finished successfully.
    Success,
    /// Failed or denied.
    Error,
}

/// A message inside a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    /// Id (`msg_…`).
    pub id: MessageId,
    /// Session id.
    pub session_id: SessionId,
    /// Run that produced/consumed this message, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// Monotonic per-session sequence number (1-based).
    pub seq: i64,
    /// Author.
    pub role: MessageRole,
    /// Text content.
    pub content: String,
    /// Delivery state.
    pub status: MessageStatus,
    /// `"provider/model"` for assistant messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Created timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Attachments (metadata only).
    #[serde(default)]
    pub attachments: Vec<Value>,
    /// Tool calls (assistant messages).
    #[serde(default, rename = "toolCalls")]
    pub tool_calls: Vec<Value>,
}

impl Message {
    /// Create a new message (not yet assigned a `seq`).
    pub fn new(
        session_id: SessionId,
        role: MessageRole,
        content: impl Into<String>,
        status: MessageStatus,
    ) -> Self {
        Self {
            id: MessageId::new(),
            session_id,
            run_id: None,
            seq: 0,
            role,
            content: content.into(),
            status,
            model: None,
            created_at: Utc::now(),
            attachments: Vec::new(),
            tool_calls: Vec::new(),
        }
    }

    /// Epoch milliseconds of creation (Click frontend `createdAt`).
    pub fn created_at_ms(&self) -> i64 {
        self.created_at.timestamp_millis()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_derived_from_first_message() {
        assert_eq!(Session::title_from_message("  Привет   мир "), "Привет мир");
        let long = "a".repeat(60);
        let title = Session::title_from_message(&long);
        assert_eq!(title.chars().count(), 41);
        assert!(title.ends_with('…'));
        assert_eq!(Session::title_from_message("   "), DEFAULT_SESSION_TITLE);
    }

    #[test]
    fn status_roundtrip() {
        for s in [
            SessionStatus::Idle,
            SessionStatus::Running,
            SessionStatus::WaitingPermission,
            SessionStatus::Error,
        ] {
            assert_eq!(SessionStatus::parse(s.as_str()), Some(s));
        }
    }
}
