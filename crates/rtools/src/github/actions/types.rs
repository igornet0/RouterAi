//! GitHub Actions payloads and the stable `--json` shapes.
//!
//! Raw API models (`GhWorkflow`, `GhWorkflowRun`, `GhJob`, `GhStep`, …)
//! tolerate unknown fields and nullable GitHub fields. The `Actions*Json`
//! report types are the stable machine-readable contract.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::github::error::GitHubError;
use crate::github::types::GhUser;

// ---------------------------------------------------------------------------
// Raw API models
// ---------------------------------------------------------------------------

/// Workflow object (`GET /repos/{o}/{r}/actions/workflows/{id}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhWorkflow {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub name: String,
    /// Path relative to the repository root, e.g. `.github/workflows/ci.yml`.
    #[serde(default)]
    pub path: String,
    /// `active` | `disabled_manually` | `disabled_inactivity` | `deleted` | …
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub badge_url: Option<String>,
}

/// Response envelope of `GET /repos/{o}/{r}/actions/workflows`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhWorkflowsResponse {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub workflows: Vec<GhWorkflow>,
}

/// Minimal commit object embedded in a workflow run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GhActionsCommit {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub head_commit: Option<Value>,
}

/// Pull request reference embedded in a workflow run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GhActionsPrRef {
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default)]
    pub head: Option<GhActionsPrBranch>,
    #[serde(default)]
    pub base: Option<GhActionsPrBranch>,
}

/// Branch reference embedded in a workflow run's PR object.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GhActionsPrBranch {
    #[serde(default)]
    pub r#ref: String,
    #[serde(default)]
    pub sha: String,
}

/// Workflow run (`GET /repos/{o}/{r}/actions/runs/{id}`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GhWorkflowRun {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub display_title: Option<String>,
    #[serde(default)]
    pub workflow_id: Option<u64>,
    #[serde(default)]
    pub run_number: Option<u64>,
    #[serde(default)]
    pub run_attempt: Option<u64>,
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub head_branch: Option<String>,
    #[serde(default)]
    pub head_sha: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub actor: Option<GhUser>,
    #[serde(default)]
    pub triggering_actor: Option<GhUser>,
    #[serde(default)]
    pub run_started_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub jobs_url: Option<String>,
    #[serde(default)]
    pub logs_url: Option<String>,
    #[serde(default)]
    pub rerun_url: Option<String>,
    #[serde(default)]
    pub cancel_url: Option<String>,
    #[serde(default)]
    pub previous_attempt_url: Option<String>,
    #[serde(default)]
    pub head_commit: Option<GhActionsCommit>,
    #[serde(default)]
    pub pull_requests: Vec<GhActionsPrRef>,
}

/// Response envelope of `GET /repos/{o}/{r}/actions/runs`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GhWorkflowRunsResponse {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub workflow_runs: Vec<GhWorkflowRun>,
}

/// Step of a job (`jobs[].steps[]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhStep {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
}

/// Job of a workflow run (`GET /repos/{o}/{r}/actions/jobs/{id}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhJob {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub run_id: Option<u64>,
    #[serde(default)]
    pub run_attempt: Option<u64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub completed_at: Option<String>,
    #[serde(default)]
    pub runner_name: Option<String>,
    #[serde(default)]
    pub runner_group_name: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub steps: Vec<GhStep>,
}

/// Response envelope of `GET /repos/{o}/{r}/actions/runs/{id}/jobs`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhJobsResponse {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub jobs: Vec<GhJob>,
}

/// Secret metadata (`GET /repos/{o}/{r}/actions/secrets`).
///
/// GitHub never returns secret values, only names and timestamps.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhSecret {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Response envelope of `GET /repos/{o}/{r}/actions/secrets`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhSecretsResponse {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub secrets: Vec<GhSecret>,
}

/// Public key used to seal secrets (`GET /repos/{o}/{r}/actions/secrets/public-key`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPublicKey {
    #[serde(default)]
    pub key_id: String,
    /// Base64-encoded RSA public key (libsodium `crypto_box` format).
    #[serde(default)]
    pub key: String,
}

