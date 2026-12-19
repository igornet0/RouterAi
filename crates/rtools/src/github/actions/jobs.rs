//! Jobs and steps of a workflow run.
//!
//! * `GET /repos/{o}/{r}/actions/runs/{id}/jobs` — jobs of a run (paginated);
//! * `GET /repos/{o}/{r}/actions/jobs/{job_id}` — one job with its steps;
//! * `GET /repos/{o}/{r}/actions/jobs/{job_id}/logs` — raw log archive
//!   (handled in [`super::logs`]).

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{
    ActionsJobJson, ActionsJobsJson, ActionsStepJson, GhJob, GhJobsResponse, GhStep,
};
use super::{duration_between, normalize_run_state, ActionsService};

fn step_to_json(s: &GhStep) -> ActionsStepJson {
    let state = normalize_run_state(&s.status, s.conclusion.as_deref());
    let duration = duration_between(s.started_at.as_deref(), s.completed_at.as_deref());
    ActionsStepJson {
        number: s.number,
        name: s.name.clone(),
        status: s.status.clone(),
        conclusion: s.conclusion.clone(),
        state,
        started_at: s.started_at.clone(),
        completed_at: s.completed_at.clone(),
        duration_seconds: duration,
    }
}

fn job_to_json(j: &GhJob) -> ActionsJobJson {
    let state = normalize_run_state(&j.status, j.conclusion.as_deref());
    let duration = duration_between(j.started_at.as_deref(), j.completed_at.as_deref());
    ActionsJobJson {
        id: j.id,
        run_id: j.run_id,
        run_attempt: j.run_attempt,
        name: j.name.clone(),
        status: j.status.clone(),
        conclusion: j.conclusion.clone(),
        state,
        started_at: j.started_at.clone(),
        completed_at: j.completed_at.clone(),
        duration_seconds: duration,
        runner: j.runner_name.clone().filter(|s| !s.trim().is_empty()),
        runner_group: j.runner_group_name.clone().filter(|s| !s.trim().is_empty()),
        labels: j.labels.clone(),
        steps: j.steps.iter().map(step_to_json).collect(),
        url: j.html_url.clone().unwrap_or_default(),
        logs_url: None,
    }
}

impl ActionsService {
    /// Raw job payload (`GET /actions/jobs/{job_id}`).
    pub(crate) async fn job_payload(
        &self,
        repo: &GitHubRepository,
        job_id: u64,
    ) -> Result<GhJob, GitHubError> {
        Self::validate_job_id(job_id)?;
        let path = self.repo_path(repo, &format!("/actions/jobs/{job_id}"));
        self.client.get_json(&path, &[]).await
    }

    /// List all jobs of a run (paginated, `--limit 0` = all).
    pub async fn list_jobs(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<Vec<ActionsJobJson>, GitHubError> {
        Self::validate_run_id(run_id)?;
        let path = self.repo_path(repo, &format!("/actions/runs/{run_id}/jobs"));
        let query = vec![("per_page".to_string(), "100".to_string())];
        let raw: Vec<GhJob> = self
            .client
            .get_paginated_objects::<GhJobsResponse, GhJob>(&path, &query, None, |p| p.jobs)
            .await?;
        Ok(raw.iter().map(job_to_json).collect())
    }

    /// `jobs <run_id>` payload.
    pub async fn jobs(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsJobsJson, GitHubError> {
        let items = self.list_jobs(repo, run_id).await?;
        Ok(ActionsJobsJson {
            repository: repo.full_name(),
            run_id: Some(run_id),
            count: items.len(),
            items,
        })
    }

    /// View a single job with its steps.
    pub async fn view_job(
        &self,
        repo: &GitHubRepository,
        job_id: u64,
    ) -> Result<ActionsJobsJson, GitHubError> {
        let job = self.job_payload(repo, job_id).await?;
        let item = job_to_json(&job);
        Ok(ActionsJobsJson {
            repository: repo.full_name(),
            run_id: job.run_id,
            count: 1,
            items: vec![item],
        })
    }
}
