//! Pull request merge, auto-merge and remote branch cleanup.
//!
//! Merge itself is `PUT /repos/{o}/{r}/pulls/{n}/merge`; auto-merge and the
//! draft/ready toggle are only exposed by GitHub's GraphQL API
//! (`enablePullRequestAutoMerge`, `disablePullRequestAutoMerge`,
//! `markPullRequestReadyForReview`, `convertPullRequestToDraft`), so they go
//! through [`GitHubClient::graphql`].
//!
//! Deleting the remote head branch (`--delete-branch`) is a separate
//! `DELETE /repos/{o}/{r}/git/refs/heads/{branch}` performed **only** after a
//! successful merge, and only when explicitly requested. Local branches are
//! never touched.

use serde_json::{json, Value};

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{GhPullRequestPayload, MergeMethod, PrAutoMergeJson, PrDetailJson, PrMergeJson};
use super::{encode_branch_ref, PullRequestService};

/// Extract the first GraphQL error message from a `{ "errors": [...] }`
/// envelope, if any.
fn graphql_error_message(resp: &Value) -> Option<String> {
    let errors = resp.get("errors")?.as_array()?;
    let messages: Vec<String> = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(|m| m.as_str()))
        .map(str::to_string)
        .collect();
    if messages.is_empty() {
        None
    } else {
        Some(messages.join("; "))
    }
}

/// The base name of a branch with an optional `owner:` prefix stripped.
fn branch_name(head: &str) -> &str {
    match head.rsplit_once(':') {
        Some((_owner, branch)) => branch,
        None => head,
    }
}

/// Map merge-related HTTP errors to clearer domain messages.
fn map_merge_error(err: GitHubError) -> GitHubError {
    match err {
        GitHubError::Api { status: 405, message } => {
            let lower = message.to_lowercase();
            if lower.contains("already been merged") {
                GitHubError::Validation {
                    status: 405,
                    message: format!(
                        "pull request is already merged: {message}"
                    ),
                }
            } else if lower.contains("head branch was modified") || lower.contains("sha") {
                GitHubError::Conflict {
                    status: 409,
                    message: format!(
                        "pull request head changed while merging; re-run `pr view` and confirm again: {message}"
                    ),
                }
            } else {
                GitHubError::Conflict {
                    status: 409,
                    message: format!(
                        "pull request is not mergeable: {message} (resolve conflicts / wait for required checks and reviews, then retry)"
                    ),
                }
            }
        }
        GitHubError::Conflict { status: 409, message } if !message.contains("not mergeable") => {
            GitHubError::Conflict {
                status: 409,
                message: format!(
                    "pull request is not mergeable: {message} (head branch moved or is in a conflicting state; refresh the PR and retry)"
                ),
            }
        }
        other => other,
    }
}

