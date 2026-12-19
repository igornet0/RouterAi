//! Pull request reviews: list submitted reviews and create new ones
//! (`APPROVE`, `REQUEST_CHANGES`, `COMMENT`, optionally with inline comments
//! anchored to a file/line of the PR diff).

use serde_json::{json, Map, Value};

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{
    GhPrReview, GhPrReviewComment, PrReviewCommentJson, PrReviewCreatedJson, PrReviewJson,
    PrReviewsJson, ReviewEvent,
};
use super::PullRequestService;

/// Options for creating a review (`pr review`).
#[derive(Debug, Clone, Default)]
pub struct PrReviewOptions {
    pub event: Option<ReviewEvent>,
    /// General review body (Markdown).
    pub body: Option<String>,
    /// Inline comments anchored to the PR diff.
    pub comments: Vec<PrInlineComment>,
}

/// One inline review comment: `--file`, `--line` and `--body`.
#[derive(Debug, Clone, Default)]
pub struct PrInlineComment {
    pub path: String,
    /// Line number in the file (1-based; a positive integer).
    pub line: u64,
    /// Diff side: `LEFT` (deletions) or `RIGHT` (additions / unchanged).
    /// `None` defaults to `RIGHT`, which is what GitHub expects for most
    /// inline threads.
    pub side: Option<String>,
    pub body: String,
}

impl PrInlineComment {
    /// Validate and canonicalize the comment.
    pub fn validated(&self) -> Result<Self, GitHubError> {
        let path = self.path.trim();
        if path.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "inline review comment requires --file".into(),
            });
        }
        if self.line == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "inline review comment requires --line (positive line number)".into(),
            });
        }
        let body = self.body.trim();
        if body.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "inline review comment requires a non-empty --body".into(),
            });
        }
        let side = match self
            .side
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            None => "RIGHT".to_string(),
            Some(s) if s.eq_ignore_ascii_case("left") => "LEFT".to_string(),
            Some(s) if s.eq_ignore_ascii_case("right") => "RIGHT".to_string(),
            Some(other) => {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!("invalid --side {other:?}; expected LEFT|RIGHT"),
                });
            }
        };
        Ok(Self {
            path: path.to_string(),
            line: self.line,
            side: Some(side),
            body: body.to_string(),
        })
    }

    fn to_api(&self) -> Value {
        let side = self.side.as_deref().unwrap_or("RIGHT");
        json!({
            "path": self.path,
            "line": self.line,
            "side": side,
            "body": self.body,
        })
    }
}

/// Translate a GitHub 422 response for a review creation into a clearer
/// message about diff line anchoring.
fn map_review_error(err: GitHubError) -> GitHubError {
    match err {
        GitHubError::Validation { status, message } => {
            let lower = message.to_lowercase();
            if lower.contains("line")
                || lower.contains("diff")
                || lower.contains("pull_request_review_thread")
            {
                GitHubError::Validation {
                    status,
                    message: format!(
                        "invalid inline review comment: {message} (--line must point to a line present in the PR diff; use --side LEFT for removed lines or RIGHT for added/context lines, and check `pr diff <n>`)"
                    ),
                }
            } else {
                GitHubError::Validation { status, message }
            }
        }
        other => other,
    }
}

impl PullRequestService {
    fn reviews_path(&self, repo: &GitHubRepository, number: u64) -> String {
        self.repo_path(repo, &format!("/pulls/{number}/reviews"))
    }

    fn review_comments_path(&self, repo: &GitHubRepository, number: u64) -> String {
        self.repo_path(repo, &format!("/pulls/{number}/comments"))
    }