/// Variable (`GET /repos/{o}/{r}/actions/variables`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhVariable {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Response envelope of `GET /repos/{o}/{r}/actions/variables`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhVariablesResponse {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub variables: Vec<GhVariable>,
}

/// Raw workflow file parsed from the repository (for `workflow_dispatch`
/// inputs). Only the pieces needed for dispatch validation are modelled.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhWorkflowFile {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub on: Option<Value>,
}

// ---------------------------------------------------------------------------
// Stable JSON shapes
// ---------------------------------------------------------------------------

/// Stable JSON shape for a workflow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsWorkflowJson {
    pub id: u64,
    pub name: String,
    /// Repository-relative path (`.github/workflows/ci.yml`).
    pub path: String,
    /// File name (basename) — accepted by every `--workflow` argument.
    pub file: String,
    /// Raw GitHub state: `active` | `disabled_manually` | `disabled_inactivity` | `deleted`.
    pub state: String,
    /// Effective state: `active` | `disabled` | `deleted`.
    pub enabled: bool,
    /// Trigger events, e.g. `["push", "pull_request"]`.
    pub events: Vec<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// Last activity timestamp (derived from runs, when available).
    pub last_run_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<u64>,
    pub url: String,
}

/// `workflows` / `workflow list` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsWorkflowsJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<ActionsWorkflowJson>,
}

/// `workflow view` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsWorkflowDetailJson {
    pub repository: String,
    pub workflow: ActionsWorkflowJson,
}

/// `workflow enable` / `workflow disable` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsWorkflowStateJson {
    pub repository: String,
    pub action: String,
    pub workflow: ActionsWorkflowJson,
    pub message: Option<String>,
}

/// Stable JSON shape for a workflow run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsRunJson {
    pub id: u64,
    pub run_number: Option<u64>,
    pub run_attempt: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_path: Option<String>,
    pub title: String,
    pub event: String,
    /// Raw GitHub status: `queued` | `in_progress` | `completed` | `waiting` |
    /// `requested` | `pending` | `action_required` | `startup_failure`.
    pub status: String,
    /// Raw GitHub conclusion when completed.
    pub conclusion: Option<String>,
    /// Normalized display state (see [`super::normalize_run_state`]).
    pub state: String,
    pub head_branch: Option<String>,
    pub head_sha: Option<String>,
    pub actor: Option<String>,
    pub triggering_actor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<u64>,
    pub started_at: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub duration_seconds: Option<u64>,
    pub url: String,
    /// Set only when the caller asked for a single page (`--page`) and the
    /// server advertised a following page: the page number to request next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

/// `runs` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsRunsJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<ActionsRunJson>,
}

/// `run view` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsRunDetailJson {
    pub repository: String,
    pub run: ActionsRunJson,
    pub jobs: Vec<ActionsJobJson>,
}

/// Stable JSON shape for a job step.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsStepJson {
    pub number: Option<u64>,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub state: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub duration_seconds: Option<u64>,
}

/// Stable JSON shape for a job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsJobJson {
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_attempt: Option<u64>,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub state: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub duration_seconds: Option<u64>,
    pub runner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner_group: Option<String>,
    pub labels: Vec<String>,
    pub steps: Vec<ActionsStepJson>,
    /// Web URL of the job (for the detailed log).
    pub url: String,
    /// Raw log download URL (expires after ~1 minute; not persisted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs_url: Option<String>,
}

/// `jobs` / `job view` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsJobsJson {
    pub repository: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<u64>,
    pub count: usize,
    pub items: Vec<ActionsJobJson>,
}