impl PullRequestService {
    /// Merge a pull request (`PUT /pulls/{n}/merge`).
    ///
    /// * `method` — `merge` (merge commit), `squash` or `rebase`;
    /// * `sha` — optional head SHA guard; GitHub returns `409` if the head
    ///   moved since the caller inspected the PR;
    /// * `delete_branch` — delete the remote head branch **after** the merge
    ///   succeeds. Local branches are never touched.
    pub async fn merge(
        &self,
        repo: &GitHubRepository,
        number: u64,
        method: MergeMethod,
        sha: Option<&str>,
        delete_branch: bool,
    ) -> Result<PrMergeJson, GitHubError> {
        Self::validate_number(number)?;
        let pr = self.view_payload(repo, number).await?;
        if pr.merged || pr.state == "closed" {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "pull request #{number} is {}; only open pull requests can be merged",
                    if pr.merged {
                        "already merged"
                    } else {
                        "closed"
                    }
                ),
            });
        }
        if pr.draft {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "pull request #{number} is a draft; mark it ready first with `pr ready {number}`"
                ),
            });
        }
        if pr.mergeable == Some(false) {
            return Err(GitHubError::Conflict {
                status: 409,
                message: format!(
                    "pull request #{number} has merge conflicts (mergeable_state: {}); resolve conflicts and push, then retry",
                    pr.mergeable_state.as_deref().unwrap_or("dirty")
                ),
            });
        }

        let mut body = serde_json::Map::new();
        body.insert("merge_method".into(), json!(method.as_api_str()));
        let guard = sha
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                pr.head
                    .as_ref()
                    .map(|h| h.sha.clone())
                    .filter(|s| !s.is_empty())
            });
        if let Some(guard) = &guard {
            body.insert("sha".into(), json!(guard));
        }
        let path = self.repo_path(repo, &format!("/pulls/{number}/merge"));
        let resp: Value = self
            .client
            .put_json(&path, &Value::Object(body))
            .await
            .map_err(map_merge_error)?;
        let merged = resp.get("merged").and_then(|v| v.as_bool()).unwrap_or(true);
        if !merged {
            let message = resp
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("merge was not performed")
                .to_string();
            return Err(GitHubError::Conflict {
                status: 409,
                message: format!(
                    "pull request #{number} was not merged: {message} (resolve conflicts / wait for required checks and reviews, then retry)"
                ),
            });
        }
        let merge_commit_sha = resp
            .get("sha")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .or(pr.merge_commit_sha.clone());
        let message = resp
            .get("message")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let mut branch_deleted = false;
        let mut deleted_branch = None;
        if delete_branch {
            let head_ref = pr
                .head
                .as_ref()
                .map(|h| h.r#ref.clone())
                .unwrap_or_default();
            let branch = branch_name(&head_ref);
            if !branch.is_empty() {
                let encoded = encode_branch_ref(branch);
                let ref_path = self.repo_path(repo, &format!("/git/refs/heads/{encoded}"));
                self.client
                    .send_no_content(reqwest::Method::DELETE, &ref_path)
                    .await?;
                branch_deleted = true;
                deleted_branch = Some(branch.to_string());
            }
        }

        Ok(PrMergeJson {
            repository: repo.full_name(),
            pull_request: number,
            merged: true,
            method: method.as_api_str().to_string(),
            merge_commit_sha,
            message,
            branch_deleted,
            deleted_branch,
            auto_merge_enabled: false,
            auto_merge_disabled: false,
        })
    }

    /// Run a GraphQL mutation addressed to a pull request node by number.
    async fn graphql_pr_mutation(
        &self,
        repo: &GitHubRepository,
        number: u64,
        field: &str,
        mutation: &str,
        extra_input: &str,
    ) -> Result<Value, GitHubError> {
        Self::validate_number(number)?;
        if !self.client.has_token() {
            return Err(GitHubError::MissingToken);
        }
        let query = format!(
            "mutation($owner: String!, $name: String!, $number: Int!) {{ \
             {field}(input: {{owner: $owner, name: $name, pullRequestNumber: $number{extra_input}}}) \
             {{ pullRequest {{ number }} }} }}"
        );
        let body = json!({
            "query": query,
            "variables": {
                "owner": repo.owner,
                "name": repo.name,
                "number": number,
            }
        });
        let resp = self.client.graphql(&body).await?;
        if let Some(message) = graphql_error_message(&resp) {
            let lower = message.to_lowercase();
            if lower.contains("not mergeable") || lower.contains("conflict") {
                return Err(GitHubError::Conflict {
                    status: 409,
                    message: format!("{mutation} failed: {message}"),
                });
            }
            return Err(GitHubError::Validation {
                status: 422,
                message: format!("{mutation} failed: {message}"),
            });
        }
        if resp.get("data").map(|d| d.is_null()).unwrap_or(true) {
            return Err(GitHubError::Api {
                status: 200,
                message: format!("{mutation} returned no data"),
            });
        }
        Ok(resp)
    }

    /// Enable auto-merge (`enablePullRequestAutoMerge` GraphQL mutation).
    pub async fn enable_auto_merge(
        &self,
        repo: &GitHubRepository,
        number: u64,
        method: MergeMethod,
    ) -> Result<PrAutoMergeJson, GitHubError> {
        let method_enum = match method {
            MergeMethod::Merge => "MERGE",
            MergeMethod::Squash => "SQUASH",
            MergeMethod::Rebase => "REBASE",
        };
        let extra = format!(", mergeMethod: {method_enum}");
        self.graphql_pr_mutation(
            repo,
            number,
            "enablePullRequestAutoMerge",
            "enablePullRequestAutoMerge",
            &extra,
        )
        .await?;
        Ok(PrAutoMergeJson {
            repository: repo.full_name(),
            pull_request: number,
            auto_merge_enabled: true,
            auto_merge_disabled: false,
            message: Some(format!(
                "auto-merge enabled ({}) for pull request #{number}",
                method.as_api_str()
            )),
        })
    }

    /// Disable auto-merge (`disablePullRequestAutoMerge` GraphQL mutation).
    pub async fn disable_auto_merge(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<PrAutoMergeJson, GitHubError> {
        self.graphql_pr_mutation(
            repo,
            number,
            "disablePullRequestAutoMerge",
            "disablePullRequestAutoMerge",
            "",
        )
        .await?;
        Ok(PrAutoMergeJson {
            repository: repo.full_name(),
            pull_request: number,
            auto_merge_enabled: false,
            auto_merge_disabled: true,
            message: Some(format!("auto-merge disabled for pull request #{number}")),
        })
    }

    /// Mark a draft pull request as ready for review
    /// (`markPullRequestReadyForReview` GraphQL mutation).
    pub async fn mark_ready(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<PrDetailJson, GitHubError> {
        let pr = self.view_payload(repo, number).await?;
        if !pr.draft {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("pull request #{number} is not a draft"),
            });
        }
        self.graphql_pr_mutation(
            repo,
            number,
            "markPullRequestReadyForReview",
            "markPullRequestReadyForReview",
            "",
        )
        .await?;
        let fresh: GhPullRequestPayload = self.view_payload(repo, number).await?;
        Ok(PrDetailJson {
            repository: repo.full_name(),
            pull_request: super::types::PrJson::from_api(&fresh),
        })
    }

    /// Convert a pull request to draft
    /// (`convertPullRequestToDraft` GraphQL mutation).
    pub async fn convert_to_draft(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<PrDetailJson, GitHubError> {
        let pr = self.view_payload(repo, number).await?;
        if pr.draft {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("pull request #{number} is already a draft"),
            });
        }
        if pr.state == "closed" || pr.merged {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "pull request #{number} is closed; only open pull requests can be converted to draft"
                ),
            });
        }
        self.graphql_pr_mutation(
            repo,
            number,
            "convertPullRequestToDraft",
            "convertPullRequestToDraft",
            "",
        )
        .await?;
        let fresh: GhPullRequestPayload = self.view_payload(repo, number).await?;
        Ok(PrDetailJson {
            repository: repo.full_name(),
            pull_request: super::types::PrJson::from_api(&fresh),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_first_graphql_error() {
        let resp = json!({
            "errors": [
                { "message": "Pull request is not mergeable" },
                { "message": "second" }
            ]
        });
        assert_eq!(
            graphql_error_message(&resp).as_deref(),
            Some("Pull request is not mergeable; second")
        );
        assert!(graphql_error_message(&json!({"data": {}})).is_none());
    }

    #[test]
    fn branch_name_strips_owner_prefix() {
        assert_eq!(
            branch_name("feature/network-monitor"),
            "feature/network-monitor"
        );
        assert_eq!(branch_name("fork-owner:feature/x"), "feature/x");
    }

    #[test]
    fn merge_error_mapping_distinguishes_conflict_and_already_merged() {
        let conflict = map_merge_error(GitHubError::Api {
            status: 405,
            message: "Pull request is not mergeable".into(),
        });
        assert!(matches!(
            conflict,
            GitHubError::Conflict { status: 409, .. }
        ));
        let merged = map_merge_error(GitHubError::Api {
            status: 405,
            message: "Pull Request is not mergeable: Pull Request has already been merged".into(),
        });
        assert!(matches!(
            merged,
            GitHubError::Validation { status: 405, .. }
        ));
        let head_moved = map_merge_error(GitHubError::Api {
            status: 405,
            message: "Head branch was modified. Review and try the merge again.".into(),
        });
        assert!(matches!(
            head_moved,
            GitHubError::Conflict { status: 409, .. }
        ));
        let dirty = map_merge_error(GitHubError::Conflict {
            status: 409,
            message: "Base branch was modified".into(),
        });
        assert!(matches!(dirty, GitHubError::Conflict { status: 409, .. }));
        assert!(format!("{dirty:?}").contains("not mergeable"));
    }
}
