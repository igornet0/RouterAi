//! Milestone operations on top of `GitHubClient`.
//!
//! All networking lives in `GitHubClient`; this layer validates inputs and
//! maps API payloads into stable domain results (`MilestoneJson`).

use serde_json::{json, Map, Value};

use super::client::GitHubClient;
use super::error::GitHubError;
use super::issue::IssueState;
use super::repo::GitHubRepository;
use super::types::{GhMilestone, MilestoneJson};

/// Options for `milestone create`.
#[derive(Debug, Clone, Default)]
pub struct MilestoneCreateOptions {
    pub title: String,
    pub state: Option<String>,
    pub description: Option<String>,
    pub due_on: Option<String>,
}

/// Options for `milestone edit` (all optional; `None` = leave unchanged).
#[derive(Debug, Clone, Default)]
pub struct MilestoneUpdateOptions {
    pub title: Option<String>,
    pub state: Option<String>,
    pub description: Option<String>,
    pub due_on: Option<String>,
}

/// Milestone operations.
#[derive(Debug, Clone)]
pub struct MilestoneService {
    client: GitHubClient,
}

impl MilestoneService {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    /// Underlying client.
    pub fn client(&self) -> &GitHubClient {
        &self.client
    }

    fn repo_path(&self, repo: &GitHubRepository, suffix: &str) -> String {
        format!(
            "{}/repos/{}/{}{}",
            self.client.api_base(),
            repo.owner,
            repo.name,
            suffix
        )
    }

    fn milestones_path(&self, repo: &GitHubRepository) -> String {
        self.repo_path(repo, "/milestones")
    }

    fn milestone_path(&self, repo: &GitHubRepository, number: u64) -> String {
        self.repo_path(repo, &format!("/milestones/{number}"))
    }

    /// List milestones. `state` is `open` (default), `closed` or `all`.
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        state: IssueState,
        limit: usize,
        page: Option<u32>,
    ) -> Result<Vec<MilestoneJson>, GitHubError> {
        let path = self.milestones_path(repo);
        let per_page = if limit == 0 { 100 } else { limit.clamp(1, 100) };
        let query = vec![
            ("state".to_string(), state.as_api_str().to_string()),
            ("per_page".to_string(), per_page.to_string()),
        ];
        let milestones: Vec<GhMilestone> = if let Some(page) = page {
            let mut q = query;
            q.push(("page".to_string(), page.to_string()));
            let page_result = self.client.get_page::<GhMilestone>(&path, &q).await?;
            let mut items = page_result.items;
            // `--page N --limit 0` returns the whole requested page.
            if limit > 0 {
                items.truncate(limit);
            }
            items
        } else {
            let max = if limit == 0 { None } else { Some(limit) };
            self.client.get_paginated(&path, &query, max).await?
        };
        let mut out: Vec<MilestoneJson> = milestones.iter().map(MilestoneJson::from_api).collect();
        if limit > 0 && out.len() > limit {
            out.truncate(limit);
        }
        Ok(out)
    }

    /// Fetch a single milestone by number.
    pub async fn view(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<MilestoneJson, GitHubError> {
        if number == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "milestone number must be positive".into(),
            });
        }
        let milestone: GhMilestone = self
            .client
            .get_json(&self.milestone_path(repo, number), &[])
            .await?;
        Ok(MilestoneJson::from_api(&milestone))
    }

    /// Create a milestone.
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        options: &MilestoneCreateOptions,
    ) -> Result<MilestoneJson, GitHubError> {
        let title = options.title.trim();
        if title.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "milestone title is required".into(),
            });
        }
        let mut body = Map::new();
        body.insert("title".into(), json!(title));
        if let Some(state) = options
            .state
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let state = validate_state(state)?;
            body.insert("state".into(), json!(state));
        }
        if let Some(desc) = options.description.as_deref() {
            body.insert("description".into(), json!(desc));
        }
        if let Some(due) = options
            .due_on
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body.insert("due_on".into(), json!(due));
        }
        let milestone: GhMilestone = self
            .client
            .post_json(&self.milestones_path(repo), &Value::Object(body))
            .await?;
        Ok(MilestoneJson::from_api(&milestone))
    }

    /// Edit a milestone's title/state/description/due_on.
    pub async fn edit(
        &self,
        repo: &GitHubRepository,
        number: u64,
        update: &MilestoneUpdateOptions,
    ) -> Result<MilestoneJson, GitHubError> {
        if number == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "milestone number must be positive".into(),
            });
        }
        if update.title.is_none()
            && update.state.is_none()
            && update.description.is_none()
            && update.due_on.is_none()
        {
            return Err(GitHubError::Validation {
                status: 0,
                message: "nothing to edit: pass at least one of --title, --state, --description, --due-on".into(),
            });
        }
        if let Some(title) = update.title.as_deref() {
            if title.trim().is_empty() {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "milestone title cannot be empty".into(),
                });
            }
        }
        let mut body = Map::new();
        if let Some(title) = update.title.as_deref() {
            body.insert("title".into(), json!(title.trim()));
        }
        if let Some(state) = update.state.as_deref() {
            body.insert("state".into(), json!(validate_state(state.trim())?));
        }
        if let Some(desc) = update.description.as_deref() {
            body.insert("description".into(), json!(desc));
        }
        if let Some(due) = update.due_on.as_deref() {
            // An empty `--due-on ""` clears the due date.
            let due = due.trim();
            body.insert(
                "due_on".into(),
                if due.is_empty() {
                    Value::Null
                } else {
                    json!(due)
                },
            );
        }
        let milestone: GhMilestone = self
            .client
            .patch_json(&self.milestone_path(repo, number), &Value::Object(body))
            .await?;
        Ok(MilestoneJson::from_api(&milestone))
    }

    /// Delete a milestone (`DELETE`, 204 No Content).
    pub async fn delete(&self, repo: &GitHubRepository, number: u64) -> Result<(), GitHubError> {
        if number == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "milestone number must be positive".into(),
            });
        }
        self.client
            .send_no_content(reqwest::Method::DELETE, &self.milestone_path(repo, number))
            .await
    }
}

fn validate_state(state: &str) -> Result<&'static str, GitHubError> {
    match state.to_ascii_lowercase().as_str() {
        "open" => Ok("open"),
        "closed" => Ok("closed"),
        other => Err(GitHubError::Validation {
            status: 0,
            message: format!("invalid milestone --state {other:?}; expected open|closed"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_state_accepts_open_and_closed() {
        assert_eq!(validate_state("OPEN").unwrap(), "open");
        assert_eq!(validate_state("closed").unwrap(), "closed");
        assert!(validate_state("all").is_err());
    }
}
