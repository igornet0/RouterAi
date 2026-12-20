//! Persistent, sequenced IDE events streamed over SSE.
//!
//! An [`IdeEvent`] is the envelope persisted in the `ide_events` table and
//! replayed on `GET /api/v1/runs/{id}/events` / `GET /api/v1/sessions/{id}/events`.
//! `seq` is assigned per run by the store inside the insert statement; a
//! per-session `session_seq` is maintained as well so a session stream (all runs
//! plus session-scoped events) has one total order.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{EventId, RunId, SessionId};
use routerai_errors::{Result, UnifiedError};

/// High-volume progress event types that may be pruned ahead of the normal
/// retention window once their run has reached a terminal state.
pub const EPHEMERAL_EVENT_TYPES: &[&str] = &["message.delta", "tool_call.updated", "plan.updated"];

/// Terminal run event types. A `/runs/{id}/events` stream closes after one is
/// delivered.
pub const TERMINAL_EVENT_TYPES: &[&str] = &["run.completed", "run.failed", "run.cancelled"];

/// Whether `event_type` is an ephemeral (compactable) event type.
pub fn is_ephemeral_type(event_type: &str) -> bool {
    EPHEMERAL_EVENT_TYPES.contains(&event_type)
}

/// Whether `event_type` is a terminal run event type.
pub fn is_terminal_type(event_type: &str) -> bool {
    TERMINAL_EVENT_TYPES.contains(&event_type)
}

/// Severity marker used for retention decisions.
///
/// Every event is retained for the configured retention window; ephemeral
/// events of terminal runs may be removed earlier after the grace period.
/// Unknown types are treated as critical (kept for the full window).
pub fn is_critical_type(event_type: &str) -> bool {
    !is_ephemeral_type(event_type)
}

/// Sequenced IDE event envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdeEvent {
    /// Unique event id (`evt_…`), also used as the SSE `id:` field.
    pub id: EventId,
    /// Per-run sequence number assigned by the store (gaps never occur within a run).
    #[serde(default)]
    pub seq: i64,
    /// Owning session, when the event belongs to one.
    #[serde(default)]
    pub session_id: Option<SessionId>,
    /// Owning run, when the event belongs to one.
    #[serde(default)]
    pub run_id: Option<RunId>,
    /// Creation timestamp (UTC, serialized as RFC-3339 with milliseconds).
    #[serde(with = "ts_millis")]
    pub timestamp: DateTime<Utc>,
    /// Dotted snake_case event type (`message.delta`, `run.completed`, …).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Structured payload.
    pub payload: Value,
    /// Per-session total order assigned by the store (0 when not session-scoped).
    #[serde(skip)]
    pub(crate) session_seq: i64,
}

impl IdeEvent {
    /// Create a new event with a fresh id and the current timestamp.
    ///
    /// At least one of `session_id` / `run_id` is required so every event has a
    /// replayable scope; `seq` and `session_seq` are assigned by the store on
    /// append.
    pub fn new(
        event_type: impl Into<String>,
        session_id: Option<SessionId>,
        run_id: Option<RunId>,
        payload: Value,
    ) -> Result<Self> {
        let event_type = event_type.into();
        if session_id.is_none() && run_id.is_none() {
            return Err(UnifiedError::invalid(
                "IDE event requires a session_id or run_id",
            ));
        }
        if event_type.trim().is_empty() {
            return Err(UnifiedError::invalid("IDE event type must not be empty"));
        }
        Ok(Self {
            id: EventId::new(),
            seq: 0,
            session_id,
            run_id,
            timestamp: Utc::now(),
            event_type,
            payload,
            session_seq: 0,
        })
    }

    /// Per-session ordering sequence assigned by the store.
    pub fn session_seq(&self) -> i64 {
        self.session_seq
    }

    /// Whether this event is ephemeral (compactable ahead of the retention window).
    pub fn is_ephemeral(&self) -> bool {
        is_ephemeral_type(&self.event_type)
    }

    /// Whether this event is critical (never pruned before the retention window).
    pub fn is_critical(&self) -> bool {
        is_critical_type(&self.event_type)
    }

    /// Whether this event terminates its run's stream.
    pub fn is_terminal(&self) -> bool {
        is_terminal_type(&self.event_type)
    }
}

mod ts_millis {
    use chrono::{DateTime, SecondsFormat, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_rfc3339_opts(SecondsFormat::Millis, true))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<DateTime<Utc>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(DateTime::parse_from_rfc3339(&raw)
            .map_err(serde::de::Error::custom)?
            .with_timezone(&Utc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn envelope_serializes_type_and_millisecond_utc_timestamp() {
        let event = IdeEvent::new(
            "run.started",
            Some(SessionId::from_string("ses_1")),
            Some(RunId::from_string("run_1")),
            json!({ "status": "running" }),
        )
        .unwrap();
        let mut event = event;
        event.seq = 7;
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["seq"], 7);
        assert_eq!(value["type"], "run.started");
        assert_eq!(value["session_id"], "ses_1");
        assert_eq!(value["run_id"], "run_1");
        let ts = value["timestamp"].as_str().unwrap().to_string();
        assert!(ts.ends_with('Z'), "{ts}");
        assert_eq!(ts.len(), 24, "millisecond precision: {ts}");
        assert!(value.get("session_seq").is_none());
        assert!(value.get("event_type").is_none());

        let decoded: IdeEvent = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.event_type, "run.started");
        assert_eq!(decoded.seq, 7);
        assert_eq!(
            decoded
                .timestamp
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ts
        );
    }

    #[test]
    fn event_requires_a_scope_and_non_empty_type() {
        assert!(IdeEvent::new("x.y", None, None, json!({})).is_err());
        assert!(IdeEvent::new("  ", Some(SessionId::new()), None, json!({})).is_err());
        assert!(IdeEvent::new("x.y", Some(SessionId::new()), None, json!({})).is_ok());
        assert!(IdeEvent::new("x.y", None, Some(RunId::new()), json!({})).is_ok());
    }

    #[test]
    fn criticality_and_terminal_classification() {
        for kind in EPHEMERAL_EVENT_TYPES {
            let event = IdeEvent::new(*kind, None, Some(RunId::new()), json!({})).unwrap();
            assert!(event.is_ephemeral(), "{kind}");
            assert!(!event.is_critical(), "{kind}");
            assert!(!event.is_terminal(), "{kind}");
        }
        let unknown = IdeEvent::new("future.event", None, Some(RunId::new()), json!({})).unwrap();
        assert!(unknown.is_critical(), "unknown types are kept");
        assert!(!unknown.is_ephemeral());
        for kind in TERMINAL_EVENT_TYPES {
            let event = IdeEvent::new(*kind, None, Some(RunId::new()), json!({})).unwrap();
            assert!(event.is_terminal(), "{kind}");
            assert!(event.is_critical(), "{kind}");
        }
    }
}
