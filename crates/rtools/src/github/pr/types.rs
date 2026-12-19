//! GitHub Pull Request payloads and the stable `--json` shapes.
//!
//! Raw API models (`GhPullRequestPayload`, `GhPrFile`, `GhPrCommit`, `GhRef`)
//! tolerate unknown fields and nullable GitHub fields. The `Pr*Json` report
//! types are the stable machine-readable contract.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::github::error::GitHubError;
use crate::github::types::{GhLabel, GhMilestone, GhUser};

// ---------------------------------------------------------------------------
// Raw API models
// ---------------------------------------------------------------------------

/// `head` / `base` branch reference of a pull request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub r#ref: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<GhUser>,
}

/// GitHub pull request object (`GET /repos/{o}/{r}/pulls/{n}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPullRequestPayload {
    #[serde(default)]
    pub number: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub merged: bool,
    #[serde(default)]
    pub merged_at: Option<String>,
    #[serde(default)]
    pub merge_commit_sha: Option<String>,
    #[serde(default)]
    pub user: Option<GhUser>,
    #[serde(default)]
    pub assignees: Vec<GhUser>,
    #[serde(default)]
    pub assignee: Option<GhUser>,
    #[serde(default)]
    pub requested_reviewers: Vec<GhUser>,
    #[serde(default)]
    pub requested_teams: Vec<Value>,
    #[serde(default)]
    pub labels: Vec<GhLabel>,
    #[serde(default)]
    pub milestone: Option<GhMilestone>,
    #[serde(default)]
    pub head: Option<GhPrRef>,
    #[serde(default)]
    pub base: Option<GhPrRef>,
    #[serde(default)]
    pub comments: Option<u64>,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default)]
    pub changed_files: Option<u64>,
    #[serde(default)]
    pub commits: Option<u64>,
    #[serde(default)]
    pub mergeable: Option<bool>,
    #[serde(default)]
    pub mergeable_state: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub closed_at: Option<String>,
}

/// GitHub pull request file (`GET /repos/{o}/{r}/pulls/{n}/files`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrFile {
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub changes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_filename: Option<String>,
}

/// A commit as returned by `GET /repos/{o}/{r}/pulls/{n}/commits`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrCommit {
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub commit: GhPrCommitDetail,
    #[serde(default)]
    pub author: Option<GhUser>,
    #[serde(default)]
    pub committer: Option<GhUser>,
    #[serde(default)]
    pub parents: Vec<GhPrCommitParent>,
}

/// The git-level part of a commit.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrCommitDetail {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub author: Option<GhPrCommitPerson>,
    #[serde(default)]
    pub committer: Option<GhPrCommitPerson>,
}

/// Author/committer identity embedded in a commit.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrCommitPerson {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
}

/// Parent commit reference.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrCommitParent {
    #[serde(default)]
    pub sha: String,
}

/// Reviewer login referenced by a review request.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhReviewerRequest {
    #[serde(default)]
    pub login: String,
}

// ---------------------------------------------------------------------------
// State / sort enums
// ---------------------------------------------------------------------------

/// State filter for `pr list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Closed,
    Merged,
    All,
}

impl PrState {
    /// Query value sent to `GET /repos/{o}/{r}/pulls?state=...`.
    ///
    /// GitHub only accepts `open|closed|all`; `merged` fetches `closed` and
    /// filters client-side (`merged_at != null`).
    pub fn as_api_str(self) -> &'static str {
        match self {
            PrState::Open => "open",
            PrState::Closed => "closed",
            PrState::Merged => "closed",
            PrState::All => "all",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" => Ok(PrState::Open),
            "closed" => Ok(PrState::Closed),
            "merged" => Ok(PrState::Merged),
            "all" => Ok(PrState::All),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --state {other:?}; expected open|closed|merged|all"),
            }),
        }
    }
}

/// Sort key for `pr list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrSort {
    Created,
    Updated,
    Popularity,
}

impl PrSort {
    pub fn as_api_str(self) -> &'static str {
        match self {
            PrSort::Created => "created",
            PrSort::Updated => "updated",
            PrSort::Popularity => "popularity",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "created" => Ok(PrSort::Created),
            "updated" => Ok(PrSort::Updated),
            "popularity" | "popular" => Ok(PrSort::Popularity),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --sort {other:?}; expected created|updated|popularity"),
            }),
        }
    }
}

