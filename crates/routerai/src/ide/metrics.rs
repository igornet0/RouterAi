//! In-process runtime metrics for the IDE backend.
//!
//! [`Metrics`] is a lock-free set of counters exposed by
//! [`RouterRuntime::metrics`](crate::runtime::RouterRuntime::metrics) and the
//! `GET /api/v1/metrics` endpoint. It covers run outcomes, errors, tool
//! latency, active sessions/runs, SSE subscribers and SQLite lock retries.
//!
//! All counters are monotonic (never reset) so they can be scraped by any
//! external monitoring agent; gauges (`active_runs`, `active_sessions`,
//! `sse_subscribers`) reflect the current value at the time of the snapshot.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Cumulative counters (never reset during the process lifetime).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCounters {
    /// Runs accepted (`run.started` emitted).
    pub started: u64,
    /// Runs finished with `run.completed`.
    pub completed: u64,
    /// Runs finished with `run.failed` (non-timeout failures).
    pub failed: u64,
    /// Runs finished with `run.cancelled`.
    pub cancelled: u64,
    /// Runs finished with `run.failed` / `timed_out`.
    pub timed_out: u64,
}

/// Error counters by source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorCounters {
    /// IDE runs that finished with a failure (non-timeout).
    pub runs_failed: u64,
    /// IDE runs that finished with a timeout.
    pub runs_timed_out: u64,
    /// Tool calls that returned an error result.
    pub tool_errors: u64,
    /// Storage write operations that retried after a transient SQLite lock.
    pub storage_busy_retries: u64,
}

/// Latency statistics for one tool (all durations in milliseconds).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolLatencyStats {
    /// Number of completed tool calls (success or error).
    pub count: u64,
    /// Number of failed tool calls.
    pub errors: u64,
    /// Sum of durations in milliseconds.
    pub total_ms: u64,
    /// Longest observed duration in milliseconds.
    pub max_ms: u64,
}

impl ToolLatencyStats {
    /// Mean latency in milliseconds (`0.0` when no calls were recorded).
    pub fn mean_ms(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.total_ms as f64 / self.count as f64
        }
    }
}

/// Convert a snapshot to JSON, adding the derived `mean_ms` field to every
/// tool entry so dashboards do not have to compute it themselves.
impl From<MetricsSnapshot> for serde_json::Value {
    fn from(snapshot: MetricsSnapshot) -> Self {
        let mut value = serde_json::to_value(&snapshot).unwrap_or(serde_json::Value::Null);
        if let Some(tools) = value.get_mut("tools").and_then(|t| t.as_object_mut()) {
            for (id, stats) in &snapshot.tools {
                if let Some(entry) = tools.get_mut(id).and_then(|e| e.as_object_mut()) {
                    entry.insert("mean_ms".to_string(), serde_json::json!(stats.mean_ms()));
                }
            }
        }
        value
    }
}

/// Point-in-time snapshot of every metric.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetricsSnapshot {
    /// Run outcome counters.
    pub runs: RunCounters,
    /// Error counters.
    pub errors: ErrorCounters,
    /// Runs currently queued/running in this process.
    pub active_runs: u64,
    /// Sessions with an active run in this process.
    pub active_sessions: u64,
    /// Current number of IDE SSE subscribers.
    pub sse_subscribers: u64,
    /// Tool latency statistics keyed by tool id (or the model-reported name
    /// for unknown tools).
    pub tools: BTreeMap<String, ToolLatencyStats>,
}

/// Lock-free runtime metrics.
#[derive(Debug, Default)]
pub struct Metrics {
    runs_started: AtomicU64,
    runs_completed: AtomicU64,
    runs_failed: AtomicU64,
    runs_cancelled: AtomicU64,
    runs_timed_out: AtomicU64,
    tool_errors: AtomicU64,
    storage_busy_retries: AtomicU64,
    sse_subscribers: AtomicI64,
    tools: RwLock<BTreeMap<String, ToolLatencyStats>>,
}

impl Metrics {
    /// Create zeroed metrics.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that a run was accepted.
    pub fn record_run_started(&self) {
        self.runs_started.fetch_add(1, Ordering::Relaxed);
    }

