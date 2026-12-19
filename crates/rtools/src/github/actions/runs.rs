//! Workflow run listing, inspection and lifecycle control.
//!
//! * `GET /repos/{o}/{r}/actions/runs` — list (filters: workflow, branch,
//!   event, actor, status, created);
//! * `GET /repos/{o}/{r}/actions/runs/{id}` — view one run;
//! * `POST /repos/{o}/{r}/actions/runs/{id}/rerun` — rerun all jobs;
//! * `POST /repos/{o}/{r}/actions/runs/{id}/rerun-failed-jobs` — rerun failed;
//! * `POST /repos/{o}/{r}/actions/runs/{id}/cancel` — cancel;
//! * `DELETE /repos/{o}/{r}/actions/runs/{id}` — delete.
//!
//! Mutation methods only report success when GitHub actually accepted the
//! request (2xx). A `409` (e.g. rerun of an in-progress run, or cancel of a
//! completed run) maps to [`GitHubError::Conflict`] and never reports `ok`.

use reqwest::Method;

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{
    ActionsRunActionJson, ActionsRunDetailJson, ActionsRunJson, ActionsRunsJson, CreatedFilter,
    GhWorkflowRun, GhWorkflowRunsResponse, RunListOptions, RunSort, RunStatusFilter,
};
use super::{duration_between, normalize_run_state, ActionsService};

fn run_to_json(r: &GhWorkflowRun) -> ActionsRunJson {
    let state = normalize_run_state(&r.status, r.conclusion.as_deref());
    let started = r.run_started_at.clone().or_else(|| r.created_at.clone());
    let duration = duration_between(started.as_deref(), r.updated_at.as_deref());
    ActionsRunJson {
        id: r.id,
        run_number: r.run_number,
        run_attempt: r.run_attempt,
        workflow_id: r.workflow_id,
        workflow_name: r.workflow_name.clone().or_else(|| r.name.clone()),
        workflow_path: r.path.clone(),
        title: r
            .display_title
            .clone()
            .or_else(|| r.head_commit.as_ref().and_then(|c| c.message.clone()))
            .or_else(|| r.name.clone())
            .unwrap_or_default(),
        event: r.event.clone().unwrap_or_default(),
        status: r.status.clone(),
        conclusion: r.conclusion.clone(),
        state,
        head_branch: r.head_branch.clone(),
        head_sha: r.head_sha.clone(),
        actor: r
            .actor
            .as_ref()
            .map(|u| u.login.clone())
            .or_else(|| r.triggering_actor.as_ref().map(|u| u.login.clone())),
        triggering_actor: r.triggering_actor.as_ref().map(|u| u.login.clone()),
        pr_number: r.pull_requests.first().and_then(|p| p.number),
        started_at: started,
        created_at: r.created_at.clone(),
        updated_at: r.updated_at.clone(),
        duration_seconds: duration,
        url: r.html_url.clone().unwrap_or_default(),
        next_page: None,
    }
}