/// Direction for `pr list` (`--direction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrDirection {
    Asc,
    Desc,
}

impl PrDirection {
    pub fn as_api_str(self) -> &'static str {
        match self {
            PrDirection::Asc => "asc",
            PrDirection::Desc => "desc",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "asc" => Ok(PrDirection::Asc),
            "desc" => Ok(PrDirection::Desc),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --direction {other:?}; expected asc|desc"),
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Stable output shapes (`--json`)
// ---------------------------------------------------------------------------

/// Effective PR state: `open`, `draft`, `closed`, `merged`.
pub fn effective_pr_state(pr: &GhPullRequestPayload) -> String {
    if pr.merged || pr.merged_at.is_some() {
        "merged".to_string()
    } else if pr.state == "closed" {
        "closed".to_string()
    } else if pr.draft {
        "draft".to_string()
    } else if pr.state.is_empty() {
        "open".to_string()
    } else {
        pr.state.clone()
    }
}

/// Stable JSON shape for a pull request.
///
/// `state` is the effective state (`open` / `draft` / `closed` / `merged`);
/// `raw_state` is GitHub's own `open|closed` value and `draft` the draft flag.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrJson {
    pub number: u64,
    pub title: String,
    /// Effective state: `open` | `draft` | `closed` | `merged`.
    pub state: String,
    /// GitHub's raw state: `open` | `closed`.
    pub raw_state: String,
    pub draft: bool,
    pub merged: bool,
    pub author: String,
    pub head: String,
    pub base: String,
    pub head_sha: String,
    pub assignees: Vec<String>,
    /// Currently requested reviewers (logins).
    pub reviewers: Vec<String>,
    /// Currently requested reviewer teams (slugs).
    pub reviewer_teams: Vec<String>,
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
    pub comments: u64,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    /// Number of commits as reported by the PR payload, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits: Option<u64>,
    /// `true` / `false` / `null` (GitHub has not computed mergeability yet).
    pub mergeable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mergeable_state: Option<String>,
    pub url: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_commit_sha: Option<String>,
    pub body: String,
}

impl PrJson {
    pub fn from_api(pr: &GhPullRequestPayload) -> Self {
        let assignees = if !pr.assignees.is_empty() {
            pr.assignees.iter().map(|u| u.login.clone()).collect()
        } else {
            pr.assignee.iter().map(|u| u.login.clone()).collect()
        };
        let reviewer_teams: Vec<String> = pr
            .requested_teams
            .iter()
            .filter_map(|t| {
                t.get("slug")
                    .and_then(|s| s.as_str())
                    .or_else(|| t.get("name").and_then(|s| s.as_str()))
                    .map(str::to_string)
            })
            .collect();
        let head_ref = pr.head.as_ref();
        let base_ref = pr.base.as_ref();
        Self {
            number: pr.number,
            title: pr.title.clone(),
            state: effective_pr_state(pr),
            raw_state: if pr.state.is_empty() {
                "open".to_string()
            } else {
                pr.state.clone()
            },
            draft: pr.draft,
            merged: pr.merged || pr.merged_at.is_some(),
            author: pr
                .user
                .as_ref()
                .map(|u| u.login.clone())
                .unwrap_or_default(),
            head: head_ref.map(|r| r.r#ref.clone()).unwrap_or_default(),
            base: base_ref.map(|r| r.r#ref.clone()).unwrap_or_default(),
            head_sha: head_ref.map(|r| r.sha.clone()).unwrap_or_default(),
            assignees,
            reviewers: pr
                .requested_reviewers
                .iter()
                .map(|u| u.login.clone())
                .collect(),
            reviewer_teams,
            labels: pr.labels.iter().map(|l| l.name.clone()).collect(),
            milestone: pr.milestone.as_ref().map(|m| m.title.clone()),
            comments: pr.comments.unwrap_or(0),
            additions: pr.additions.unwrap_or(0),
            deletions: pr.deletions.unwrap_or(0),
            changed_files: pr.changed_files.unwrap_or(0),
            commits: pr.commits,
            mergeable: pr.mergeable,
            mergeable_state: pr.mergeable_state.clone(),
            url: pr.html_url.clone(),
            created_at: pr.created_at.clone(),
            updated_at: pr.updated_at.clone(),
            closed_at: pr.closed_at.clone(),
            merged_at: pr.merged_at.clone(),
            merge_commit_sha: pr.merge_commit_sha.clone(),
            body: pr.body.clone().unwrap_or_default(),
        }
    }
}

/// Response envelope for `pr list` (`{ repository, count, items }`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrListJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<PrJson>,
}

/// Response envelope for `pr view` / `create` / `edit` / `close` / `reopen` /
/// `ready` / `draft`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrDetailJson {
    pub repository: String,
    pub pull_request: PrJson,
}

/// A file entry in `pr files`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrFileJson {
    pub filename: String,
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
    pub changes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_filename: Option<String>,
}

