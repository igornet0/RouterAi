//! GitHub Actions management on top of the shared [`GitHubClient`].
//!
//! All networking lives in `GitHubClient` (the same HTTP client used by the
//! Issue/Milestone/Label/PR services); this layer validates inputs, builds
//! the GitHub REST requests and maps payloads into stable `Actions*Json`
//! results.
//!
//! Submodules:
//!   * [`types`] — raw API payloads, `--json` shapes, enums and parsers;
//!   * `workflows` — list/view/enable/disable workflows;
//!   * `runs` — list/view runs, rerun/rerun-failed/cancel/delete;
//!   * `jobs` — jobs of a run, single job view;
//!   * `logs` — job log download with size limits, paging, grep and expired
//!     archive handling;
//!   * `dispatch` — manual `workflow_dispatch` with input validation;
//!   * `secrets` — repository secret metadata + sealed writes (never reads
//!     values back);
//!   * `variables` — repository variable CRUD;
//!   * [`diagnostics`] — deterministic failure diagnostics from run logs.

pub mod diagnostics;
pub mod dispatch;
pub mod jobs;
pub mod logs;
pub mod runs;
pub mod secrets;
pub mod types;
pub mod variables;
pub mod workflows;

use crate::github::client::GitHubClient;
use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

pub use diagnostics::{
    analyze_logs, detect_problems, extract_log_errors, suggest_files, ProblemGroup,
};
pub use dispatch::{DispatchInput, DispatchInputKind, DispatchOptions, WorkflowInputSpec};
pub use logs::{LogOptions, LogSlice};
pub use types::*;

/// GitHub Actions operations.
#[derive(Debug, Clone)]
pub struct ActionsService {
    client: GitHubClient,
}

impl ActionsService {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    /// Underlying client (shared with the other GitHub services).
    pub fn client(&self) -> &GitHubClient {
        &self.client
    }

    pub(crate) fn repo_path(&self, repo: &GitHubRepository, suffix: &str) -> String {
        format!(
            "{}/repos/{}/{}{}",
            self.client.api_base(),
            repo.owner,
            repo.name,
            suffix
        )
    }

    pub(crate) fn validate_run_id(id: u64) -> Result<(), GitHubError> {
        if id == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "run id must be positive".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn validate_job_id(id: u64) -> Result<(), GitHubError> {
        if id == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "job id must be positive".into(),
            });
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// State normalization
// ---------------------------------------------------------------------------

/// Normalize a workflow run status + conclusion into one display state.
///
/// * run not completed → `queued` | `in_progress` | `waiting` | `requested` |
///   `pending` | `action_required` | `startup_failure` (or the raw value);
/// * run completed → its conclusion (`success`, `failure`, `cancelled`,
///   `skipped`, `timed_out`, `neutral`, `stale`, `startup_failure`,
///   `action_required`, `error`), or `completed` when GitHub has none.
pub fn normalize_run_state(status: &str, conclusion: Option<&str>) -> String {
    let status = status.trim().to_ascii_lowercase();
    match status.as_str() {
        "completed" => match conclusion.map(|c| c.trim().to_ascii_lowercase()) {
            Some(c) if !c.is_empty() => c,
            _ => "completed".to_string(),
        },
        "" => match conclusion.map(|c| c.trim().to_ascii_lowercase()) {
            Some(c) if !c.is_empty() => c,
            _ => "unknown".to_string(),
        },
        other => other.to_string(),
    }
}

/// Whether a normalized state is a failure-like verdict.
pub fn is_failure_state(state: &str) -> bool {
    matches!(
        state,
        "failure" | "error" | "timed_out" | "cancelled" | "action_required" | "startup_failure"
    )
}

/// Whether a normalized state is still running / waiting.
pub fn is_pending_state(state: &str) -> bool {
    matches!(
        state,
        "queued" | "in_progress" | "pending" | "waiting" | "requested"
    )
}

/// Duration between two ISO-8601 timestamps in whole seconds (non-negative).
pub(crate) fn duration_between(start: Option<&str>, end: Option<&str>) -> Option<u64> {
    let (start, end) = (start?, end?);
    let a = chrono::DateTime::parse_from_rfc3339(start.trim()).ok()?;
    let b = chrono::DateTime::parse_from_rfc3339(end.trim()).ok()?;
    let secs = (b - a).num_seconds();
    Some(secs.max(0) as u64)
}
