//! Pull request operations on top of the shared [`GitHubClient`].
//!
//! All networking lives in `GitHubClient` (the same HTTP client used by the
//! Issue/Milestone/Label services); this layer validates inputs, builds the
//! GitHub REST requests and maps payloads into stable `Pr*Json` results.
//!
//! Submodules:
//!   * [`types`] — raw API payloads, `--json` shapes and state/sort enums;
//!   * `operations` — this file: list/view/diff/commits/files/create/edit/
//!     close/reopen/ready/draft;
//!   * [`reviews`] — review list / create / inline review comments;
//!   * [`checks`] — check runs and commit statuses for the PR head commit;
//!   * [`merge`] — merge, auto-merge, remote branch deletion.

pub mod checks;
pub mod merge;
pub mod reviews;
pub mod types;

use serde_json::{json, Map, Value};

use crate::github::client::GitHubClient;
use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;
use crate::github::repo::GitHubRepository;

pub use checks::{
    is_failure, is_pending, normalize_check_state, normalize_status_state, overall_state,
};
pub use reviews::{PrInlineComment, PrReviewOptions};
pub use types::{
    effective_pr_state, GhCheckRun, GhCheckRunsResponse, GhCombinedStatus, GhCommitStatus,
    GhPrCommit, GhPrCommitDetail, GhPrCommitParent, GhPrCommitPerson, GhPrFile, GhPrRef,
    GhPrReview, GhPrReviewComment, GhPullRequestPayload, GhReviewerRequest, MergeMethod,
    PrAutoMergeJson, PrCheckJson, PrChecksJson, PrCommitJson, PrCommitsJson, PrDetailJson,
    PrDiffJson, PrDirection, PrFileJson, PrFilesJson, PrJson, PrListJson, PrMergeJson,
    PrReviewCommentJson, PrReviewCreatedJson, PrReviewJson, PrReviewsJson, PrSort, PrState,
    ReviewEvent,
};

/// Options for `pr list`.
#[derive(Debug, Clone)]
pub struct PrListOptions {
    pub state: PrState,
    pub author: Option<String>,
    pub assignee: Option<String>,
    pub reviewer: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub label: Option<String>,
    /// Only draft PRs.
    pub draft_only: bool,
    pub sort: Option<PrSort>,
    pub direction: Option<PrDirection>,
    /// Maximum number of PRs to return; `0` = all (paginated).
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    pub page: Option<u32>,
}

impl Default for PrListOptions {
    fn default() -> Self {
        Self {
            state: PrState::Open,
            author: None,
            assignee: None,
            reviewer: None,
            base: None,
            head: None,
            label: None,
            draft_only: false,
            sort: None,
            direction: None,
            limit: 30,
            page: None,
        }
    }
}

/// Options for `pr create`.
#[derive(Debug, Clone, Default)]
pub struct PrCreateOptions {
    pub title: String,
    pub body: Option<String>,
    /// Head branch — must already exist on the remote (never pushed).
    pub head: String,
    /// Base branch the PR targets.
    pub base: String,
    pub draft: bool,
    /// Requested reviewer logins.
    pub reviewers: Vec<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    /// Milestone number.
    pub milestone: Option<u64>,
}

/// Options for `pr edit` (all optional; `None` = leave unchanged).
#[derive(Debug, Clone, Default)]
pub struct PrUpdateOptions {
    pub title: Option<String>,
    pub body: Option<String>,
    /// New base branch.
    pub base: Option<String>,
    /// Replace the assignee set (`Some(vec![])` clears it).
    pub assignees: Option<Vec<String>>,
    /// Replace the label set (`Some(vec![])` clears it).
    pub labels: Option<Vec<String>>,
    /// Replace the requested reviewer set (`Some(vec![])` clears it).
    pub reviewers: Option<Vec<String>>,
}

impl PrUpdateOptions {
    /// Whether any field would be changed.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.body.is_none()
            && self.base.is_none()
            && self.assignees.is_none()
            && self.labels.is_none()
            && self.reviewers.is_none()
    }
}

