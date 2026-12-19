//! CI checks for a pull request's head commit.
//!
//! Combines the two GitHub CI surfaces:
//!   * **check runs** — `GET /repos/{o}/{r}/commits/{ref}/check-runs`
//!     (GitHub Actions, GitHub Apps; `status` + `conclusion`);
//!   * **commit statuses** — `GET /repos/{o}/{r}/commits/{ref}/status`
//!     (legacy status API; `context` + `state`).

use chrono::{DateTime, Utc};

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{
    GhCheckRun, GhCheckRunsResponse, GhCombinedStatus, GhCommitStatus, PrCheckJson, PrChecksJson,
};
use super::PullRequestService;

/// Normalize the display state of a check run or commit status.
///
/// * check run: `status` drives `queued` / `in_progress` / `completed`;
///   when `completed`, `conclusion` becomes the state (`success`, `failure`,
///   `cancelled`, `skipped`, `timed_out`, `action_required`, `neutral`,
///   `stale`). A completed check with no conclusion stays `completed`.
/// * commit status: `state` is already `success` / `failure` / `error` /
///   `pending`.
pub fn normalize_check_state(status: &str, conclusion: Option<&str>) -> String {
    let status = status.trim().to_ascii_lowercase();
    match status.as_str() {
        "completed" => match conclusion.map(|c| c.trim().to_ascii_lowercase()) {
            Some(c) if !c.is_empty() => c,
            _ => "completed".to_string(),
        },
        "queued" | "waiting" | "requested" | "pending" => "queued".to_string(),
        "in_progress" => "in_progress".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "unknown".to_string(),
    }
}

/// Normalize a commit status `state` (`success|failure|error|pending`).
pub fn normalize_status_state(state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "success" | "failure" | "error" => state.trim().to_ascii_lowercase(),
        "pending" => "pending".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "pending".to_string(),
    }
}

/// Whether a normalized state is a failure-like verdict.
pub fn is_failure(state: &str) -> bool {
    matches!(
        state,
        "failure" | "error" | "timed_out" | "cancelled" | "action_required" | "startup_failure"
    )
}

/// Whether a normalized state is still running / waiting.
pub fn is_pending(state: &str) -> bool {
    matches!(
        state,
        "queued" | "in_progress" | "pending" | "waiting" | "requested"
    )
}

/// Parse an ISO-8601 timestamp into UTC.
fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim())
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// Duration between two ISO-8601 timestamps in whole seconds (non-negative).
pub fn duration_seconds(start: &str, end: &str) -> Option<u64> {
    let a = parse_time(start)?;
    let b = parse_time(end)?;
    let secs = (b - a).num_seconds();
    if secs < 0 {
        Some(0)
    } else {
        Some(secs as u64)
    }
}

/// Compute the overall verdict from all entries.
///
/// * `none` when there are no entries;
/// * `failure` when any entry is a failure;
/// * `pending` when any entry is queued / in progress / pending;
/// * `success` when all entries ended successfully (or were skipped/neutral);
/// * `mixed` otherwise.
pub fn overall_state(states: &[String]) -> String {
    if states.is_empty() {
        return "none".to_string();
    }
    if states.iter().any(|s| is_failure(s)) {
        return "failure".to_string();
    }
    if states.iter().any(|s| is_pending(s)) {
        return "pending".to_string();
    }
    if states
        .iter()
        .all(|s| matches!(s.as_str(), "success" | "skipped" | "neutral"))
    {
        return "success".to_string();
    }
    "mixed".to_string()
}

