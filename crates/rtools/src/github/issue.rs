//! Issue operations on top of `GitHubClient`.
//!
//! All networking lives in `GitHubClient`; this layer validates inputs and
//! maps API payloads into stable domain results.

use serde::Serialize;
use serde_json::{json, Value};

use super::client::GitHubClient;
use super::error::GitHubError;
use super::repo::GitHubRepository;
use super::types::{GhIssue, GhLabel, GhMilestone, IssueJson};

/// State filter for `issue list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueState {
    Open,
    Closed,
    All,
}

impl IssueState {
    pub fn as_api_str(self) -> &'static str {
        match self {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
            IssueState::All => "all",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" => Ok(IssueState::Open),
            "closed" => Ok(IssueState::Closed),
            "all" => Ok(IssueState::All),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --state {other:?}; expected open|closed|all"),
            }),
        }
    }
}

/// Sort key for `issue list` (`--sort`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSort {
    Created,
    Updated,
    Comments,
}

impl IssueSort {
    pub fn as_api_str(self) -> &'static str {
        match self {
            IssueSort::Created => "created",
            IssueSort::Updated => "updated",
            IssueSort::Comments => "comments",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "created" => Ok(IssueSort::Created),
            "updated" => Ok(IssueSort::Updated),
            "comments" => Ok(IssueSort::Comments),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --sort {other:?}; expected created|updated|comments"),
            }),
        }
    }
}

/// Sort direction for `issue list` (`--direction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    pub fn as_api_str(self) -> &'static str {
        match self {
            SortDirection::Asc => "asc",
            SortDirection::Desc => "desc",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "asc" => Ok(SortDirection::Asc),
            "desc" => Ok(SortDirection::Desc),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --direction {other:?}; expected asc|desc"),
            }),
        }
    }
}

/// Options for `issue list`.
#[derive(Debug, Clone)]
pub struct IssueListOptions {
    pub state: IssueState,
    pub author: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    /// Milestone filter passed to the API: `*`, `none`, a number or a title.
    pub milestone: Option<String>,
    /// Issues created by this login.
    pub creator: Option<String>,
    /// Issues mentioning this login.
    pub mentioned: Option<String>,
    /// Sort key.
    pub sort: Option<IssueSort>,
    /// Sort direction.
    pub direction: Option<SortDirection>,
    /// Maximum items to return (applied after pagination).
    pub limit: usize,
    /// Page number, or `None` when paginating automatically.
    pub page: Option<u32>,
}

impl Default for IssueListOptions {
    fn default() -> Self {
        Self {
            state: IssueState::Open,
            author: None,
            assignee: None,
            labels: Vec::new(),
            milestone: None,
            creator: None,
            mentioned: None,
            sort: None,
            direction: None,
            limit: 30,
            page: None,
        }
    }
}

/// Options for `issue create`.
#[derive(Debug, Clone, Default)]
pub struct IssueCreateOptions {
    pub title: String,
    pub body: Option<String>,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub milestone: Option<u64>,
}

/// Options for `issue edit` (all optional; `None` = leave unchanged).
///
/// `labels` replaces the whole label set; `add_labels` / `remove_labels`
/// change it incrementally. The two styles are mutually exclusive.
#[derive(Debug, Clone, Default)]
pub struct IssueUpdate {
    pub title: Option<String>,
    pub body: Option<String>,
    pub state: Option<IssueState>,
    pub state_reason: Option<String>,
    pub labels: Option<Vec<String>>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub assignees: Option<Vec<String>>,
    pub milestone: Option<MilestoneUpdate>,
}

impl IssueUpdate {
    /// `--labels` (replace) cannot be combined with `--add-label` /
    /// `--remove-label` (additive).
    pub fn additive_conflict(&self) -> bool {
        self.labels.is_some() && (!self.add_labels.is_empty() || !self.remove_labels.is_empty())
    }
}

/// Milestone update: set a number, or clear it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MilestoneUpdate {
    Set(u64),
    Clear,
}

/// Response from `issue create`.
#[derive(Debug, Clone, Serialize)]
pub struct CreatedIssue {
    pub issue: IssueJson,
    pub url: String,
}

/// Response from a paginated list.
#[derive(Debug, Clone)]
pub struct IssueListResult {
    pub items: Vec<IssueJson>,
    pub total_returned: usize,
}