/// Pull request operations.
#[derive(Debug, Clone)]
pub struct PullRequestService {
    client: GitHubClient,
}

impl PullRequestService {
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

    fn pr_path(&self, repo: &GitHubRepository, number: u64) -> String {
        self.repo_path(repo, &format!("/pulls/{number}"))
    }

    pub(crate) fn validate_number(number: u64) -> Result<(), GitHubError> {
        if number == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "pull request number must be positive".into(),
            });
        }
        Ok(())
    }

    /// Build the head query value: `branch` (GitHub matches the repo owner)
    /// or a full `owner:branch` spec.
    pub(crate) fn head_query_value(repo: &GitHubRepository, head: &str) -> String {
        let head = head.trim();
        if head.contains(':') {
            head.to_string()
        } else {
            format!("{}:{head}", repo.owner)
        }
    }

    /// List pull requests with server-side (`state`, `base`, `head`, `sort`,
    /// `direction`) and client-side (author, assignee, reviewer, label, draft,
    /// merged) filters.
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        options: &PrListOptions,
    ) -> Result<Vec<PrJson>, GitHubError> {
        let path = self.repo_path(repo, "/pulls");
        let mut query: Vec<(String, String)> =
            vec![("state".to_string(), options.state.as_api_str().to_string())];
        if let Some(base) = options
            .base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("base".into(), base.to_string()));
        }
        if let Some(head) = options
            .head
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("head".into(), Self::head_query_value(repo, head)));
        }
        if let Some(sort) = options.sort {
            query.push(("sort".into(), sort.as_api_str().to_string()));
        }
        if let Some(direction) = options.direction {
            query.push(("direction".into(), direction.as_api_str().to_string()));
        }

        // Filters that GitHub's `/pulls` endpoint does not support are applied
        // client-side. When any of them is active we must fetch all pages
        // (and truncate only after filtering) so `--limit` is exact.
        let client_side = options.author.is_some()
            || options.assignee.is_some()
            || options.reviewer.is_some()
            || options.label.is_some()
            || options.draft_only
            || options.state == PrState::Merged;

        let mut raw: Vec<GhPullRequestPayload> = if let Some(page) = options.page {
            let per_page = if options.limit == 0 {
                100
            } else {
                options.limit.clamp(1, 100)
            };
            let mut q = query.clone();
            q.push(("per_page".into(), per_page.to_string()));
            q.push(("page".into(), page.to_string()));
            let p = self
                .client
                .get_page::<GhPullRequestPayload>(&path, &q)
                .await?;
            p.items
        } else if client_side {
            self.client
                .get_paginated::<GhPullRequestPayload>(&path, &query, None)
                .await?
        } else {
            let per_page = if options.limit == 0 {
                100
            } else {
                options.limit.clamp(1, 100)
            };
            query.push(("per_page".into(), per_page.to_string()));
            let max = if options.limit == 0 {
                None
            } else {
                Some(options.limit)
            };
            self.client.get_paginated(&path, &query, max).await?
        };

        // GitHub may still return PRs that do not match (e.g. `head` across
        // forks), so the server-side filters are re-checked client-side.
        let author = options.author.as_deref().map(str::to_lowercase);
        let assignee = options.assignee.as_deref().map(str::to_lowercase);
        let reviewer = options.reviewer.as_deref().map(str::to_lowercase);
        let label = options.label.as_deref().map(str::to_lowercase);
        let base = options.base.as_deref().map(str::to_lowercase);
        let head = options.head.as_deref().map(str::to_lowercase);
        raw.retain(|pr| {
            if options.state == PrState::Merged && !(pr.merged || pr.merged_at.is_some()) {
                return false;
            }
            if options.state == PrState::Closed
                && (pr.merged || pr.merged_at.is_some() || pr.state != "closed")
            {
                return false;
            }
            if options.state == PrState::Open && pr.state != "open" {
                return false;
            }
            if options.draft_only && !pr.draft {
                return false;
            }
            if let Some(a) = &author {
                let login = pr.user.as_ref().map(|u| u.login.to_lowercase());
                if login.as_deref() != Some(a.as_str()) {
                    return false;
                }
            }
            if let Some(a) = &assignee {
                let found = pr
                    .assignees
                    .iter()
                    .chain(pr.assignee.iter())
                    .any(|u| u.login.eq_ignore_ascii_case(a));
                if !found {
                    return false;
                }
            }
            if let Some(r) = &reviewer {
                let mut found = pr
                    .requested_reviewers
                    .iter()
                    .any(|u| u.login.eq_ignore_ascii_case(r));
                if !found {
                    found = pr.requested_teams.iter().any(|t| {
                        t.get("slug")
                            .or_else(|| t.get("name"))
                            .and_then(|s| s.as_str())
                            .is_some_and(|s| s.eq_ignore_ascii_case(r))
                    });
                }
                if !found {
                    return false;
                }
            }
            if let Some(l) = &label {
                if !pr.labels.iter().any(|x| x.name.eq_ignore_ascii_case(l)) {
                    return false;
                }
            }
            if let Some(b) = &base {
                let name = pr.base.as_ref().map(|r| r.r#ref.to_lowercase());
                if name.as_deref() != Some(b.as_str()) {
                    return false;
                }
            }
            if let Some(h) = &head {
                let name = pr.head.as_ref().map(|r| r.r#ref.to_lowercase());
                if name.as_deref() != Some(h.as_str()) {
                    return false;
                }
            }
            true
        });

        if options.page.is_none() && options.limit > 0 {
            raw.truncate(options.limit);
        }
        Ok(raw.iter().map(PrJson::from_api).collect())
    }

    /// Fetch a single pull request (`GET /repos/{o}/{r}/pulls/{n}`).
    pub async fn view(&self, repo: &GitHubRepository, number: u64) -> Result<PrJson, GitHubError> {
        Self::validate_number(number)?;
        let pr: GhPullRequestPayload = self
            .client
            .get_json(&self.pr_path(repo, number), &[])
            .await?;
        Ok(PrJson::from_api(&pr))
    }

    /// Fetch a single pull request raw payload (used by reviews/checks/merge).
    pub(crate) async fn view_payload(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<GhPullRequestPayload, GitHubError> {
        Self::validate_number(number)?;
        self.client.get_json(&self.pr_path(repo, number), &[]).await
    }

    /// List files changed in the PR (`GET /repos/{o}/{r}/pulls/{n}/files`).
    pub async fn files(
        &self,
        repo: &GitHubRepository,
        number: u64,
        limit: usize,
        page: Option<u32>,
    ) -> Result<Vec<PrFileJson>, GitHubError> {
        Self::validate_number(number)?;
        let path = self.repo_path(repo, &format!("/pulls/{number}/files"));
        let raw = self
            .paginate_or_page::<GhPrFile>(&path, limit, page)
            .await?;
        Ok(raw.iter().map(PrFileJson::from_api).collect())
    }

    /// List commits in the PR (`GET /repos/{o}/{r}/pulls/{n}/commits`).
    pub async fn commits(
        &self,
        repo: &GitHubRepository,
        number: u64,
        limit: usize,
        page: Option<u32>,
    ) -> Result<Vec<PrCommitJson>, GitHubError> {
        Self::validate_number(number)?;
        let path = self.repo_path(repo, &format!("/pulls/{number}/commits"));
        let raw = self
            .paginate_or_page::<GhPrCommit>(&path, limit, page)
            .await?;
        let repo_name = repo.full_name();
        Ok(raw
            .iter()
            .map(|c| PrCommitJson::from_api(&repo_name, c))
            .collect())
    }

    /// Unified diff for the PR: the per-file `patch` entries from
    /// `GET /repos/{o}/{r}/pulls/{n}/files` joined into one git-style patch.
    pub async fn diff(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<(String, usize), GitHubError> {
        Self::validate_number(number)?;
        let path = self.repo_path(repo, &format!("/pulls/{number}/files"));
        let files: Vec<GhPrFile> = self.client.get_paginated(&path, &[], None).await?;
        let count = files.len();
        let mut out = String::new();
        for f in &files {
            let status = if f.status.is_empty() {
                "modified"
            } else {
                &f.status
            };
            out.push_str(&format!(
                "diff --git a/{old} b/{new}\n",
                old = f.previous_filename.as_deref().unwrap_or(&f.filename),
                new = f.filename
            ));
            if status == "added" || status == "renamed" || status == "copied" {
                out.push_str(&format!("new file {}\n", f.filename));
            }
            if status == "removed" || status == "deleted" {
                out.push_str(&format!("deleted file {}\n", f.filename));
            }
            if let Some(patch) = &f.patch {
                out.push_str(patch);
                if !patch.ends_with('\n') {
                    out.push('\n');
                }
            } else {
                out.push_str(&format!(
                    "(binary or too large file: {} +{} -{})\n",
                    f.filename, f.additions, f.deletions
                ));
            }
        }
        Ok((out, count))
    }

    /// Shared pagination helper for file/commit lists.
    async fn paginate_or_page<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        limit: usize,
        page: Option<u32>,
    ) -> Result<Vec<T>, GitHubError> {
        let per_page = if limit == 0 { 100 } else { limit.clamp(1, 100) }.to_string();
        let query: Vec<(String, String)> = vec![("per_page".into(), per_page)];
        if let Some(page) = page {
            let mut q = query;
            q.push(("page".into(), page.to_string()));
            let p = self.client.get_page::<T>(path, &q).await?;
            let mut items = p.items;
            if limit > 0 {
                items.truncate(limit);
            }
            Ok(items)
        } else {
            let max = if limit == 0 { None } else { Some(limit) };
            self.client.get_paginated(path, &query, max).await
        }
    }

    /// Create a pull request (`POST /repos/{o}/{r}/pulls`).
    ///
    /// Only branches that already exist on the remote can be used: no push is
    /// performed here or anywhere in the CLI.
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        options: &PrCreateOptions,
    ) -> Result<PrJson, GitHubError> {
        let title = options.title.trim();
        if title.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "pull request title is required".into(),
            });
        }
        let head = options.head.trim();
        let base = options.base.trim();
        if head.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "pull request head branch is required (--head)".into(),
            });
        }
        if base.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "pull request base branch is required (--base)".into(),
            });
        }
        if head == base {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "head and base branch must differ (both are {head:?}); nothing to compare"
                ),
            });
        }
        let mut body = Map::new();
        body.insert("title".into(), json!(title));
        if let Some(desc) = &options.body {
            body.insert("body".into(), json!(desc));
        }
        // GitHub accepts `owner:branch` for head; a bare branch is implicitly
        // in the target repository.
        body.insert("head".into(), json!(head));
        body.insert("base".into(), json!(base));
        if options.draft {
            body.insert("draft".into(), json!(true));
        }
        if let Some(m) = options.milestone {
            body.insert("milestone".into(), json!(m));
        }
        let pr: GhPullRequestPayload = self
            .client
            .post_json(&self.repo_path(repo, "/pulls"), &Value::Object(body))
            .await?;

        // Follow-up requests use the PR number from the response.
        let number = pr.number;
        if number > 0 {
            if !options.labels.is_empty() {
                // Labels live on the issue resource; reuse the shared client.
                let labels: Vec<String> = options
                    .labels
                    .iter()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                if !labels.is_empty() {
                    let issue_path = self.repo_path(repo, &format!("/issues/{number}/labels"));
                    let _: Value = self
                        .client
                        .post_json(&issue_path, &json!({ "labels": labels }))
                        .await?;
                }
            }
            if !options.assignees.is_empty() {
                let assignees: Vec<String> = options
                    .assignees
                    .iter()
                    .map(|a| a.trim().to_string())
                    .filter(|a| !a.is_empty())
                    .collect();
                if !assignees.is_empty() {
                    // PATCH /issues/{n} also touches other issue fields, but
                    // sending only `assignees` leaves everything else intact.
                    let issue_path = self.repo_path(repo, &format!("/issues/{number}"));
                    let _: Value = self
                        .client
                        .patch_json(&issue_path, &json!({ "assignees": assignees }))
                        .await?;
                }
            }
            if !options.reviewers.is_empty() {
                let reviewers: Vec<String> = options
                    .reviewers
                    .iter()
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                    .collect();
                if !reviewers.is_empty() {
                    let path =
                        self.repo_path(repo, &format!("/pulls/{number}/requested_reviewers"));
                    let _: Value = self
                        .client
                        .post_json(&path, &json!({ "reviewers": reviewers }))
                        .await?;
                }
            }
            // Re-fetch so the returned PR reflects labels/assignees/reviewers.
            if let Ok(fresh) = self.view_payload(repo, number).await {
                return Ok(PrJson::from_api(&fresh));
            }
        }
        Ok(PrJson::from_api(&pr))
    }

    /// Edit a pull request: title/body/base via `PATCH /pulls/{n}`, labels and
    /// assignees via the issue resource, requested reviewers via
    /// `POST/DELETE /pulls/{n}/requested_reviewers`.
    pub async fn edit(
        &self,
        repo: &GitHubRepository,
        number: u64,
        update: &PrUpdateOptions,
    ) -> Result<PrJson, GitHubError> {
        Self::validate_number(number)?;
        if update.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "nothing to edit: pass at least one of --title, --body, --base, --assignees, --labels, --reviewers (or --add-reviewer/--remove-reviewer/--add-label/--remove-label/--add-assignee/--remove-assignee)"
                    .into(),
            });
        }
        if let Some(title) = update.title.as_deref() {
            if title.trim().is_empty() {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "pull request title cannot be empty".into(),
                });
            }
        }
        if let Some(base) = update.base.as_deref() {
            if base.trim().is_empty() {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "base branch cannot be empty".into(),
                });
            }
        }

        let mut body = Map::new();
        if let Some(title) = update.title.as_deref() {
            body.insert("title".into(), json!(title.trim()));
        }
        if let Some(desc) = update.body.as_deref() {
            body.insert("body".into(), json!(desc));
        }
        if let Some(base) = update.base.as_deref() {
            body.insert("base".into(), json!(base.trim()));
        }
        if !body.is_empty() {
            let _: Value = self
                .client
                .patch_json(&self.pr_path(repo, number), &Value::Object(body))
                .await?;
        }

        if let Some(labels) = &update.labels {
            let labels: Vec<String> = labels
                .iter()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            let path = self.repo_path(repo, &format!("/issues/{number}/labels"));
            let _: Value = self
                .client
                .put_json(&path, &json!({ "labels": labels }))
                .await?;
        }

        if let Some(assignees) = &update.assignees {
            let assignees: Vec<String> = assignees
                .iter()
                .map(|a| a.trim().to_string())
                .filter(|a| !a.is_empty())
                .collect();
            let path = self.repo_path(repo, &format!("/issues/{number}"));
            let _: Value = self
                .client
                .patch_json(&path, &json!({ "assignees": assignees }))
                .await?;
        }

        if let Some(reviewers) = &update.reviewers {
            let reviewers: Vec<String> = reviewers
                .iter()
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect();
            // Read the current requested reviewers first and propagate any
            // error: guessing an empty list would add reviewers on top of the
            // existing ones (or send redundant requests) after a failed read.
            let current: Vec<String> = self
                .view_payload(repo, number)
                .await?
                .requested_reviewers
                .iter()
                .map(|u| u.login.clone())
                .collect();
            let want_lower: Vec<String> = reviewers.iter().map(|r| r.to_lowercase()).collect();
            let to_remove: Vec<String> = current
                .iter()
                .filter(|c| !want_lower.contains(&c.to_lowercase()))
                .cloned()
                .collect();
            let current_lower: Vec<String> = current.iter().map(|c| c.to_lowercase()).collect();
            let to_add: Vec<String> = reviewers
                .iter()
                .filter(|r| !current_lower.contains(&r.to_lowercase()))
                .cloned()
                .collect();
            let path = self.repo_path(repo, &format!("/pulls/{number}/requested_reviewers"));
            if !to_add.is_empty() {
                let _: Value = self
                    .client
                    .post_json(&path, &json!({ "reviewers": to_add }))
                    .await?;
            }
            if !to_remove.is_empty() {
                self.client
                    .delete_with_body(&path, &json!({ "reviewers": to_remove }))
                    .await?;
            }
        }

        self.view(repo, number).await
    }

    /// Close a pull request (`PATCH /pulls/{n}` `{state: "closed"}`).
    pub async fn close(&self, repo: &GitHubRepository, number: u64) -> Result<PrJson, GitHubError> {
        self.set_state(repo, number, "closed").await
    }

    /// Reopen a closed pull request (`PATCH /pulls/{n}` `{state: "open"}`).
    pub async fn reopen(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<PrJson, GitHubError> {
        self.set_state(repo, number, "open").await
    }

    async fn set_state(
        &self,
        repo: &GitHubRepository,
        number: u64,
        state: &str,
    ) -> Result<PrJson, GitHubError> {
        Self::validate_number(number)?;
        let pr: GhPullRequestPayload = self
            .client
            .patch_json(&self.pr_path(repo, number), &json!({ "state": state }))
            .await?;
        Ok(PrJson::from_api(&pr))
    }
}

