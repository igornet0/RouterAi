//! GitHub REST API payloads (Issues, Comments, Labels, Milestones) plus the
//! stable JSON output shapes documented for `--json`.
//!
//! The API models tolerate unknown fields (GitHub adds fields regularly) and
//! treat nullable GitHub fields as `Option`. The report types are the stable
//! machine-readable contract.

use serde::{Deserialize, Serialize};

/// Minimal GitHub user object.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhUser {
    #[serde(default)]
    pub login: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
}

/// GitHub label object.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhLabel {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// GitHub milestone object.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhMilestone {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_issues: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_issues: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
}

/// GitHub pull-request marker embedded in an issue payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhPullRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
}

/// GitHub issue object.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhIssue {
    pub number: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    #[serde(default)]
    pub user: Option<GhUser>,
    #[serde(default)]
    pub assignees: Vec<GhUser>,
    #[serde(default)]
    pub assignee: Option<GhUser>,
    #[serde(default)]
    pub labels: Vec<GhLabel>,
    #[serde(default)]
    pub milestone: Option<GhMilestone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comments: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<GhPullRequest>,
}

/// GitHub issue comment object.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub user: Option<GhUser>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Stable output shapes (`--json`)
// ---------------------------------------------------------------------------

/// Stable JSON shape for an issue (used by list/view/create/edit/close/reopen).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueJson {
    pub number: u64,
    pub title: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    pub author: String,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub body: String,
    pub url: String,
    pub is_pull_request: bool,
}

impl IssueJson {
    pub fn from_api(issue: &GhIssue) -> Self {
        let assignees = if !issue.assignees.is_empty() {
            issue.assignees.iter().map(|u| u.login.clone()).collect()
        } else {
            issue.assignee.iter().map(|u| u.login.clone()).collect()
        };
        Self {
            number: issue.number,
            title: issue.title.clone(),
            state: issue.state.clone(),
            state_reason: issue.state_reason.clone(),
            author: issue
                .user
                .as_ref()
                .map(|u| u.login.clone())
                .unwrap_or_default(),
            assignees,
            labels: issue.labels.iter().map(|l| l.name.clone()).collect(),
            milestone: issue.milestone.as_ref().map(|m| m.title.clone()),
            created_at: issue.created_at.clone(),
            updated_at: issue.updated_at.clone(),
            closed_at: issue.closed_at.clone(),
            body: issue.body.clone().unwrap_or_default(),
            url: issue.html_url.clone(),
            is_pull_request: issue.pull_request.is_some(),
        }
    }
}

/// Stable JSON shape for a comment.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommentJson {
    pub id: Option<u64>,
    pub author: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub body: String,
    pub url: Option<String>,
}

impl CommentJson {
    pub fn from_api(c: &GhComment) -> Self {
        Self {
            id: c.id,
            author: c.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
            created_at: c.created_at.clone(),
            updated_at: c.updated_at.clone(),
            body: c.body.clone(),
            url: c.html_url.clone(),
        }
    }
}

/// Stable JSON shape for a label.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LabelJson {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}

impl LabelJson {
    pub fn from_api(l: &GhLabel) -> Self {
        Self {
            name: l.name.clone(),
            color: l.color.clone(),
            description: l.description.clone(),
        }
    }
}

/// Stable JSON shape for a milestone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MilestoneJson {
    pub number: u64,
    pub title: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_on: Option<String>,
    pub open_issues: u64,
    pub closed_issues: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl MilestoneJson {
    pub fn from_api(m: &GhMilestone) -> Self {
        Self {
            number: m.number.unwrap_or(0),
            title: m.title.clone(),
            state: m.state.clone().unwrap_or_else(|| "open".to_string()),
            description: m.description.clone(),
            due_on: m.due_on.clone(),
            open_issues: m.open_issues.unwrap_or(0),
            closed_issues: m.closed_issues.unwrap_or(0),
            created_at: m.created_at.clone(),
            updated_at: m.updated_at.clone(),
            closed_at: m.closed_at.clone(),
            url: m.html_url.clone(),
        }
    }
}

/// Response envelope for `milestone list` (`{ "repository", "count", "items" }`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestoneListJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<MilestoneJson>,
}

/// Response envelope for `milestone view` / `create` / `edit`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MilestoneResultJson {
    pub repository: String,
    pub milestone: MilestoneJson,
}

/// Response envelope for `label view` / `create` / `edit`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelResultJson {
    pub repository: String,
    pub label: LabelJson,
}

/// Response envelope for `milestone delete` / `label delete`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletedJson {
    pub repository: String,
    pub deleted: String,
}

/// Response envelope for issue list/search (`{ "items": [...], "count": N }`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueListJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<IssueJson>,
}

/// Response envelope for issue view (`issue` + `comments`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueDetailJson {
    pub repository: String,
    pub issue: IssueJson,
    pub comments: Vec<CommentJson>,
}

/// Response envelope for `issue comment` (`{ "repository": ..., "issue": N, "comment": ... }`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueCommentJson {
    pub repository: String,
    pub issue: u64,
    pub comment: CommentJson,
}

/// Response envelope for `issue comments` (`{ "issue": N, "items": [...] }`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommentListJson {
    pub repository: String,
    pub issue: u64,
    pub count: usize,
    pub items: Vec<CommentJson>,
}

/// Response envelope for `issue label` / `issue unlabel` / `issue assign` /
/// `issue unassign` / `issue edit` / `issue comments`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueResultJson {
    pub repository: String,
    pub issue: IssueJson,
}

/// Response envelope for `issue labels`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LabelListJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<LabelJson>,
}

/// Response envelope for `issue close` / `issue reopen` (issue + success flag).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueStateJson {
    pub repository: String,
    pub changed: bool,
    pub issue: IssueJson,
}