/// `job logs` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsJobLogsJson {
    pub repository: String,
    pub job_id: u64,
    pub job_name: String,
    pub job_state: String,
    /// Whether the raw log archive was available (404/410 → `false`).
    pub available: bool,
    /// `true` when GitHub returned an expired/not-found archive (`404`/`410`).
    pub expired: bool,
    pub saved_to: Option<String>,
    /// Number of lines in the full log.
    pub total_lines: usize,
    /// First line of the returned slice (1-based; 0 when empty).
    pub line_start: usize,
    /// Last line of the returned slice (1-based; 0 when empty).
    pub line_end: usize,
    /// Byte offset of the returned slice in the full log.
    pub byte_start: usize,
    pub truncated: bool,
    pub max_bytes: u64,
    /// Search term used for `--grep` (if any).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grep: Option<String>,
    /// Number of lines matching `--grep` in the full log.
    pub matches: usize,
    /// The returned (possibly filtered/paged) log text.
    pub content: String,
}

/// `run rerun` / `run rerun-failed` / `run cancel` / `run delete` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsRunActionJson {
    pub repository: String,
    pub run_id: u64,
    /// `rerun` | `rerun_failed` | `cancel` | `delete`.
    pub action: String,
    /// `true` only when GitHub accepted the operation (2xx).
    pub ok: bool,
    /// Resulting status reported by GitHub for rerun/cancel, when known.
    pub status: Option<String>,
    /// New attempt number reported by GitHub for rerun, when known.
    pub run_attempt: Option<u64>,
    pub message: Option<String>,
}

/// `run trigger` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsDispatchJson {
    pub repository: String,
    pub workflow_id: u64,
    pub workflow_name: String,
    pub workflow_path: String,
    pub ref_name: String,
    /// Whether the ref resolved to an existing branch or tag.
    pub ref_exists: bool,
    /// `true` when GitHub accepted the dispatch (204).
    pub dispatched: bool,
    /// Workflow inputs sent to GitHub.
    pub inputs: serde_json::Map<String, Value>,
    pub message: Option<String>,
}

/// Stable JSON shape for a secret. Values are never present.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsSecretJson {
    pub name: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// `secrets list` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsSecretsJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<ActionsSecretJson>,
}

/// `secrets set` / `secrets delete` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsSecretActionJson {
    pub repository: String,
    /// `set` | `deleted` | `unchanged`.
    pub action: String,
    pub name: String,
    pub ok: bool,
    /// Whether the value changed (never the value itself).
    pub updated: bool,
    pub message: Option<String>,
}

/// Stable JSON shape for a variable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsVariableJson {
    pub name: String,
    pub value: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

/// `variables list` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsVariablesJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<ActionsVariableJson>,
}

/// `variables set` / `variables delete` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsVariableActionJson {
    pub repository: String,
    /// `created` | `updated` | `unchanged` | `deleted`.
    pub action: String,
    pub name: String,
    pub value: Option<String>,
    pub ok: bool,
    pub message: Option<String>,
}

/// `diagnose` JSON payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsDiagnosisJson {
    pub repository: String,
    pub run: ActionsRunJson,
    pub jobs: Vec<ActionsDiagnosisJobJson>,
    /// Whether any job log was available for analysis.
    pub logs_available: bool,
    pub problems: Vec<ActionsProblemJson>,
    pub suggested_files: Vec<String>,
    pub diagnosis: String,
    pub summary: String,
}

/// Per-job summary in a diagnosis report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionsDiagnosisJobJson {
    pub id: u64,
    pub name: String,
    pub conclusion: Option<String>,
    pub state: String,
    pub log_available: bool,
    pub failed_steps: Vec<String>,
}

/// One grouped problem detected in a run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionsProblemJson {
    /// `compile` | `test` | `lint` | `runtime` | `dependency` | `cancelled` |
    /// `permissions` | `unknown`.
    pub category: String,
    pub severity: String,
    pub title: String,
    pub message: String,
    pub count: usize,
    pub job: String,
    pub step: Option<String>,
    pub file: Option<String>,
    pub line: Option<u64>,
}

// ---------------------------------------------------------------------------
// Enums & parsers
// ---------------------------------------------------------------------------