impl ActionsService {
    /// List workflow runs with filters.
    ///
    /// Server-side filters: `workflow` (resolved to `workflow_id`), `branch`,
    /// `event`, `actor`, and the run-status part of `--status`. Client-side
    /// filters: conclusion matching (`--status failure|success|...`),
    /// `--created`, sorting and `--limit`.
    pub async fn list_runs(
        &self,
        repo: &GitHubRepository,
        options: &RunListOptions,
    ) -> Result<Vec<ActionsRunJson>, GitHubError> {
        let mut path = self.repo_path(repo, "/actions/runs");
        let mut workflow_id: Option<u64> = None;
        if let Some(wf) = options
            .workflow
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            // `workflow` can be a file name, path, numeric ID or workflow name.
            let resolved = self.resolve_workflow(repo, wf).await?;
            workflow_id = Some(resolved.id);
            path = self.repo_path(repo, &format!("/actions/workflows/{}/runs", resolved.id));
        }
        let mut query: Vec<(String, String)> = Vec::new();
        if let Some(branch) = options
            .branch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("branch".into(), branch.to_string()));
        }
        if let Some(event) = options
            .event
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("event".into(), event.to_string()));
        }
        if let Some(actor) = options
            .actor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("actor".into(), actor.to_string()));
        }
        if let Some(status) = options.status.api_status() {
            query.push(("status".into(), status.to_string()));
        }
        if let Some(direction) = options.direction {
            query.push(("direction".into(), direction.as_api_str().to_string()));
        }

        let page_mode = options.page.is_some();
        let mut next_page: Option<u32> = None;
        let raw: Vec<GhWorkflowRun> = if let Some(page) = options.page {
            let per_page = if options.limit == 0 {
                100
            } else {
                options.limit.clamp(1, 100)
            };
            let mut q = query.clone();
            q.push(("per_page".into(), per_page.to_string()));
            q.push(("page".into(), page.to_string()));
            // The runs endpoint returns an envelope (`{ "total_count": N,
            // "workflow_runs": [...] }`), not a bare array, so decode it with
            // the envelope-aware helper and remember the next page link.
            let (items, next) = self
                .client
                .get_paginated_objects_page::<GhWorkflowRunsResponse, GhWorkflowRun>(
                    &path,
                    &q,
                    Some(per_page),
                    |p| p.workflow_runs,
                )
                .await?;
            next_page = next;
            items
        } else {
            // Always paginate fully when client-side filters are active so
            // `--limit` counts matching runs, not raw ones.
            let client_filtered = !matches!(options.status, RunStatusFilter::All)
                || options.created.is_some()
                || options.sort.is_some()
                || options.limit == 0;
            if client_filtered {
                self.client
                    .get_paginated_objects::<GhWorkflowRunsResponse, GhWorkflowRun>(
                        &path,
                        &query,
                        None,
                        |p| p.workflow_runs,
                    )
                    .await?
            } else {
                let per_page = options.limit.clamp(1, 100);
                query.push(("per_page".into(), per_page.to_string()));
                self.client
                    .get_paginated_objects::<GhWorkflowRunsResponse, GhWorkflowRun>(
                        &path,
                        &query,
                        Some(options.limit),
                        |p| p.workflow_runs,
                    )
                    .await?
            }
        };

        let mut runs: Vec<GhWorkflowRun> = raw
            .into_iter()
            .filter(|r| match workflow_id {
                // Some servers ignore the workflow-scoped path; never return
                // runs from other workflows.
                Some(id) => r.workflow_id.is_none_or(|wid| wid == id),
                None => true,
            })
            .filter(|r| options.status.matches(&r.status, r.conclusion.as_deref()))
            .filter(|r| {
                options
                    .created
                    .as_ref()
                    .is_none_or(|f| f.matches(r.created_at.as_deref()))
            })
            .collect();

        if let Some(sort) = options.sort {
            let dir = options
                .direction
                .unwrap_or(super::types::SortDirection::Desc);
            runs.sort_by(|a, b| {
                let ord = match sort {
                    RunSort::Created => a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)),
                    RunSort::Updated => a.updated_at.cmp(&b.updated_at).then(a.id.cmp(&b.id)),
                    RunSort::Number => a
                        .run_number
                        .unwrap_or(0)
                        .cmp(&b.run_number.unwrap_or(0))
                        .then(a.id.cmp(&b.id)),
                };
                match dir {
                    super::types::SortDirection::Asc => ord,
                    super::types::SortDirection::Desc => ord.reverse(),
                }
            });
        }
        if !page_mode && options.limit > 0 {
            runs.truncate(options.limit);
        }
        let mut out: Vec<ActionsRunJson> = runs.iter().map(run_to_json).collect();
        // Pagination hint for `--page`: when the server advertises a next
        // page, keep the runs of this page and report the next page number on
        // each item (the CLI prints it as a hint). When there is no next page
        // the hint stays `None`.
        if page_mode {
            for item in &mut out {
                item.next_page = next_page;
            }
        }
        Ok(out)
    }

    /// Raw run payload (`GET /actions/runs/{id}`).
    pub(crate) async fn run_payload(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<GhWorkflowRun, GitHubError> {
        Self::validate_run_id(run_id)?;
        let path = self.repo_path(repo, &format!("/actions/runs/{run_id}"));
        self.client.get_json(&path, &[]).await
    }

    /// View a single run with its jobs.
    pub async fn view_run(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsRunDetailJson, GitHubError> {
        let run = self.run_payload(repo, run_id).await?;
        let jobs = self.list_jobs(repo, run_id).await?;
        Ok(ActionsRunDetailJson {
            repository: repo.full_name(),
            run: run_to_json(&run),
            jobs,
        })
    }

    /// List runs (convenience wrapper returning the `runs` JSON payload).
    pub async fn runs(
        &self,
        repo: &GitHubRepository,
        options: &RunListOptions,
    ) -> Result<ActionsRunsJson, GitHubError> {
        let items = self.list_runs(repo, options).await?;
        Ok(ActionsRunsJson {
            repository: repo.full_name(),
            count: items.len(),
            items,
        })
    }

    /// Build the `--created` filter from a raw flag value.
    pub fn parse_created(value: &str) -> Result<CreatedFilter, GitHubError> {
        CreatedFilter::parse(value, chrono::Utc::now())
    }

    /// Perform a lifecycle mutation and map its result.
    ///
    /// * `rerun` / `rerun-failed`: `POST .../rerun` / `.../rerun-failed-jobs`
    ///   returns `201` with a run-like body (or `202`).
    /// * `cancel`: `POST .../cancel` returns `202`.
    /// * `delete`: `DELETE /actions/runs/{id}` returns `204`.
    ///
    /// A `409`/`403`/`422` from GitHub is surfaced as an error — the caller
    /// never sees `ok: true` unless GitHub accepted the operation.
    async fn run_action(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
        action: &str,
    ) -> Result<ActionsRunActionJson, GitHubError> {
        Self::validate_run_id(run_id)?;
        let (method, path) = match action {
            "rerun" => (
                Method::POST,
                self.repo_path(repo, &format!("/actions/runs/{run_id}/rerun")),
            ),
            "rerun_failed" => (
                Method::POST,
                self.repo_path(repo, &format!("/actions/runs/{run_id}/rerun-failed-jobs")),
            ),
            "cancel" => (
                Method::POST,
                self.repo_path(repo, &format!("/actions/runs/{run_id}/cancel")),
            ),
            "delete" => (
                Method::DELETE,
                self.repo_path(repo, &format!("/actions/runs/{run_id}")),
            ),
            other => {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!("unknown run action {other:?}"),
                })
            }
        };
        // Read the current run first so the result can report the new state
        // and so callers get a clear 404 before any mutation is attempted.
        let before = self.run_payload(repo, run_id).await?;
        // A rerun of an in-progress / queued run is rejected by GitHub with
        // 409; surface that as a clear conflict without sending a mutation.
        if matches!(action, "rerun" | "rerun_failed") && Self::is_active_run(&before) {
            return Err(GitHubError::Conflict {
                status: 409,
                message: format!(
                    "run {run_id} is still {} — wait for it to complete or cancel it before rerunning",
                    before.status
                ),
            });
        }

        match action {
            "delete" => {
                self.client.send_no_content(method, &path).await?;
                Ok(ActionsRunActionJson {
                    repository: repo.full_name(),
                    run_id,
                    action: "delete".into(),
                    ok: true,
                    status: None,
                    run_attempt: None,
                    message: Some(format!("run {run_id} deleted")),
                })
            }
            "cancel" => {
                let body = self
                    .client
                    .send_json_opt::<GhWorkflowRun>(method, &path)
                    .await?;
                Ok(ActionsRunActionJson {
                    repository: repo.full_name(),
                    run_id,
                    action: "cancel".into(),
                    ok: true,
                    status: body
                        .as_ref()
                        .map(|r| r.status.clone())
                        .filter(|s| !s.is_empty())
                        .or(Some("cancelled".to_string())),
                    run_attempt: body.as_ref().and_then(|r| r.run_attempt),
                    message: Some(format!("cancel requested for run {run_id}")),
                })
            }
            _ => {
                let body = self
                    .client
                    .send_json_opt::<GhWorkflowRun>(method, &path)
                    .await?;
                let msg = if action == "rerun_failed" {
                    format!("rerun of failed jobs requested for run {run_id}")
                } else {
                    format!("rerun requested for run {run_id}")
                };
                Ok(ActionsRunActionJson {
                    repository: repo.full_name(),
                    run_id,
                    action: action.into(),
                    ok: true,
                    status: body
                        .as_ref()
                        .map(|r| r.status.clone())
                        .filter(|s| !s.is_empty())
                        .or(Some("queued".to_string())),
                    run_attempt: body.as_ref().and_then(|r| r.run_attempt),
                    message: Some(msg),
                })
            }
        }
    }

    /// Rerun all jobs of a run (`POST /actions/runs/{id}/rerun`).
    pub async fn rerun(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsRunActionJson, GitHubError> {
        self.run_action(repo, run_id, "rerun").await
    }

    /// Rerun only failed jobs (`POST /actions/runs/{id}/rerun-failed-jobs`).
    pub async fn rerun_failed(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsRunActionJson, GitHubError> {
        self.run_action(repo, run_id, "rerun_failed").await
    }

    /// Cancel an in-progress run (`POST /actions/runs/{id}/cancel`).
    pub async fn cancel(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsRunActionJson, GitHubError> {
        self.run_action(repo, run_id, "cancel").await
    }

    /// Delete a run (`DELETE /actions/runs/{id}`).
    pub async fn delete(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsRunActionJson, GitHubError> {
        self.run_action(repo, run_id, "delete").await
    }

    /// Whether a run is currently in progress / queued (so a rerun must be
    /// rejected before hitting GitHub).
    pub(crate) fn is_active_run(run: &GhWorkflowRun) -> bool {
        matches!(
            run.status.trim().to_ascii_lowercase().as_str(),
            "queued" | "in_progress" | "waiting" | "requested" | "pending"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::actions::types::{GhActionsCommit, GhActionsPrRef};
    use crate::github::types::GhUser;

    fn run_json(id: u64, status: &str, conclusion: Option<&str>, created: &str) -> GhWorkflowRun {
        GhWorkflowRun {
            id,
            run_number: Some(id),
            workflow_id: Some(1),
            workflow_name: Some("CI".into()),
            display_title: Some(format!("Run {id}")),
            event: Some("push".into()),
            status: status.into(),
            conclusion: conclusion.map(str::to_string),
            head_branch: Some("dev".into()),
            head_sha: Some("abc".into()),
            actor: Some(GhUser {
                login: "alice".into(),
                html_url: None,
            }),
            created_at: Some(created.into()),
            updated_at: Some(created.into()),
            html_url: Some(format!("https://github.com/acme/widgets/actions/runs/{id}")),
            head_commit: Some(GhActionsCommit::default()),
            pull_requests: vec![GhActionsPrRef::default()],
            ..Default::default()
        }
    }

    #[test]
    fn run_to_json_normalizes_state_and_duration() {
        let r = run_json(10, "completed", Some("failure"), "2026-01-02T03:04:05Z");
        let j = run_to_json(&r);
        assert_eq!(j.state, "failure");
        assert_eq!(j.duration_seconds, Some(0));
        assert_eq!(j.workflow_name.as_deref(), Some("CI"));
        assert_eq!(j.actor.as_deref(), Some("alice"));
        let r = run_json(11, "in_progress", None, "2026-01-02T03:04:05Z");
        let j = run_to_json(&r);
        assert_eq!(j.state, "in_progress");
        assert_eq!(j.conclusion, None);
    }

    #[test]
    fn active_run_detection() {
        assert!(ActionsService::is_active_run(&run_json(
            1,
            "in_progress",
            None,
            "2026-01-02T03:04:05Z"
        )));
        assert!(!ActionsService::is_active_run(&run_json(
            1,
            "completed",
            Some("success"),
            "2026-01-02T03:04:05Z"
        )));
    }
}