impl PrFileJson {
    pub fn from_api(f: &GhPrFile) -> Self {
        Self {
            filename: f.filename.clone(),
            status: if f.status.is_empty() {
                "modified".to_string()
            } else {
                f.status.clone()
            },
            additions: f.additions,
            deletions: f.deletions,
            changes: f.changes,
            previous_filename: f.previous_filename.clone(),
        }
    }
}

/// Response envelope for `pr files`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrFilesJson {
    pub repository: String,
    pub pull_request: u64,
    pub count: usize,
    pub total_additions: u64,
    pub total_deletions: u64,
    pub items: Vec<PrFileJson>,
}

/// A commit entry in `pr commits`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrCommitJson {
    pub sha: String,
    pub title: String,
    pub message: String,
    pub author_name: String,
    pub author_email: String,
    pub author_login: Option<String>,
    pub date: Option<String>,
    pub url: Option<String>,
}

impl PrCommitJson {
    pub fn from_api(repo: &str, c: &GhPrCommit) -> Self {
        let message = c.commit.message.clone();
        let title = message
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let author_name = c
            .commit
            .author
            .as_ref()
            .and_then(|a| a.name.clone())
            .or_else(|| c.author.as_ref().map(|u| u.login.clone()))
            .unwrap_or_default();
        let author_email = c
            .commit
            .author
            .as_ref()
            .and_then(|a| a.email.clone())
            .unwrap_or_default();
        let date = c
            .commit
            .author
            .as_ref()
            .and_then(|a| a.date.clone())
            .or_else(|| c.commit.committer.as_ref().and_then(|a| a.date.clone()));
        Self {
            sha: c.sha.clone(),
            title,
            message,
            author_name,
            author_email,
            author_login: c.author.as_ref().map(|u| u.login.clone()),
            date,
            url: if c.sha.is_empty() {
                None
            } else {
                Some(format!("https://github.com/{repo}/commit/{}", c.sha))
            },
        }
    }
}

/// Response envelope for `pr commits`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrCommitsJson {
    pub repository: String,
    pub pull_request: u64,
    pub count: usize,
    pub items: Vec<PrCommitJson>,
}

/// Response envelope for `pr diff`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrDiffJson {
    pub repository: String,
    pub pull_request: u64,
    pub files: usize,
    pub patch: String,
    pub truncated: bool,
    pub max_bytes: u64,
}

// ---------------------------------------------------------------------------
// Reviews
// ---------------------------------------------------------------------------

/// A review comment reported by the GitHub API.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrReviewComment {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u64>,
    #[serde(default)]
    pub original_line: Option<u64>,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub user: Option<GhUser>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub pull_request_review_id: Option<u64>,
}

/// GitHub review object (`GET /repos/{o}/{r}/pulls/{n}/reviews`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhPrReview {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub user: Option<GhUser>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub submitted_at: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub commit_id: Option<String>,
}

/// A review comment anchored to a file and line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrReviewCommentJson {
    pub id: Option<u64>,
    pub path: String,
    pub line: Option<u64>,
    pub side: Option<String>,
    pub body: String,
    pub author: String,
    pub created_at: Option<String>,
    pub url: Option<String>,
}

impl PrReviewCommentJson {
    pub fn from_api(c: &GhPrReviewComment) -> Self {
        Self {
            id: c.id,
            path: c.path.clone().unwrap_or_default(),
            line: c.line.or(c.original_line),
            side: c.side.clone(),
            body: c.body.clone(),
            author: c.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
            created_at: c.created_at.clone(),
            url: c.html_url.clone(),
        }
    }
}

/// Stable JSON shape for a review.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrReviewJson {
    pub id: Option<u64>,
    pub author: String,
    /// `APPROVED` | `CHANGES_REQUESTED` | `COMMENTED` | `PENDING` | `DISMISSED`.
    pub state: String,
    pub body: String,
    pub submitted_at: Option<String>,
    pub url: Option<String>,
    pub commit_id: Option<String>,
}