/// Result type filtered by `issue search` (`--type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchType {
    #[default]
    Issue,
    Pr,
}

impl SearchType {
    pub fn as_api_str(self) -> &'static str {
        match self {
            SearchType::Issue => "issue",
            SearchType::Pr => "pr",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "issue" => Ok(SearchType::Issue),
            "pr" | "pull-request" | "pull_request" | "pullrequest" => Ok(SearchType::Pr),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --type {other:?}; expected issue|pr"),
            }),
        }
    }
}

/// Close reason qualifier for `issue search` (`--reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchReason {
    Completed,
    NotPlanned,
}

impl SearchReason {
    pub fn as_api_str(self) -> &'static str {
        match self {
            SearchReason::Completed => "completed",
            SearchReason::NotPlanned => "not_planned",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitHubError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "completed" => Ok(SearchReason::Completed),
            "not_planned" => Ok(SearchReason::NotPlanned),
            other => Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --reason {other:?}; expected completed|not_planned"),
            }),
        }
    }
}

/// Options for `issue search`.
#[derive(Debug, Clone, Default)]
pub struct IssueSearchOptions {
    pub query: String,
    pub state: Option<IssueState>,
    /// Result type: issues (default) or pull requests.
    pub type_: SearchType,
    /// Close reason qualifier (`reason:completed|not_planned`).
    pub reason: Option<SearchReason>,
    pub limit: usize,
    pub page: Option<u32>,
}

/// Issue operations.
#[derive(Debug, Clone)]
pub struct IssueService {
    client: GitHubClient,
}

impl IssueService {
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

    fn issues_path(&self, repo: &GitHubRepository) -> String {
        self.repo_path(repo, "/issues")
    }

    fn issue_path(&self, repo: &GitHubRepository, number: u64) -> String {
        self.repo_path(repo, &format!("/issues/{number}"))
    }

    // ---- list -------------------------------------------------------------