fn check_run_to_json(r: &GhCheckRun) -> PrCheckJson {
    let conclusion = r
        .conclusion
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string);
    let normalized = normalize_check_state(&r.status, conclusion.as_deref());
    let duration = match (r.started_at.as_deref(), r.completed_at.as_deref()) {
        (Some(start), Some(end)) => duration_seconds(start, end),
        _ => None,
    };
    PrCheckJson {
        kind: "check_run".to_string(),
        name: r.name.clone(),
        state: if r.status.is_empty() {
            normalized.clone()
        } else {
            r.status.clone()
        },
        conclusion,
        normalized_state: normalized,
        started_at: r.started_at.clone(),
        completed_at: r.completed_at.clone(),
        duration_seconds: duration,
        details_url: r.details_url.clone().or_else(|| r.html_url.clone()),
        description: None,
    }
}

fn commit_status_to_json(s: &GhCommitStatus) -> PrCheckJson {
    let normalized = normalize_status_state(&s.state);
    let duration = match (s.created_at.as_deref(), s.updated_at.as_deref()) {
        (Some(start), Some(end)) => duration_seconds(start, end),
        _ => None,
    };
    PrCheckJson {
        kind: "status".to_string(),
        name: s.context.clone(),
        state: if s.state.is_empty() {
            normalized.clone()
        } else {
            s.state.clone()
        },
        conclusion: None,
        normalized_state: normalized,
        started_at: s.created_at.clone(),
        completed_at: s.updated_at.clone(),
        duration_seconds: duration,
        details_url: s.target_url.clone(),
        description: s.description.clone(),
    }
}

