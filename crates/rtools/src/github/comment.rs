//! Comment operations on top of `GitHubClient`.

use serde_json::json;

use super::client::GitHubClient;
use super::error::GitHubError;
use super::repo::GitHubRepository;
use super::types::{CommentJson, GhComment};

/// Options for `issue comment`.
#[derive(Debug, Clone, Default)]
pub struct CommentCreateOptions {
    /// Markdown body. May be read from a file before calling the service.
    pub body: String,
}

/// Options for `issue comments` (list).
#[derive(Debug, Clone)]
pub struct CommentListOptions {
    /// Maximum comments to return; `0` = all (paginated).
    pub limit: usize,
    pub page: Option<u32>,
}

impl Default for CommentListOptions {
    fn default() -> Self {
        Self {
            limit: 100,
            page: None,
        }
    }
}

/// Comment operations.
#[derive(Debug, Clone)]
pub struct CommentService {
    client: GitHubClient,
}

impl CommentService {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    fn issue_comments_path(&self, repo: &GitHubRepository, number: u64) -> String {
        format!(
            "{}/repos/{}/{}/issues/{number}/comments",
            self.client.api_base(),
            repo.owner,
            repo.name
        )
    }

    /// Create a comment on an issue. Preserves Markdown verbatim (no trimming
    /// beyond rejecting an all-whitespace body).
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        number: u64,
        options: &CommentCreateOptions,
    ) -> Result<CommentJson, GitHubError> {
        if options.body.trim().is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "comment body cannot be empty".into(),
            });
        }
        let path = self.issue_comments_path(repo, number);
        let comment: GhComment = self
            .client
            .post_json(&path, &json!({ "body": options.body }))
            .await?;
        Ok(CommentJson::from_api(&comment))
    }

    /// List comments for an issue, oldest first (GitHub default order).
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        number: u64,
        options: &CommentListOptions,
    ) -> Result<Vec<CommentJson>, GitHubError> {
        let path = self.issue_comments_path(repo, number);
        // GitHub's per_page is capped at 100; `limit == 0` means "all pages".
        let per_page = if options.limit == 0 {
            100
        } else {
            options.limit.clamp(1, 100)
        }
        .to_string();
        let query: Vec<(String, String)> = vec![("per_page".into(), per_page)];
        let comments: Vec<GhComment> = if let Some(page) = options.page {
            let mut q = query;
            q.push(("page".into(), page.to_string()));
            let p = self.client.get_page::<GhComment>(&path, &q).await?;
            let mut items = p.items;
            // `--page N --limit 0` returns the whole requested page.
            if options.limit > 0 {
                items.truncate(options.limit);
            }
            items
        } else {
            let max = if options.limit == 0 {
                None
            } else {
                Some(options.limit)
            };
            self.client.get_paginated(&path, &query, max).await?
        };
        Ok(comments.iter().map(CommentJson::from_api).collect())
    }
}