/// Percent-encode a git ref path (`feature/foo` → `feature%2Ffoo`) for
/// `/git/refs/heads/{encoded}` endpoints.
pub fn encode_branch_ref(branch: &str) -> String {
    branch
        .split('/')
        .map(urlencode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_and_sort_parsing() {
        assert_eq!(PrState::parse("open").unwrap(), PrState::Open);
        assert_eq!(PrState::parse("MERGED").unwrap(), PrState::Merged);
        assert_eq!(PrState::Merged.as_api_str(), "closed");
        assert_eq!(PrState::parse("all").unwrap(), PrState::All);
        assert!(PrState::parse("bogus").is_err());
        assert_eq!(PrSort::parse("popularity").unwrap(), PrSort::Popularity);
        assert_eq!(PrSort::Popularity.as_api_str(), "popularity");
        assert!(PrSort::parse("bogus").is_err());
        assert_eq!(PrDirection::parse("ASC").unwrap(), PrDirection::Asc);
        assert!(PrDirection::parse("sideways").is_err());
    }

    #[test]
    fn pr_json_maps_effective_state() {
        let mut pr = GhPullRequestPayload {
            number: 42,
            title: "T".into(),
            state: "open".into(),
            ..Default::default()
        };
        assert_eq!(PrJson::from_api(&pr).state, "open");
        pr.draft = true;
        assert_eq!(PrJson::from_api(&pr).state, "draft");
        pr.draft = false;
        pr.merged = true;
        assert_eq!(PrJson::from_api(&pr).state, "merged");
        pr.merged = false;
        pr.merged_at = Some("2026-01-01T00:00:00Z".into());
        assert_eq!(PrJson::from_api(&pr).state, "merged");
        pr.merged_at = None;
        pr.state = "closed".into();
        assert_eq!(PrJson::from_api(&pr).state, "closed");
    }

    #[test]
    fn update_options_empty_check() {
        let u = PrUpdateOptions::default();
        assert!(u.is_empty());
        let u = PrUpdateOptions {
            base: Some("dev".into()),
            ..Default::default()
        };
        assert!(!u.is_empty());
    }

    #[test]
    fn branch_ref_encoding() {
        assert_eq!(encode_branch_ref("feature/x"), "feature/x");
        assert_eq!(encode_branch_ref("my branch"), "my%20branch");
    }
}