    /// List issues for a repository.
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        options: &IssueListOptions,
    ) -> Result<Vec<IssueJson>, GitHubError> {
        let mut query: Vec<(String, String)> =
            vec![("state".into(), options.state.as_api_str().into())];
        if let Some(a) = options.author.as_deref().filter(|s| !s.is_empty()) {
            query.push(("creator".into(), a.to_string()));
        }
        if let Some(a) = options.assignee.as_deref().filter(|s| !s.is_empty()) {
            query.push(("assignee".into(), a.to_string()));
        }
        if !options.labels.is_empty() {
            query.push(("labels".into(), options.labels.join(",")));
        }
        if let Some(m) = options
            .milestone
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("milestone".into(), m.to_string()));
        }
        if let Some(c) = options
            .creator
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("creator".into(), c.to_string()));
        }
        if let Some(m) = options
            .mentioned
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("mentioned".into(), m.to_string()));
        }
        if let Some(sort) = options.sort {
            query.push(("sort".into(), sort.as_api_str().into()));
        }
        if let Some(dir) = options.direction {
            query.push(("direction".into(), dir.as_api_str().into()));
        }
        let per_page = if options.limit == 0 {
            100
        } else {
            options.limit.clamp(1, 100)
        };
        query.push(("per_page".into(), per_page.to_string()));

        let path = self.issues_path(repo);
        let issues: Vec<GhIssue> = if let Some(page) = options.page {
            let mut q = query;
            q.push(("page".into(), page.to_string()));
            let page_result = self.client.get_page::<GhIssue>(&path, &q).await?;
            let mut items = page_result.items;
            // `--page N --limit 0` returns the whole requested page.
            if options.limit > 0 {
                items.truncate(options.limit);
            }
            items
        } else {
            if options.limit == 0 || options.limit > per_page {
                // GitHub's `/issues` endpoint also returns pull requests (they
                // carry a `pull_request` object), so follow `Link` pagination
                // and filter afterwards; `limit` counts real issues.
                let max = if options.limit == 0 {
                    None
                } else {
                    Some(options.limit)
                };
                self.client.get_paginated(&path, &query, max).await?
            } else {
                // A small limit with no `page`: a single request is enough
                // unless the page ends up full of pull requests; in that case
                // fall back to full pagination so `limit` is still honoured.
                let mut q = query.clone();
                q.push(("page".into(), "1".into()));
                let page = self.client.get_page::<GhIssue>(&path, &q).await?;
                let has_more = page.next_page.is_some();
                let real = page
                    .items
                    .iter()
                    .filter(|i| i.pull_request.is_none())
                    .count();
                if !has_more || real >= options.limit {
                    page.items
                } else {
                    self.client
                        .get_paginated(&path, &query, Some(options.limit))
                        .await?
                }
            }
        };
        // GitHub's `/issues` endpoint also returns pull requests (they carry a
        // `pull_request` object); `search` already adds `is:issue`.
        let mut out: Vec<IssueJson> = issues
            .iter()
            .filter(|i| i.pull_request.is_none())
            .map(IssueJson::from_api)
            .collect();
        if options.limit > 0 && out.len() > options.limit {
            out.truncate(options.limit);
        }
        Ok(out)
    }

    // ---- view -------------------------------------------------------------

    /// Fetch a single issue.
    pub async fn view(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<IssueJson, GitHubError> {
        if number == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "issue number must be positive".into(),
            });
        }
        let issue: GhIssue = self
            .client
            .get_json(&self.issue_path(repo, number), &[])
            .await?;
        Ok(IssueJson::from_api(&issue))
    }

    // ---- create -----------------------------------------------------------

    /// Create a new issue.
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        options: &IssueCreateOptions,
    ) -> Result<CreatedIssue, GitHubError> {
        let title = options.title.trim();
        if title.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "issue title is required".into(),
            });
        }
        let mut body = json!({ "title": title });
        if let Some(text) = options.body.as_deref() {
            body["body"] = json!(text);
        }
        if !options.labels.is_empty() {
            body["labels"] = json!(options.labels);
        }
        if !options.assignees.is_empty() {
            body["assignees"] = json!(options.assignees);
        }
        if let Some(m) = options.milestone {
            body["milestone"] = json!(m);
        }
        let issue: GhIssue = self
            .client
            .post_json(&self.issues_path(repo), &body)
            .await?;
        let issue = IssueJson::from_api(&issue);
        Ok(CreatedIssue {
            url: issue.url.clone(),
            issue,
        })
    }

    // ---- edit -------------------------------------------------------------

    /// Edit an issue's title/body/state/labels/assignees/milestone.
    pub async fn edit(
        &self,
        repo: &GitHubRepository,
        number: u64,
        update: &IssueUpdate,
    ) -> Result<IssueJson, GitHubError> {
        if update.additive_conflict() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "--labels cannot be combined with --add-label/--remove-label; use either the replace form (--labels) or the additive form".into(),
            });
        }
        if update.title.is_none()
            && update.body.is_none()
            && update.state.is_none()
            && update.labels.is_none()
            && update.add_labels.is_empty()
            && update.remove_labels.is_empty()
            && update.assignees.is_none()
            && update.milestone.is_none()
        {
            return Err(GitHubError::Validation {
                status: 0,
                message: "nothing to edit: pass at least one of --title, --body, --labels, --add-label, --remove-label, --assignees, --milestone, --state, --state-reason".into(),
            });
        }
        if let Some(title) = update.title.as_deref() {
            if title.trim().is_empty() {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "issue title cannot be empty".into(),
                });
            }
        }
        let mut body = serde_json::Map::new();
        if let Some(title) = update.title.as_deref() {
            body.insert("title".into(), json!(title.trim()));
        }
        if let Some(text) = update.body.as_deref() {
            body.insert("body".into(), json!(text));
        }
        if let Some(reason) = update.state_reason.as_deref() {
            if update.state != Some(IssueState::Closed) {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "--state-reason is only valid with --state closed".into(),
                });
            }
            let allowed = ["completed", "not_planned"];
            if !allowed.contains(&reason) {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!(
                        "invalid --state-reason {reason:?}; expected completed|not_planned"
                    ),
                });
            }
        }
        if let Some(state) = update.state {
            body.insert("state".into(), json!(state.as_api_str()));
            if let Some(reason) = update.state_reason.as_deref() {
                body.insert("state_reason".into(), json!(reason));
            }
        }
        if let Some(labels) = update.labels.as_ref() {
            body.insert("labels".into(), json!(labels));
        }
        if !update.add_labels.is_empty() || !update.remove_labels.is_empty() {
            // Additive update: fetch the current label set, compute the target
            // set and replace it atomically with a single PATCH.
            let cleaned_add = clean_labels(&update.add_labels);
            let cleaned_remove = clean_labels(&update.remove_labels);
            if cleaned_add.is_empty() && cleaned_remove.is_empty() {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "at least one label is required".into(),
                });
            }
            let current = self.view(repo, number).await?;
            let mut next: Vec<String> = current.labels;
            for label in &cleaned_add {
                if !next.iter().any(|l| l.eq_ignore_ascii_case(label)) {
                    next.push(label.clone());
                }
            }
            next.retain(|l| !cleaned_remove.iter().any(|r| r.eq_ignore_ascii_case(l)));
            body.insert("labels".into(), json!(next));
        }
        if let Some(assignees) = update.assignees.as_ref() {
            body.insert("assignees".into(), json!(assignees));
        }
        if let Some(m) = update.milestone.as_ref() {
            match m {
                MilestoneUpdate::Set(n) => {
                    body.insert("milestone".into(), json!(n));
                }
                MilestoneUpdate::Clear => {
                    body.insert("milestone".into(), Value::Null);
                }
            }
        }
        let issue: GhIssue = self
            .client
            .patch_json(&self.issue_path(repo, number), &body)
            .await?;
        Ok(IssueJson::from_api(&issue))
    }

    // ---- close / reopen ---------------------------------------------------

    /// Close an issue. Returns the updated issue.
    pub async fn close(
        &self,
        repo: &GitHubRepository,
        number: u64,
        reason: Option<&str>,
    ) -> Result<IssueJson, GitHubError> {
        let mut body = serde_json::Map::new();
        body.insert("state".into(), json!("closed"));
        if let Some(r) = reason.map(str::trim).filter(|s| !s.is_empty()) {
            let allowed = ["completed", "not_planned"];
            if !allowed.contains(&r) {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!("invalid --reason {r:?}; expected completed|not_planned"),
                });
            }
            body.insert("state_reason".into(), json!(r));
        }
        let issue: GhIssue = self
            .client
            .patch_json(&self.issue_path(repo, number), &body)
            .await?;
        Ok(IssueJson::from_api(&issue))
    }

    /// Reopen an issue. Returns the updated issue.
    pub async fn reopen(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<IssueJson, GitHubError> {
        let body = json!({ "state": "open" });
        let issue: GhIssue = self
            .client
            .patch_json(&self.issue_path(repo, number), &body)
            .await?;
        Ok(IssueJson::from_api(&issue))
    }

    // ---- search -----------------------------------------------------------

    /// Search issues in a repository using GitHub's `/search/issues` API.
    pub async fn search(
        &self,
        repo: &GitHubRepository,
        options: &IssueSearchOptions,
    ) -> Result<Vec<IssueJson>, GitHubError> {
        let q = options.query.trim();
        if q.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "search query cannot be empty".into(),
            });
        }
        // Scope the query to the target repository. `is:issue` is only added
        // for issue searches; `--type pr` searches pull requests instead.
        let mut qualifiers = vec![format!("repo:{}/{}", repo.owner, repo.name)];
        match options.type_ {
            SearchType::Issue => qualifiers.push("is:issue".to_string()),
            SearchType::Pr => qualifiers.push("is:pr".to_string()),
        }
        if let Some(state) = options.state {
            qualifiers.push(format!("state:{}", state.as_api_str()));
        }
        if let Some(reason) = options.reason {
            qualifiers.push(format!("reason:{}", reason.as_api_str()));
        }
        let full_query = format!("{q} {}", qualifiers.join(" "));
        let per_page = if options.limit == 0 {
            100
        } else {
            options.limit.clamp(1, 100)
        };
        let query = vec![
            ("q".to_string(), full_query),
            ("per_page".to_string(), per_page.to_string()),
        ];
        let path = format!("{}/search/issues", self.client.api_base());
        let items: Vec<GhIssue> = if let Some(page) = options.page {
            let mut query = query;
            query.push(("page".to_string(), page.to_string()));
            let resp = self
                .client
                .get_json::<SearchIssuesResponse>(&path, &query)
                .await?;
            let mut items = resp.items;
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
            let mut all: Vec<GhIssue> = Vec::new();
            let mut page = 1u32;
            loop {
                let mut q = query.clone();
                q.push(("page".to_string(), page.to_string()));
                let resp = self
                    .client
                    .get_json::<SearchIssuesResponse>(&path, &q)
                    .await?;
                let count = resp.items.len();
                all.extend(resp.items);
                if count == 0 || (max.is_some() && all.len() >= max.unwrap()) || count < 100 {
                    break;
                }
                page += 1;
                if page > 1000 {
                    break;
                }
            }
            if let Some(max) = max {
                all.truncate(max);
            }
            all
        };
        // Pull requests are only filtered out when searching for issues;
        // `--type pr` returns them (and searches with `is:pr`).
        let want_pr = options.type_ == SearchType::Pr;
        Ok(if want_pr {
            items.iter().map(IssueJson::from_api).collect()
        } else {
            items
                .iter()
                .filter(|i| i.pull_request.is_none())
                .map(IssueJson::from_api)
                .collect()
        })
    }

    // ---- labels -----------------------------------------------------------

    /// Replace the issue's labels with `add_labels`.
    pub async fn label(
        &self,
        repo: &GitHubRepository,
        number: u64,
        labels: &[String],
    ) -> Result<IssueJson, GitHubError> {
        let labels = validated_labels(labels)?;
        let path = self.repo_path(repo, &format!("/issues/{number}/labels"));
        // POST adds the given labels to the ones already on the issue.
        let _: Vec<GhLabel> = self
            .client
            .post_json(&path, &json!({ "labels": labels }))
            .await?;
        self.view(repo, number).await
    }

    /// Replace the issue's label set with `labels` (removing any label that is
    /// not listed). Empty list clears all labels.
    pub async fn set_labels(
        &self,
        repo: &GitHubRepository,
        number: u64,
        labels: &[String],
    ) -> Result<IssueJson, GitHubError> {
        let path = self.repo_path(repo, &format!("/issues/{number}/labels"));
        self.client
            .send_no_content(reqwest::Method::DELETE, &path)
            .await?;
        let cleaned: Vec<String> = labels
            .iter()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if !cleaned.is_empty() {
            let _: Vec<GhLabel> = self
                .client
                .post_json(&path, &json!({ "labels": cleaned }))
                .await?;
        }
        self.view(repo, number).await
    }

    /// Remove `labels` from the issue. If `labels` is empty, remove all labels.
    pub async fn unlabel(
        &self,
        repo: &GitHubRepository,
        number: u64,
        labels: &[String],
    ) -> Result<IssueJson, GitHubError> {
        if labels.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "at least one label is required".into(),
            });
        }
        for label in labels {
            // Remove the label from *this issue* (the repository label itself
            // stays untouched): DELETE /repos/{owner}/{repo}/issues/{n}/labels/{name}.
            let path = self.repo_path(
                repo,
                &format!(
                    "/issues/{number}/labels/{}",
                    urlencode_path_segment(label.trim())
                ),
            );
            self.client
                .send_no_content(reqwest::Method::DELETE, &path)
                .await?;
        }
        self.view(repo, number).await
    }

    /// List labels available in the repository.
    pub async fn list_labels(
        &self,
        repo: &GitHubRepository,
        limit: usize,
    ) -> Result<Vec<super::types::LabelJson>, GitHubError> {
        let path = self.repo_path(repo, "/labels");
        let query = vec![("per_page".to_string(), "100".to_string())];
        let max = if limit == 0 { None } else { Some(limit) };
        let labels: Vec<GhLabel> = self.client.get_paginated(&path, &query, max).await?;
        Ok(labels
            .iter()
            .map(super::types::LabelJson::from_api)
            .collect())
    }

    /// Assign `assignees` (logins) to the issue. If `assignees` is non-empty,
    /// they are added to the existing set; an empty list is rejected here.
    pub async fn assign(
        &self,
        repo: &GitHubRepository,
        number: u64,
        assignees: &[String],
    ) -> Result<IssueJson, GitHubError> {
        if assignees.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "at least one assignee is required".into(),
            });
        }
        for login in assignees {
            let path = self.repo_path(repo, &format!("/issues/{number}/assignees"));
            let body = json!({ "assignees": [login] });
            let _: GhIssue = self.client.post_json(&path, &body).await?;
        }
        self.view(repo, number).await
    }

    /// Remove `assignees` from the issue.
    pub async fn unassign(
        &self,
        repo: &GitHubRepository,
        number: u64,
        assignees: &[String],
    ) -> Result<IssueJson, GitHubError> {
        if assignees.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "at least one assignee is required".into(),
            });
        }
        for login in assignees {
            let path = self.repo_path(repo, &format!("/issues/{number}/assignees"));
            let body = json!({ "assignees": [login] });
            self.client.delete_with_body(&path, &body).await?;
        }
        self.view(repo, number).await
    }

    /// Look up a milestone number by title (exact match).
    pub async fn resolve_milestone(
        &self,
        repo: &GitHubRepository,
        title: &str,
    ) -> Result<u64, GitHubError> {
        let path = self.repo_path(repo, "/milestones");
        let query = vec![
            ("state".to_string(), "all".to_string()),
            ("per_page".to_string(), "100".to_string()),
        ];
        let milestones: Vec<GhMilestone> = self.client.get_paginated(&path, &query, None).await?;
        milestones
            .iter()
            .find(|m| m.title == title)
            .and_then(|m| m.number)
            .ok_or_else(|| GitHubError::NotFound {
                status: 404,
                message: format!("milestone {title:?} not found"),
            })
    }

    /// Look up a milestone by numeric reference (`"3"`) or title.
    ///
    /// A purely numeric reference is taken as the milestone number directly
    /// when it exists (verified via `milestones(state=all)`); otherwise the
    /// exact title lookup is tried, so titles like `"2026"` still work.
    pub async fn resolve_milestone_ref(
        &self,
        repo: &GitHubRepository,
        reference: &str,
    ) -> Result<u64, GitHubError> {
        let reference = reference.trim();
        if let Ok(number) = reference.parse::<u64>() {
            // Try the number first; fall back to a title match if absent.
            if let Ok(m) = self.list_all_milestones(repo).await {
                if m.iter().any(|x| x.number == Some(number)) {
                    return Ok(number);
                }
            } else {
                return Ok(number);
            }
        }
        self.resolve_milestone(repo, reference).await
    }

    async fn list_all_milestones(
        &self,
        repo: &GitHubRepository,
    ) -> Result<Vec<GhMilestone>, GitHubError> {
        let path = self.repo_path(repo, "/milestones");
        let query = vec![
            ("state".to_string(), "all".to_string()),
            ("per_page".to_string(), "100".to_string()),
        ];
        self.client.get_paginated(&path, &query, None).await
    }

    /// List assignable users (`GET /repos/{owner}/{repo}/assignees`), used by
    /// the interactive wizard to offer Assignees suggestions.
    pub async fn list_assignees(
        &self,
        repo: &GitHubRepository,
        limit: usize,
    ) -> Result<Vec<String>, GitHubError> {
        let path = self.repo_path(repo, "/assignees");
        let query = vec![("per_page".to_string(), "100".to_string())];
        let max = if limit == 0 { None } else { Some(limit) };
        let users: Vec<super::types::GhUser> =
            self.client.get_paginated(&path, &query, max).await?;
        Ok(users.into_iter().map(|u| u.login).collect())
    }
}

