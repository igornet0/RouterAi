//! Repository label operations on top of `GitHubClient`.
//!
//! These are the repo-resource CRUD operations behind `rtools git label ...`
//! (`issue label` / `issue unlabel` stay in [`super::issue::IssueService`]).

use serde_json::{json, Map, Value};

use super::client::GitHubClient;
use super::error::GitHubError;
use super::issue::urlencode_path_segment;
use super::repo::GitHubRepository;
use super::types::{GhLabel, LabelJson};

/// Options for `label create`.
#[derive(Debug, Clone, Default)]
pub struct LabelCreateOptions {
    pub name: String,
    pub color: String,
    pub description: Option<String>,
}

/// Options for `label edit` (all optional; `None` = leave unchanged).
#[derive(Debug, Clone, Default)]
pub struct LabelUpdateOptions {
    pub new_name: Option<String>,
    pub new_color: Option<String>,
    pub new_description: Option<String>,
}

/// Repository label operations.
#[derive(Debug, Clone)]
pub struct LabelService {
    client: GitHubClient,
}

impl LabelService {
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

    fn labels_path(&self, repo: &GitHubRepository) -> String {
        self.repo_path(repo, "/labels")
    }

    fn label_path(&self, repo: &GitHubRepository, name: &str) -> String {
        self.repo_path(repo, &format!("/labels/{}", urlencode_path_segment(name)))
    }

    /// List repository labels (paginated).
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        limit: usize,
        page: Option<u32>,
    ) -> Result<Vec<LabelJson>, GitHubError> {
        let path = self.labels_path(repo);
        let per_page = if limit == 0 { 100 } else { limit.clamp(1, 100) };
        let query = vec![("per_page".to_string(), per_page.to_string())];
        let labels: Vec<GhLabel> = if let Some(page) = page {
            let mut q = query;
            q.push(("page".to_string(), page.to_string()));
            let page_result = self.client.get_page::<GhLabel>(&path, &q).await?;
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
        let mut out: Vec<LabelJson> = labels.iter().map(LabelJson::from_api).collect();
        if limit > 0 && out.len() > limit {
            out.truncate(limit);
        }
        Ok(out)
    }

    /// Fetch a single label by name.
    pub async fn view(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<LabelJson, GitHubError> {
        let name = validate_name(name)?;
        let label: GhLabel = self
            .client
            .get_json(&self.label_path(repo, name), &[])
            .await?;
        Ok(LabelJson::from_api(&label))
    }

    /// Create a label. `color` must be a 6-digit hex string (with or without
    /// a leading `#`).
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        options: &LabelCreateOptions,
    ) -> Result<LabelJson, GitHubError> {
        let name = validate_name(&options.name)?;
        let color = validate_color(&options.color)?;
        let mut body = Map::new();
        body.insert("name".into(), json!(name));
        body.insert("color".into(), json!(color));
        if let Some(desc) = options.description.as_deref() {
            body.insert("description".into(), json!(desc));
        }
        let label: GhLabel = self
            .client
            .post_json(&self.labels_path(repo), &Value::Object(body))
            .await?;
        Ok(LabelJson::from_api(&label))
    }

    /// Edit a label (`PATCH`). `new_name` renames the label.
    pub async fn edit(
        &self,
        repo: &GitHubRepository,
        name: &str,
        update: &LabelUpdateOptions,
    ) -> Result<LabelJson, GitHubError> {
        let name = validate_name(name)?;
        if update.new_name.is_none()
            && update.new_color.is_none()
            && update.new_description.is_none()
        {
            return Err(GitHubError::Validation {
                status: 0,
                message: "nothing to edit: pass at least one of --name, --color, --description"
                    .into(),
            });
        }
        let mut body = Map::new();
        if let Some(new_name) = update.new_name.as_deref() {
            let new_name = validate_name(new_name)?;
            body.insert("new_name".into(), json!(new_name));
        }
        if let Some(color) = update.new_color.as_deref() {
            let color = validate_color(color)?;
            body.insert("color".into(), json!(color));
        }
        if let Some(desc) = update.new_description.as_deref() {
            body.insert("description".into(), json!(desc));
        }
        let label: GhLabel = self
            .client
            .patch_json(&self.label_path(repo, name), &Value::Object(body))
            .await?;
        Ok(LabelJson::from_api(&label))
    }

    /// Delete a label (`DELETE`, 204 No Content).
    pub async fn delete(&self, repo: &GitHubRepository, name: &str) -> Result<(), GitHubError> {
        let name = validate_name(name)?;
        self.client
            .send_no_content(reqwest::Method::DELETE, &self.label_path(repo, name))
            .await
    }
}

fn validate_name(name: &str) -> Result<&str, GitHubError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(GitHubError::Validation {
            status: 0,
            message: "label name cannot be empty".into(),
        });
    }
    Ok(trimmed)
}

/// Validate a hex color and return it without a leading `#`.
fn validate_color(color: &str) -> Result<String, GitHubError> {
    let cleaned = color.trim().trim_start_matches('#');
    if cleaned.len() != 6 || !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!("invalid label color {color:?}; expected 6-digit hex like FF0000"),
        });
    }
    Ok(cleaned.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_validation() {
        assert_eq!(validate_color("FF0000").unwrap(), "FF0000");
        assert_eq!(validate_color("#00ff99").unwrap(), "00ff99");
        assert!(validate_color("red").is_err());
        assert!(validate_color("FFF").is_err());
        assert!(validate_color("GGGGGG").is_err());
    }

    #[test]
    fn name_validation() {
        assert_eq!(validate_name(" bug ").unwrap(), "bug");
        assert!(validate_name("  ").is_err());
    }
}