/// `--status` filter for `actions runs`.
///
/// Accepts every GitHub Actions run status (`queued`, `in_progress`,
/// `completed`, `waiting`, `requested`, `pending`, `action_required`,
/// `startup_failure`) as well as the common conclusions (`success`,
/// `failure`, `cancelled`, `skipped`, `timed_out`, `neutral`, `stale`).
/// `failure` also matches `timed_out`, `startup_failure` and `action_required`
/// — the same grouping GitHub's UI uses for "failed" runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RunStatusFilter {
    /// A status value (`queued`, `in_progress`, `completed`, `waiting`,
    /// `requested`, `pending`, `action_required`, `startup_failure`).
    Status(String),
    /// A conclusion (`success`, `failure`, `cancelled`, `skipped`,
    /// `timed_out`, `neutral`, `stale`, `startup_failure`, `action_required`).
    Conclusion(String),
    /// `failure` — matches all failure-like conclusions.
    Failure,
    /// `all` — no filter.
    #[default]
    All,
}

impl RunStatusFilter {
    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        let v = s.trim().to_ascii_lowercase();
        if v.is_empty() || v == "all" {
            return Ok(Self::All);
        }
        match v.as_str() {
            "queued" | "in_progress" | "waiting" | "requested" | "pending" => {
                Ok(Self::Status(v))
            }
            "completed" => Ok(Self::Status(v)),
            "success" | "skipped" | "neutral" | "stale" => Ok(Self::Conclusion(v)),
            "failure" | "failed" | "error" | "timed_out" | "timeout" | "startup_failure"
            | "action_required" => Ok(Self::Failure),
            "cancelled" | "canceled" => Ok(Self::Conclusion("cancelled".into())),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "invalid --status {other:?}; expected one of queued, in_progress, completed, waiting, requested, pending, success, failure, cancelled, skipped, timed_out, neutral, stale, startup_failure, action_required, all"
                ),
            }),
        }
    }

    /// Server-side `status=` query parameter (GitHub only accepts the run
    /// status values there). `None` = do not send.
    pub fn api_status(&self) -> Option<&'static str> {
        match self {
            Self::Status(s) => match s.as_str() {
                "queued" => Some("queued"),
                "in_progress" => Some("in_progress"),
                "completed" => Some("completed"),
                "waiting" => Some("waiting"),
                "requested" => Some("requested"),
                "pending" => Some("pending"),
                _ => None,
            },
            Self::Conclusion(_) | Self::Failure | Self::All => None,
        }
    }

    /// Whether a run matches the filter (client-side check).
    pub fn matches(&self, status: &str, conclusion: Option<&str>) -> bool {
        let status = status.trim().to_ascii_lowercase();
        let conclusion = conclusion.map(|c| c.trim().to_ascii_lowercase());
        match self {
            Self::All => true,
            Self::Status(s) => status == *s,
            Self::Failure => matches!(
                conclusion.as_deref(),
                Some("failure" | "timed_out" | "startup_failure" | "action_required" | "error")
            ),
            Self::Conclusion(c) => {
                conclusion.as_deref() == Some(c.as_str()) && status == "completed"
            }
        }
    }
}

/// `--direction` for `actions runs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "asc" => Ok(Self::Asc),
            "desc" => Ok(Self::Desc),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --direction {other:?}; expected asc or desc"),
            }),
        }
    }

    pub fn as_api_str(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }
}

/// `--created` filter for `actions runs`.
///
/// Accepts a date (`YYYY-MM-DD`), an ISO-8601 timestamp, or a relative
/// duration (`24h`, `7d`, `2w`, `30m`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatedFilter {
    /// Only runs created at or after this UTC timestamp.
    Since(String),
    /// Only runs created at or before this UTC timestamp.
    Until(String),
}