/// GitHub search/issues envelope.
#[derive(Debug, Clone, Default, serde::Deserialize)]
struct SearchIssuesResponse {
    #[serde(default)]
    items: Vec<GhIssue>,
}

fn clean_labels(labels: &[String]) -> Vec<String> {
    labels
        .iter()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn validated_labels(labels: &[String]) -> Result<Vec<String>, GitHubError> {
    let cleaned = clean_labels(labels);
    if cleaned.is_empty() {
        return Err(GitHubError::Validation {
            status: 0,
            message: "at least one label is required".into(),
        });
    }
    Ok(cleaned)
}

/// Percent-encode a single URL path segment (labels can contain `/` or spaces).
pub fn urlencode_path_segment(segment: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            byte => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_parsing() {
        assert_eq!(IssueState::parse("open").unwrap(), IssueState::Open);
        assert_eq!(IssueState::parse("CLOSED").unwrap(), IssueState::Closed);
        assert_eq!(IssueState::parse("all").unwrap(), IssueState::All);
        assert!(IssueState::parse("bogus").is_err());
    }

    #[test]
    fn urlencode_segment_handles_slashes_and_spaces() {
        assert_eq!(
            urlencode_path_segment("good first issue"),
            "good%20first%20issue"
        );
        assert_eq!(urlencode_path_segment("a/b"), "a%2Fb");
        assert_eq!(urlencode_path_segment("bug"), "bug");
    }
}