impl PullRequestService {
    /// Direct check lookup for a commit ref (useful outside PRs too).
    pub async fn checks_for_ref(
        &self,
        repo: &GitHubRepository,
        number: u64,
        head_sha: &str,
    ) -> Result<PrChecksJson, GitHubError> {
        let sha = head_sha.trim();
        if sha.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "cannot fetch checks: pull request has no head commit".into(),
            });
        }
        let runs_path = self.repo_path(repo, &format!("/commits/{sha}/check-runs"));
        let query = vec![("per_page".to_string(), "100".to_string())];
        // Follow pagination (`Link: rel="next"`) and propagate API errors:
        // a failed check lookup must not be reported as "no checks".
        let check_runs: Vec<GhCheckRun> = self
            .client
            .get_paginated_objects::<GhCheckRunsResponse, GhCheckRun>(
                &runs_path,
                &query,
                None,
                |p| p.check_runs,
            )
            .await?;
        let status_path = self.repo_path(repo, &format!("/commits/{sha}/status"));
        // The combined-status endpoint returns 404 for repositories with no
        // commit statuses at all (e.g. small/private repos without statuses
        // enabled); that is not an error — there are simply no statuses. Any
        // other failure (403, 5xx, network, bad JSON) is propagated.
        let combined: GhCombinedStatus = match self.client.get_json(&status_path, &[]).await {
            Ok(c) => c,
            Err(GitHubError::NotFound { .. }) => GhCombinedStatus::default(),
            Err(e) => return Err(e),
        };

        let check_runs: Vec<PrCheckJson> = check_runs.iter().map(check_run_to_json).collect();
        let statuses: Vec<PrCheckJson> = combined
            .statuses
            .iter()
            .map(commit_status_to_json)
            .collect();
        let mut states: Vec<String> = check_runs
            .iter()
            .chain(statuses.iter())
            .map(|c| c.normalized_state.clone())
            .collect();
        // If GitHub reported a combined state but no individual statuses
        // (e.g. mocked responses), fall back to it.
        if statuses.is_empty() && !combined.state.is_empty() && !states.is_empty() {
            states.push(normalize_status_state(&combined.state));
        }
        Ok(PrChecksJson {
            repository: repo.full_name(),
            pull_request: number,
            head_sha: sha.to_string(),
            overall_state: overall_state(&states),
            total: check_runs.len() + statuses.len(),
            check_runs,
            statuses,
        })
    }

    /// Fetch check runs and commit statuses for a pull request's head commit
    /// (`pr checks` / `pr status`).
    pub async fn checks(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<PrChecksJson, GitHubError> {
        Self::validate_number(number)?;
        let pr = self.view_payload(repo, number).await?;
        let sha = pr.head.as_ref().map(|h| h.sha.clone()).unwrap_or_default();
        self.checks_for_ref(repo, number, &sha).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_check_run_states() {
        assert_eq!(normalize_check_state("queued", None), "queued");
        assert_eq!(normalize_check_state("in_progress", None), "in_progress");
        assert_eq!(
            normalize_check_state("completed", Some("success")),
            "success"
        );
        assert_eq!(
            normalize_check_state("completed", Some("failure")),
            "failure"
        );
        assert_eq!(
            normalize_check_state("completed", Some("cancelled")),
            "cancelled"
        );
        assert_eq!(
            normalize_check_state("completed", Some("skipped")),
            "skipped"
        );
        assert_eq!(
            normalize_check_state("completed", Some("timed_out")),
            "timed_out"
        );
        assert_eq!(normalize_check_state("completed", None), "completed");
        assert_eq!(normalize_check_state("waiting", None), "queued");
    }

    #[test]
    fn normalizes_commit_status_states() {
        assert_eq!(normalize_status_state("PENDING"), "pending");
        assert_eq!(normalize_status_state("success"), "success");
        assert_eq!(normalize_status_state("failure"), "failure");
        assert_eq!(normalize_status_state("error"), "error");
    }

    #[test]
    fn overall_state_precedence() {
        assert_eq!(overall_state(&[]), "none");
        let s = |x: &str| x.to_string();
        assert_eq!(overall_state(&[s("success"), s("skipped")]), "success");
        assert_eq!(overall_state(&[s("success"), s("in_progress")]), "pending");
        assert_eq!(overall_state(&[s("in_progress"), s("failure")]), "failure");
        assert_eq!(overall_state(&[s("success"), s("cancelled")]), "failure");
        assert_eq!(overall_state(&[s("neutral"), s("weird")]), "mixed");
    }

    #[test]
    fn duration_between_timestamps() {
        assert_eq!(
            duration_seconds("2026-01-01T00:00:00Z", "2026-01-01T00:01:05Z"),
            Some(65)
        );
        assert_eq!(duration_seconds("garbage", "2026-01-01T00:00:00Z"), None);
        // Negative intervals clamp to zero.
        assert_eq!(
            duration_seconds("2026-01-01T00:02:00Z", "2026-01-01T00:00:00Z"),
            Some(0)
        );
    }

    #[test]
    fn maps_check_run_and_status_fields() {
        let run = GhCheckRun {
            id: Some(1),
            name: "ci / build".into(),
            status: "completed".into(),
            conclusion: Some("success".into()),
            started_at: Some("2026-01-01T00:00:00Z".into()),
            completed_at: Some("2026-01-01T00:00:30Z".into()),
            html_url: Some("https://github.com/acme/widgets/runs/1".into()),
            details_url: None,
            app: None,
        };
        let j = check_run_to_json(&run);
        assert_eq!(j.kind, "check_run");
        assert_eq!(j.name, "ci / build");
        assert_eq!(j.state, "completed");
        assert_eq!(j.conclusion.as_deref(), Some("success"));
        assert_eq!(j.normalized_state, "success");
        assert_eq!(j.duration_seconds, Some(30));
        assert_eq!(
            j.details_url.as_deref(),
            Some("https://github.com/acme/widgets/runs/1")
        );

        let status = GhCommitStatus {
            context: "ci/lint".into(),
            state: "pending".into(),
            description: Some("running".into()),
            target_url: Some("https://ci.example/1".into()),
            created_at: None,
            updated_at: None,
        };
        let s = commit_status_to_json(&status);
        assert_eq!(s.kind, "status");
        assert_eq!(s.name, "ci/lint");
        assert_eq!(s.state, "pending");
        assert_eq!(s.normalized_state, "pending");
        assert_eq!(s.description.as_deref(), Some("running"));
        assert!(s.duration_seconds.is_none());
    }
}