impl CreatedFilter {
    pub fn parse(s: &str, now: chrono::DateTime<chrono::Utc>) -> Result<Self, GitHubError> {
        let raw = s.trim();
        if raw.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "--created requires a value (YYYY-MM-DD, ISO-8601 timestamp or relative duration like 24h/7d)".into(),
            });
        }
        // Relative duration: `30m`, `12h`, `7d`, `2w`.
        let lower = raw.to_ascii_lowercase();
        if let Some(num) = lower.strip_suffix('m') {
            if let Ok(n) = num.parse::<i64>() {
                return Ok(Self::Since(
                    (now - chrono::Duration::minutes(n)).to_rfc3339(),
                ));
            }
        }
        if let Some(num) = lower.strip_suffix('h') {
            if let Ok(n) = num.parse::<i64>() {
                return Ok(Self::Since((now - chrono::Duration::hours(n)).to_rfc3339()));
            }
        }
        if let Some(num) = lower.strip_suffix('d') {
            if let Ok(n) = num.parse::<i64>() {
                return Ok(Self::Since((now - chrono::Duration::days(n)).to_rfc3339()));
            }
        }
        if let Some(num) = lower.strip_suffix('w') {
            if let Ok(n) = num.parse::<i64>() {
                return Ok(Self::Since((now - chrono::Duration::weeks(n)).to_rfc3339()));
            }
        }
        // Full RFC 3339 timestamp.
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
            return Ok(Self::Since(dt.with_timezone(&chrono::Utc).to_rfc3339()));
        }
        // Date only (`YYYY-MM-DD`) — inclusive day window.
        if let Ok(date) = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
            let start = date.and_hms_opt(0, 0, 0).unwrap().and_utc();
            return Ok(Self::Since(start.to_rfc3339()));
        }
        Err(GitHubError::Validation {
            status: 0,
            message: format!(
                "invalid --created {raw:?}; expected YYYY-MM-DD, an ISO-8601 timestamp, or a relative duration like 24h/7d/2w"
            ),
        })
    }

    pub fn matches(&self, created_at: Option<&str>) -> bool {
        let Some(created) = created_at.and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        else {
            return true;
        };
        let created = created.with_timezone(&chrono::Utc);
        let bound = match self {
            Self::Since(t) | Self::Until(t) => chrono::DateTime::parse_from_rfc3339(t)
                .ok()
                .map(|d| d.with_timezone(&chrono::Utc)),
        };
        match (self, bound) {
            (Self::Since(_), Some(b)) => created >= b,
            (Self::Until(_), Some(b)) => created <= b,
            _ => true,
        }
    }
}

/// `--sort` for `actions runs` (client-side; GitHub returns newest first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunSort {
    Created,
    Updated,
    Number,
}

impl RunSort {
    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "created" => Ok(Self::Created),
            "updated" => Ok(Self::Updated),
            "number" => Ok(Self::Number),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --sort {other:?}; expected created, updated or number"),
            }),
        }
    }
}

/// Options for `actions runs`.
#[derive(Debug, Clone, Default)]
pub struct RunListOptions {
    /// Workflow reference (file name, path, numeric ID or workflow name).
    pub workflow: Option<String>,
    pub branch: Option<String>,
    pub event: Option<String>,
    pub actor: Option<String>,
    pub status: RunStatusFilter,
    /// Client-side created-at filter (`--created`).
    pub created: Option<CreatedFilter>,
    /// `--limit` (0 = all; default 20).
    pub limit: usize,
    /// Explicit `--page` (1-based): one page of `limit` runs, no full scan.
    pub page: Option<u32>,
    /// Client-side sort key (`--sort`).
    pub sort: Option<RunSort>,
    /// Sort direction (default `desc`).
    pub direction: Option<SortDirection>,
}

/// Parse `--workflow` references: `ci.yml`, `.github/workflows/ci.yml`, a
/// numeric ID, or a workflow name. Matching is case-insensitive on the file
/// name/path and exact on the numeric ID.
pub fn workflow_matches(w: &GhWorkflow, reference: &str) -> bool {
    let r = reference.trim();
    if r.is_empty() {
        return false;
    }
    if let Ok(id) = r.parse::<u64>() {
        return w.id == id;
    }
    let lower = r.to_ascii_lowercase();
    let path = w.path.to_ascii_lowercase();
    let file = path.rsplit('/').next().unwrap_or(&path);
    file == lower
        || path == lower
        || path.trim_end_matches(".yml") == lower.trim_end_matches(".yml")
        || w.name.eq_ignore_ascii_case(r)
}