    /// List reviews (`GET /pulls/{n}/reviews`) and inline review comments
    /// (`GET /pulls/{n}/comments`) for a pull request.
    pub async fn reviews(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<PrReviewsJson, GitHubError> {
        Self::validate_number(number)?;
        let path = self.reviews_path(repo, number);
        let raw: Vec<GhPrReview> = self.client.get_paginated(&path, &[], None).await?;
        let comments_raw: Vec<GhPrReviewComment> = self
            .client
            .get_paginated(&self.review_comments_path(repo, number), &[], None)
            .await?;
        let items: Vec<PrReviewJson> = raw.iter().map(PrReviewJson::from_api).collect();
        let comments: Vec<PrReviewCommentJson> = comments_raw
            .iter()
            .map(PrReviewCommentJson::from_api)
            .collect();
        Ok(PrReviewsJson {
            repository: repo.full_name(),
            pull_request: number,
            count: items.len(),
            items,
            comments,
        })
    }

    /// Create a review on a pull request
    /// (`POST /pulls/{n}/reviews`).
    pub async fn create_review(
        &self,
        repo: &GitHubRepository,
        number: u64,
        options: &PrReviewOptions,
    ) -> Result<PrReviewCreatedJson, GitHubError> {
        Self::validate_number(number)?;
        let body = options
            .body
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let comments: Vec<PrInlineComment> = options
            .comments
            .iter()
            .map(PrInlineComment::validated)
            .collect::<Result<Vec<_>, _>>()?;

        // Picking an event: an explicit event wins; otherwise inline comments
        // imply a general comment review, and a bare body is treated as a
        // comment review too. With nothing at all the request is a usage error.
        let event = match options.event {
            Some(e) => e,
            None if !comments.is_empty() || body.is_some() => ReviewEvent::Comment,
            None => {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "review requires --approve, --request-changes or --comment".into(),
                });
            }
        };
        if event == ReviewEvent::Approve && options.body.is_some() && body.is_none() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "--body cannot be empty".into(),
            });
        }
        if event == ReviewEvent::Comment && body.is_none() && comments.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "comment review requires --body or --file/--line".into(),
            });
        }

        let mut payload = Map::new();
        payload.insert("event".into(), json!(event.as_api_str()));
        if let Some(body) = &body {
            payload.insert("body".into(), json!(body));
        }
        if !comments.is_empty() {
            payload.insert(
                "comments".into(),
                Value::Array(comments.iter().map(PrInlineComment::to_api).collect()),
            );
        }
        let path = self.reviews_path(repo, number);
        let raw: GhPrReview = self
            .client
            .post_json(&path, &Value::Object(payload))
            .await
            .map_err(map_review_error)?;

        // Fetch the created review's inline comments (best effort): the
        // POST response does not include them.
        let mut created_comments: Vec<PrReviewCommentJson> = Vec::new();
        if !comments.is_empty() {
            if let Ok(all) = self
                .client
                .get_paginated::<GhPrReviewComment>(
                    &self.review_comments_path(repo, number),
                    &[],
                    None,
                )
                .await
            {
                created_comments = all
                    .iter()
                    .filter(|c| match (raw.id, c.pull_request_review_id) {
                        (Some(rid), Some(crid)) => rid == crid,
                        (None, None) => true,
                        _ => false,
                    })
                    .map(PrReviewCommentJson::from_api)
                    .collect();
            }
        }

        Ok(PrReviewCreatedJson {
            repository: repo.full_name(),
            pull_request: number,
            review: PrReviewJson::from_api(&raw),
            comments: created_comments,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_comment_validation_defaults_to_right() {
        let c = PrInlineComment {
            path: "src/main.rs".into(),
            line: 120,
            side: None,
            body: "nit".into(),
        };
        let v = c.validated().unwrap();
        assert_eq!(v.side.as_deref(), Some("RIGHT"));
        assert_eq!(v.line, 120);
        let left = PrInlineComment {
            side: Some("left".into()),
            ..c.clone()
        };
        assert_eq!(left.validated().unwrap().side.as_deref(), Some("LEFT"));
        let bad_side = PrInlineComment {
            side: Some("middle".into()),
            ..c.clone()
        };
        assert!(bad_side.validated().is_err());
    }

    #[test]
    fn inline_comment_requires_path_line_and_body() {
        let base = PrInlineComment {
            path: "src/main.rs".into(),
            line: 1,
            side: None,
            body: "x".into(),
        };
        let mut missing_path = base.clone();
        missing_path.path = "  ".into();
        assert!(missing_path.validated().is_err());
        let mut zero_line = base.clone();
        zero_line.line = 0;
        assert!(zero_line.validated().is_err());
        let mut empty_body = base;
        empty_body.body = "".into();
        assert!(empty_body.validated().is_err());
    }

    #[test]
    fn review_error_mentions_diff_line_on_422() {
        let err = map_review_error(GitHubError::Validation {
            status: 422,
            message: "Pull request review thread line must be part of the diff".into(),
        });
        let msg = err.to_string();
        assert!(msg.contains("invalid inline review comment"));
        assert!(msg.contains("PR diff"));
        let other = map_review_error(GitHubError::Validation {
            status: 422,
            message: "User can only have one pending review per pull request".into(),
        });
        assert!(!other.to_string().contains("invalid inline review comment"));
    }
}