    /// Record a terminal run outcome.
    pub fn record_run_finished(&self, outcome: RunOutcome) {
        match outcome {
            RunOutcome::Completed => {
                self.runs_completed.fetch_add(1, Ordering::Relaxed);
            }
            RunOutcome::Cancelled => {
                self.runs_cancelled.fetch_add(1, Ordering::Relaxed);
            }
            RunOutcome::Failed => {
                self.runs_failed.fetch_add(1, Ordering::Relaxed);
            }
            RunOutcome::TimedOut => {
                self.runs_timed_out.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Record one tool execution (`duration` measured around the call).
    pub fn record_tool(&self, tool_id: &str, duration: Duration, is_error: bool) {
        let ms = duration.as_millis().min(u64::MAX as u128) as u64;
        if is_error {
            self.tool_errors.fetch_add(1, Ordering::Relaxed);
        }
        let mut guard = self
            .tools
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.entry(tool_id.to_string()).or_default();
        entry.count = entry.count.saturating_add(1);
        if is_error {
            entry.errors = entry.errors.saturating_add(1);
        }
        entry.total_ms = entry.total_ms.saturating_add(ms);
        entry.max_ms = entry.max_ms.max(ms);
    }

    /// Record that a storage write retried after a transient SQLite lock.
    pub fn record_storage_busy_retry(&self) {
        self.storage_busy_retries.fetch_add(1, Ordering::Relaxed);
    }

    /// Set the current IDE SSE subscriber count.
    pub fn set_sse_subscribers(&self, count: usize) {
        self.sse_subscribers
            .store(count.min(i64::MAX as usize) as i64, Ordering::Relaxed);
    }

    /// Increment the live IDE SSE subscriber gauge (an SSE stream was opened).
    pub fn sse_subscriber_opened(&self) {
        self.sse_subscribers.fetch_add(1, Ordering::Relaxed);
    }

    /// Decrement the live IDE SSE subscriber gauge (an SSE stream was closed).
    pub fn sse_subscriber_closed(&self) {
        // Saturating: never go negative even if a guard is somehow dropped
        // twice or after `set_sse_subscribers`.
        let mut current = self.sse_subscribers.load(Ordering::Relaxed);
        while current > 0 {
            match self.sse_subscribers.compare_exchange_weak(
                current,
                current - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
    }

    /// Build a consistent-enough snapshot for reporting.
    ///
    /// `active_runs` / `active_sessions` are supplied by the caller (the run
    /// manager owns the active maps).
    pub fn snapshot(&self, active_runs: u64, active_sessions: u64) -> MetricsSnapshot {
        let tools = self
            .tools
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        MetricsSnapshot {
            runs: RunCounters {
                started: self.runs_started.load(Ordering::Relaxed),
                completed: self.runs_completed.load(Ordering::Relaxed),
                failed: self.runs_failed.load(Ordering::Relaxed),
                cancelled: self.runs_cancelled.load(Ordering::Relaxed),
                timed_out: self.runs_timed_out.load(Ordering::Relaxed),
            },
            errors: ErrorCounters {
                runs_failed: self.runs_failed.load(Ordering::Relaxed),
                runs_timed_out: self.runs_timed_out.load(Ordering::Relaxed),
                tool_errors: self.tool_errors.load(Ordering::Relaxed),
                storage_busy_retries: self.storage_busy_retries.load(Ordering::Relaxed),
            },
            active_runs,
            active_sessions,
            sse_subscribers: self.sse_subscribers.load(Ordering::Relaxed).max(0) as u64,
            tools,
        }
    }
}

/// Terminal outcome recorded in run counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// `run.completed`.
    Completed,
    /// `run.cancelled`.
    Cancelled,
    /// `run.failed` (`status: "failed"`).
    Failed,
    /// `run.failed` (`status: "timed_out"`).
    TimedOut,
}

/// Shared metrics handle stored by the runtime.
pub type SharedMetrics = Arc<Metrics>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_accumulate_and_snapshot() {
        let metrics = Metrics::new();
        metrics.record_run_started();
        metrics.record_run_finished(RunOutcome::Completed);
        metrics.record_run_finished(RunOutcome::Failed);
        metrics.record_run_finished(RunOutcome::TimedOut);
        metrics.record_run_finished(RunOutcome::Cancelled);
        metrics.record_tool("fs.read", Duration::from_millis(10), false);
        metrics.record_tool("fs.read", Duration::from_millis(30), true);
        metrics.record_storage_busy_retry();
        metrics.set_sse_subscribers(3);

        let snapshot = metrics.snapshot(2, 1);
        assert_eq!(snapshot.runs.started, 1);
        assert_eq!(snapshot.runs.completed, 1);
        assert_eq!(snapshot.runs.failed, 1);
        assert_eq!(snapshot.runs.timed_out, 1);
        assert_eq!(snapshot.runs.cancelled, 1);
        assert_eq!(snapshot.errors.runs_failed, 1);
        assert_eq!(snapshot.errors.runs_timed_out, 1);
        assert_eq!(snapshot.errors.tool_errors, 1);
        assert_eq!(snapshot.errors.storage_busy_retries, 1);
        assert_eq!(snapshot.active_runs, 2);
        assert_eq!(snapshot.active_sessions, 1);
        assert_eq!(snapshot.sse_subscribers, 3);
        let fs = snapshot.tools.get("fs.read").expect("fs.read stats");
        assert_eq!(fs.count, 2);
        assert_eq!(fs.errors, 1);
        assert_eq!(fs.total_ms, 40);
        assert_eq!(fs.max_ms, 30);
        assert_eq!(fs.mean_ms(), 20.0);
    }

    #[test]
    fn empty_tool_stats_have_zero_mean() {
        assert_eq!(ToolLatencyStats::default().mean_ms(), 0.0);
    }

    #[test]
    fn snapshot_serializes_to_json() {
        let metrics = Metrics::new();
        metrics.record_tool("exec.command", Duration::from_millis(5), false);
        let value = serde_json::to_value(metrics.snapshot(0, 0)).expect("serialize");
        assert_eq!(value["tools"]["exec.command"]["count"], 1);
        assert_eq!(value["tools"]["exec.command"]["total_ms"], 5);
        assert_eq!(value["runs"]["started"], 0);
    }
}