impl PrReviewJson {
    pub fn from_api(r: &GhPrReview) -> Self {
        Self {
            id: r.id,
            author: r.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
            state: r
                .state
                .clone()
                .unwrap_or_else(|| "COMMENTED".to_string())
                .to_uppercase(),
            body: r.body.clone().unwrap_or_default(),
            submitted_at: r.submitted_at.clone(),
            url: r.html_url.clone(),
            commit_id: r.commit_id.clone(),
        }
    }
}

/// Response envelope for `pr reviews`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrReviewsJson {
    pub repository: String,
    pub pull_request: u64,
    pub count: usize,
    pub items: Vec<PrReviewJson>,
    pub comments: Vec<PrReviewCommentJson>,
}

/// Review event for `pr review`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewEvent {
    pub fn as_api_str(self) -> &'static str {
        match self {
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            ReviewEvent::Comment => "COMMENT",
        }
    }
}

/// Result of `pr review`: the review that was created.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrReviewCreatedJson {
    pub repository: String,
    pub pull_request: u64,
    pub review: PrReviewJson,
    pub comments: Vec<PrReviewCommentJson>,
}

// ---------------------------------------------------------------------------
// Checks / status
// ---------------------------------------------------------------------------

/// A check run (`GET /repos/{o}/{r}/commits/{ref}/check-runs`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhCheckRun {
    #[serde(default)]
    pub id: Option<u64>,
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
    pub html_url: Option<String>,
    #[serde(default)]
    pub details_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Value>,
}

/// `GET /repos/{o}/{r}/commits/{ref}/check-runs` envelope.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GhCheckRunsResponse {
    #[serde(default)]
    pub total_count: u64,
    #[serde(default)]
    pub check_runs: Vec<GhCheckRun>,
}

/// A commit status (`GET /repos/{o}/{r}/commits/{ref}/status` → `statuses`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhCommitStatus {
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub target_url: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// `GET /repos/{o}/{r}/commits/{ref}/status` envelope.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GhCombinedStatus {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub statuses: Vec<GhCommitStatus>,
}

/// One CI check entry (a check run or a commit status).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PrCheckJson {
    /// `check_run` or `status`.
    pub kind: String,
    pub name: String,
    /// Raw GitHub status/state (`queued`, `in_progress`, `completed`,
    /// `success`, `pending`, `failure`, `error`, ...).
    pub state: String,
    /// Check-run conclusion (`success`, `failure`, `cancelled`, `skipped`,
    /// `timed_out`, `action_required`, `neutral`, `stale`, ...) or `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    /// Normalized display state: `queued`, `in_progress`, `success`,
    /// `failure`, `cancelled`, `skipped`, `pending`, `neutral`, `timed_out`,
    /// `action_required`, `stale`, `error`, `completed`.
    pub normalized_state: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Response envelope for `pr checks` / `pr status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrChecksJson {
    pub repository: String,
    pub pull_request: u64,
    pub head_sha: String,
    /// Overall verdict: `success` | `failure` | `pending` | `mixed` | `none`.
    pub overall_state: String,
    pub total: usize,
    pub check_runs: Vec<PrCheckJson>,
    pub statuses: Vec<PrCheckJson>,
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

/// Merge strategy for `pr merge --method`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn as_api_str(self) -> &'static str {
        match self {
            MergeMethod::Merge => "merge",
            MergeMethod::Squash => "squash",
            MergeMethod::Rebase => "rebase",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "merge" => Ok(MergeMethod::Merge),
            "squash" => Ok(MergeMethod::Squash),
            "rebase" => Ok(MergeMethod::Rebase),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --method {other:?}; expected merge|squash|rebase"),
            }),
        }
    }
}

/// Response envelope for `pr merge`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrMergeJson {
    pub repository: String,
    pub pull_request: u64,
    pub merged: bool,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Whether the remote head branch was deleted (`--delete-branch`).
    pub branch_deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_branch: Option<String>,
    /// Whether auto-merge was enabled / disabled by this call.
    pub auto_merge_enabled: bool,
    pub auto_merge_disabled: bool,
}

/// Response envelope for auto-merge enable/disable (GraphQL).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrAutoMergeJson {
    pub repository: String,
    pub pull_request: u64,
    pub auto_merge_enabled: bool,
    pub auto_merge_disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
