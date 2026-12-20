//! `rtools git pr ...` — GitHub Pull Request management CLI.
//!
//! This module only parses arguments and routes them: every network call goes
//! through [`crate::github::pr::PullRequestService`] (which uses the shared
//! [`crate::github::GitHubClient`]) and output is rendered by
//! [`OutputFormatter`].
//!
//! Families:
//!   * view: `list`, `view`, `diff`, `commits`, `files`, `reviews`, `checks`,
//!     `status`;
//!   * create/edit: `create` (interactive wizard when `--title` is omitted),
//!     `edit`, `close`, `reopen`, `ready`, `draft`;
//!   * review: `review` (approve / request-changes / comment / inline);
//!   * merge: `merge` (always confirms before touching GitHub).

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::github::{
    effective_repo, open_session, prompt_multi_select, prompt_single_select, read_comment_text,
    read_description, read_line_from, read_text_file, with_runtime, Choice, IssueCommonArgs,
    Session, WizardChoices,
};
use crate::github::pr::{
    MergeMethod, PrAutoMergeJson, PrChecksJson, PrCommitsJson, PrCreateOptions, PrDetailJson,
    PrDiffJson, PrDirection, PrFilesJson, PrInlineComment, PrListJson, PrListOptions, PrMergeJson,
    PrReviewOptions, PrSort, PrState, PrUpdateOptions, PullRequestService, ReviewEvent,
};
use crate::github::{GhRepo, IssueService, IssueState, MilestoneService, OutputFormatter};

/// `rtools git pr` subcommands.
#[derive(Debug, Subcommand)]
pub enum PrCmd {
    /// List pull requests in the repository (default: open).
    List(PrListArgs),
    /// View a single pull request.
    View(PrNumberArgs),
    /// Show the unified diff of a pull request.
    Diff(PrDiffArgs),
    /// List commits in a pull request.
    Commits(PrListPageArgs),
    /// List files changed in a pull request.
    Files(PrListPageArgs),
    /// Create a pull request (interactive when --title is omitted; never pushes).
    Create(PrCreateArgs),
    /// Edit a pull request's title, body, base branch, labels, assignees or reviewers.
    Edit(PrEditArgs),
    /// Close a pull request.
    Close(PrNumberArgs),
    /// Reopen a closed pull request.
    Reopen(PrNumberArgs),
    /// Mark a draft pull request as ready for review.
    Ready(PrNumberArgs),
    /// Convert a pull request to draft.
    Draft(PrNumberArgs),
    /// List reviews and inline review comments of a pull request.
    Reviews(PrNumberArgs),
    /// Submit a review (approve, request changes, comment, or inline comment).
    Review(PrReviewArgs),
    /// Show CI check runs and commit statuses for the PR head commit.
    Checks(PrChecksArgs),
    /// Alias of `checks`: overall CI status for the PR head commit.
    Status(PrChecksArgs),
    /// Merge a pull request (asks for explicit confirmation; can enable/disable auto-merge).
    Merge(PrMergeArgs),
}

/// Shared flags for every `pr` subcommand.
#[derive(Debug, Args, Clone)]
pub struct PrCommonArgs {
    /// Target repository as `owner/repo` (defaults to the Git remote).
    #[arg(long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
    /// Override the GitHub REST API base URL.
    #[arg(long, value_name = "URL", env = "GITHUB_API_URL")]
    pub api_url: Option<String>,
    /// Disable ANSI colors in text output.
    #[arg(long)]
    pub no_color: bool,
    #[command(flatten)]
    pub common: crate::cli::CommonArgs,
}

impl PrCommonArgs {
    /// Apply the global `rtools git --repo` when no subcommand-level `--repo`
    /// was given.
    pub fn set_global_repo(&mut self, global_repo: Option<&str>) {
        self.repo = effective_repo(self.repo.as_ref(), global_repo);
    }

    /// Open a session for a subcommand that also accepts the `--json`
    /// shorthand (converted to `--format json`). Returns the exit code on
    /// setup failure instead of terminating so every path is testable.
    pub(crate) async fn session_with_json(&self, json: bool) -> Result<Session, ExitCode> {
        let mut github = self.to_issue_common();
        if json && github.common.format == "text" {
            github.common.format = "json".to_string();
        }
        match open_session(&github, false).await {
            Ok((session, _)) => Ok(session),
            Err((code, msg, quiet)) => {
                if !quiet && !msg.is_empty() {
                    eprintln!("error: {msg}");
                }
                Err(code)
            }
        }
    }

    fn to_issue_common(&self) -> IssueCommonArgs {
        IssueCommonArgs {
            repo: self.repo.clone(),
            api_url: self.api_url.clone(),
            no_color: self.no_color,
            common: self.common.clone(),
        }
    }
}

/// Shared `--json` shorthand for read-only PR subcommands.
#[derive(Debug, Args, Clone, Default)]
pub struct PrJsonArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
}

/// `pr list` arguments.
#[derive(Debug, Args)]
pub struct PrListArgs {
    /// State filter: open | closed | merged | all.
    #[arg(long, default_value = "open")]
    pub state: String,
    /// Filter by author login.
    #[arg(long, value_name = "LOGIN")]
    pub author: Option<String>,
    /// Filter by assignee login.
    #[arg(long, value_name = "LOGIN")]
    pub assignee: Option<String>,
    /// Filter by requested reviewer login.
    #[arg(long, value_name = "LOGIN")]
    pub reviewer: Option<String>,
    /// Filter by base branch.
    #[arg(long)]
    pub base: Option<String>,
    /// Filter by head branch.
    #[arg(long)]
    pub head: Option<String>,
    /// Filter by label (repeatable or comma-separated; all must be present).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub label: Vec<String>,
    /// Only draft pull requests.
    #[arg(long)]
    pub draft: bool,
    /// Sort key: created | updated | popularity.
    #[arg(long)]
    pub sort: Option<String>,
    /// Sort direction: asc | desc.
    #[arg(long)]
    pub direction: Option<String>,
    /// Maximum number of pull requests to return (0 = all).
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr view` / `pr close` / `pr reopen` / `pr ready` / `pr draft` /
/// `pr reviews` arguments.
#[derive(Debug, Args)]
pub struct PrNumberArgs {
    /// Pull request number.
    pub number: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr diff` arguments.
#[derive(Debug, Args)]
pub struct PrDiffArgs {
    /// Pull request number.
    pub number: u64,
    /// Maximum patch bytes to output (0 = unlimited).
    #[arg(long, default_value_t = 1_048_576)]
    pub max_bytes: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr commits` / `pr files` arguments.
#[derive(Debug, Args)]
pub struct PrListPageArgs {
    /// Pull request number.
    pub number: u64,
    /// Maximum items to return (0 = all).
    #[arg(long, default_value_t = 0)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr create` arguments.
#[derive(Debug, Args)]
pub struct PrCreateArgs {
    /// Pull request title. When omitted, prompts interactively (TTY only).
    #[arg(long)]
    pub title: Option<String>,
    /// Pull request body (Markdown).
    #[arg(long)]
    pub body: Option<String>,
    /// Read the body from a file.
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<PathBuf>,
    /// Existing remote head branch (never pushed automatically).
    #[arg(long, value_name = "BRANCH")]
    pub head: Option<String>,
    /// Base branch the pull request targets (default: repository default branch).
    #[arg(long, value_name = "BRANCH")]
    pub base: Option<String>,
    /// Create the pull request as a draft.
    #[arg(long)]
    pub draft: bool,
    /// Requested reviewer logins (repeatable or comma-separated).
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub reviewers: Vec<String>,
    /// Assignee logins (repeatable or comma-separated).
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub assignees: Vec<String>,
    /// Labels (repeatable or comma-separated).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub labels: Vec<String>,
    /// Milestone number or title.
    #[arg(long, value_name = "MILESTONE")]
    pub milestone: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr edit` arguments.
#[derive(Debug, Args)]
pub struct PrEditArgs {
    /// Pull request number.
    pub number: u64,
    /// New title.
    #[arg(long)]
    pub title: Option<String>,
    /// New body (Markdown).
    #[arg(long)]
    pub body: Option<String>,
    /// Read the new body from a file.
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<PathBuf>,
    /// New base branch.
    #[arg(long, value_name = "BRANCH")]
    pub base: Option<String>,
    /// Replace the label set (mutually exclusive with --add-label/--remove-label).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub labels: Option<Vec<String>>,
    /// Add labels without touching the others.
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub add_label: Vec<String>,
    /// Remove labels without touching the others.
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub remove_label: Vec<String>,
    /// Replace the assignee set (mutually exclusive with --add-assignee/--remove-assignee).
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub assignees: Option<Vec<String>>,
    /// Add assignees without touching the others.
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub add_assignee: Vec<String>,
    /// Remove assignees without touching the others.
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub remove_assignee: Vec<String>,
    /// Replace the requested reviewer set (mutually exclusive with --add-reviewer/--remove-reviewer).
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub reviewers: Option<Vec<String>>,
    /// Request additional reviewers without removing existing ones.
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub add_reviewer: Vec<String>,
    /// Remove requested reviewers.
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub remove_reviewer: Vec<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr review` arguments.
#[derive(Debug, Args)]
pub struct PrReviewArgs {
    /// Pull request number.
    pub number: u64,
    /// Approve the pull request (`APPROVE`).
    #[arg(long)]
    pub approve: bool,
    /// Request changes (`REQUEST_CHANGES`); requires --body.
    #[arg(long)]
    pub request_changes: bool,
    /// Leave a general comment review (`COMMENT`).
    #[arg(long)]
    pub comment: bool,
    /// Review body (Markdown).
    #[arg(long)]
    pub body: Option<String>,
    /// Read the review body from a file.
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<PathBuf>,
    /// File path for an inline review comment (requires --line and --body).
    #[arg(long, value_name = "FILE")]
    pub file: Option<String>,
    /// Diff line number for the inline comment (1-based; requires --file).
    #[arg(long, value_name = "N")]
    pub line: Option<u64>,
    /// Diff side for the inline comment: LEFT (removed lines) | RIGHT (added/context, default).
    #[arg(long, default_value = "RIGHT")]
    pub side: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr checks` / `pr status` arguments.
#[derive(Debug, Args)]
pub struct PrChecksArgs {
    /// Pull request number.
    pub number: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// `pr merge` arguments.
#[derive(Debug, Args)]
pub struct PrMergeArgs {
    /// Pull request number.
    pub number: u64,
    /// Merge strategy: merge | squash | rebase (default: merge).
    #[arg(long, default_value = "merge")]
    pub method: String,
    /// Delete the remote head branch after a successful merge (local branches are never touched).
    #[arg(long)]
    pub delete_branch: bool,
    /// Enable auto-merge (GraphQL) instead of merging immediately.
    #[arg(long)]
    pub auto: bool,
    /// Disable auto-merge (GraphQL).
    #[arg(long)]
    pub disable_auto: bool,
    /// Skip the interactive confirmation prompt (for scripts; the merge is still explicit).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: PrCommonArgs,
}

/// Run a `pr` subcommand on a Tokio runtime.
pub fn run(cmd: PrCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            PrCmd::List(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                list_cmd(a).await
            }
            PrCmd::View(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                view_cmd(a).await
            }
            PrCmd::Diff(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                diff_cmd(a).await
            }
            PrCmd::Commits(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                commits_cmd(a).await
            }
            PrCmd::Files(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                files_cmd(a).await
            }
            PrCmd::Create(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                create_cmd(a).await
            }
            PrCmd::Edit(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                edit_cmd(a).await
            }
            PrCmd::Close(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                state_cmd(a, StateAction::Close).await
            }
            PrCmd::Reopen(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                state_cmd(a, StateAction::Reopen).await
            }
            PrCmd::Ready(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                state_cmd(a, StateAction::Ready).await
            }
            PrCmd::Draft(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                state_cmd(a, StateAction::Draft).await
            }
            PrCmd::Reviews(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                reviews_cmd(a).await
            }
            PrCmd::Review(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                review_cmd(a).await
            }
            PrCmd::Checks(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                checks_cmd(a).await
            }
            PrCmd::Status(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                checks_cmd(a).await
            }
            PrCmd::Merge(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                merge_cmd(a).await
            }
        }
    })
}

fn print_error(session: &Session, msg: &str) {
    if !session.quiet {
        eprintln!("error: {msg}");
    }
}

// ---------------------------------------------------------------------------
// Read-only commands
// ---------------------------------------------------------------------------

async fn list_cmd(args: PrListArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let state = match PrState::parse(&args.state) {
        Ok(s) => s,
        Err(e) => return session.fail(&e),
    };
    let sort = match args.sort.as_deref() {
        Some(s) => match PrSort::parse(s) {
            Ok(v) => Some(v),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let direction = match args.direction.as_deref() {
        Some(s) => match PrDirection::parse(s) {
            Ok(v) => Some(v),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    // Multiple labels are AND-ed client-side via the first label server-style
    // match; the service checks one label, so keep them in the options and
    // filter the rest here.
    let label = args.label.first().cloned();
    let extra_labels: Vec<String> = args.label.iter().skip(1).cloned().collect();
    let opts = PrListOptions {
        state,
        author: args.author,
        assignee: args.assignee,
        reviewer: args.reviewer,
        base: args.base,
        head: args.head,
        label,
        draft_only: args.draft,
        sort,
        direction,
        limit: args.limit,
        page: args.page,
    };
    let service = PullRequestService::new(session.client.clone());
    let mut items = match service.list(&session.repo, &opts).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    if !extra_labels.is_empty() {
        items.retain(|pr| {
            extra_labels
                .iter()
                .all(|want| pr.labels.iter().any(|have| have.eq_ignore_ascii_case(want)))
        });
    }
    let payload = PrListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.pr_table(&payload);
    session.emit(&payload, &text)
}

async fn view_cmd(args: PrNumberArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let pr = match service.view(&session.repo, args.number).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let payload = PrDetailJson {
        repository: session.repo.full_name(),
        pull_request: pr,
    };
    let text = session.formatter.pr_detail(&payload);
    session.emit(&payload, &text)
}

async fn diff_cmd(args: PrDiffArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let (patch, files) = match service.diff(&session.repo, args.number).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let max_bytes = args.max_bytes;
    let mut truncated = false;
    let mut patch = patch;
    if max_bytes > 0 && patch.len() as u64 > max_bytes {
        // Cut on a UTF-8 char boundary and prefer a newline boundary.
        let limit = max_bytes as usize;
        let cut = patch[..limit]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or_else(|| {
                let mut end = limit;
                while !patch.is_char_boundary(end) {
                    end -= 1;
                }
                end
            });
        patch.truncate(cut);
        truncated = true;
    }
    let payload = PrDiffJson {
        repository: session.repo.full_name(),
        pull_request: args.number,
        files,
        patch,
        truncated,
        max_bytes,
    };
    let text = session.formatter.pr_diff(&payload);
    session.emit(&payload, &text)
}

async fn commits_cmd(args: PrListPageArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let items = match service
        .commits(&session.repo, args.number, args.limit, args.page)
        .await
    {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = PrCommitsJson {
        repository: session.repo.full_name(),
        pull_request: args.number,
        count: items.len(),
        items,
    };
    let text = session.formatter.pr_commits(&payload);
    session.emit(&payload, &text)
}

async fn files_cmd(args: PrListPageArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let items = match service
        .files(&session.repo, args.number, args.limit, args.page)
        .await
    {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let total_additions: u64 = items.iter().map(|f| f.additions).sum();
    let total_deletions: u64 = items.iter().map(|f| f.deletions).sum();
    let payload = PrFilesJson {
        repository: session.repo.full_name(),
        pull_request: args.number,
        count: items.len(),
        total_additions,
        total_deletions,
        items,
    };
    let text = session.formatter.pr_files(&payload);
    session.emit(&payload, &text)
}

async fn reviews_cmd(args: PrNumberArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let payload = match service.reviews(&session.repo, args.number).await {
        Ok(r) => r,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.pr_reviews(&payload);
    session.emit(&payload, &text)
}

async fn review_cmd(args: PrReviewArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let chosen = [args.approve, args.request_changes, args.comment]
        .iter()
        .filter(|b| **b)
        .count();
    if chosen > 1 {
        print_error(
            &session,
            "choose only one of --approve, --request-changes or --comment",
        );
        return ExitCode::from(2);
    }
    let event = if args.approve {
        Some(ReviewEvent::Approve)
    } else if args.request_changes {
        Some(ReviewEvent::RequestChanges)
    } else if args.comment {
        Some(ReviewEvent::Comment)
    } else {
        None
    };
    // Body: --body, --body-file, or stdin when neither was given and inline
    // comments are not the only content.
    let body = if let Some(file) = args.body_file.as_deref() {
        match read_text_file(&session, file) {
            Ok(text) => Some(text),
            Err(msg) => {
                print_error(&session, &msg);
                return ExitCode::from(1);
            }
        }
    } else if args.body.is_some() {
        args.body.clone()
    } else if args.file.is_none()
        && args.line.is_none()
        && !std::io::IsTerminal::is_terminal(&std::io::stdin())
    {
        // `pr review 42 --approve < body.txt`
        match read_comment_text(&session, None, None) {
            Ok(text) => Some(text),
            Err((code, msg)) => {
                print_error(&session, &msg);
                return code;
            }
        }
    } else {
        None
    };

    // Inline comment pairing: --file and --line must be given together.
    let mut comments: Vec<PrInlineComment> = Vec::new();
    match (args.file.as_deref(), args.line) {
        (Some(path), Some(line)) => {
            let Some(text) = body.as_deref().filter(|b| !b.trim().is_empty()) else {
                print_error(
                    &session,
                    "inline review comment requires a non-empty --body",
                );
                return ExitCode::from(2);
            };
            comments.push(PrInlineComment {
                path: path.to_string(),
                line,
                side: Some(args.side.clone()),
                body: text.to_string(),
            });
        }
        (Some(_), None) => {
            print_error(&session, "--file requires --line (the diff line number)");
            return ExitCode::from(2);
        }
        (None, Some(_)) => {
            print_error(&session, "--line requires --file (the path in the diff)");
            return ExitCode::from(2);
        }
        (None, None) => {}
    }
    if event == Some(ReviewEvent::RequestChanges)
        && body.as_deref().map(str::trim).unwrap_or("").is_empty()
        && comments.is_empty()
    {
        print_error(
            &session,
            "--request-changes requires --body explaining the requested changes",
        );
        return ExitCode::from(2);
    }
    let opts = PrReviewOptions {
        event,
        body: body.filter(|b| !b.trim().is_empty()),
        comments,
    };
    let service = PullRequestService::new(session.client.clone());
    let created = match service
        .create_review(&session.repo, args.number, &opts)
        .await
    {
        Ok(r) => r,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.pr_review_created(&created);
    session.emit(&created, &text)
}

async fn checks_cmd(args: PrChecksArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let payload: PrChecksJson = match service.checks(&session.repo, args.number).await {
        Ok(c) => c,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.pr_checks(&payload);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// State transitions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StateAction {
    Close,
    Reopen,
    Ready,
    Draft,
}

async fn state_cmd(args: PrNumberArgs, action: StateAction) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let service = PullRequestService::new(session.client.clone());
    let result = match action {
        StateAction::Close => service.close(&session.repo, args.number).await.map(|pr| {
            (
                "closed",
                PrDetailJson {
                    repository: session.repo.full_name(),
                    pull_request: pr,
                },
            )
        }),
        StateAction::Reopen => service.reopen(&session.repo, args.number).await.map(|pr| {
            (
                "reopened",
                PrDetailJson {
                    repository: session.repo.full_name(),
                    pull_request: pr,
                },
            )
        }),
        StateAction::Ready => service
            .mark_ready(&session.repo, args.number)
            .await
            .map(|detail| ("marked ready for review", detail)),
        StateAction::Draft => service
            .convert_to_draft(&session.repo, args.number)
            .await
            .map(|detail| ("converted to draft", detail)),
    };
    let (verb, detail) = match result {
        Ok(r) => r,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.pr_changed(verb, &detail);
    session.emit(&detail, &text)
}

// ---------------------------------------------------------------------------
// Interactive create wizard
// ---------------------------------------------------------------------------

/// Everything collected for `pr create`, either from flags or prompts.
#[derive(Debug, Clone, Default)]
pub struct PrCreateInput {
    pub title: String,
    /// `None` = not supplied (the wizard asks); `Some("")` = explicitly empty.
    pub body: Option<String>,
    pub head: String,
    pub base: String,
    pub draft: bool,
    pub reviewers: Vec<String>,
    pub labels: Vec<String>,
}

/// Repository data offered by the `pr create` wizard.
#[derive(Debug, Clone, Default)]
pub(crate) struct PrWizardChoices {
    /// Existing remote branch names.
    pub(crate) branches: Vec<String>,
    /// The repository default branch.
    pub(crate) default_branch: String,
    /// Labels and assignable users (reuses the issue wizard choices).
    pub(crate) issue: WizardChoices,
}

/// Interactive wizard for `pr create`:
/// Title → Description → head → base → draft-or-normal → Reviewers → Labels → confirm.
///
/// `prefill` holds values already given on the command line; prompts are only
/// asked for the fields still missing when `prefill.title` is empty (the full
/// wizard), otherwise this is a focused prompt for the missing pieces.
pub(crate) fn prompt_pr_create<R: BufRead, W: Write>(
    reader: &mut R,
    out: &mut W,
    prefill: &PrCreateInput,
    choices: &PrWizardChoices,
    full_wizard: bool,
) -> Result<Option<PrCreateInput>, String> {
    let _ = writeln!(out, "Create GitHub Pull Request");
    let _ = out.flush();
    let mut input = prefill.clone();

    // 1. Title
    if input.title.trim().is_empty() {
        loop {
            let _ = write!(out, "Title:\n> ");
            let _ = out.flush();
            match read_line_from(reader)? {
                Some(line) if !line.trim().is_empty() => {
                    input.title = line.trim().to_string();
                    break;
                }
                Some(_) => {
                    let _ = writeln!(out, "Title is required.");
                }
                None => {
                    return Err(
                        "pull request title is required (use --title or run interactively)".into(),
                    );
                }
            }
        }
    }

    // 2. Description (when not supplied via --body).
    if full_wizard && input.body.is_none() {
        let _ = writeln!(
            out,
            "Description (end with a line containing only '.'; empty line skips):"
        );
        let _ = write!(out, "> ");
        let _ = out.flush();
        input.body = read_description(reader)?;
    }

    // 3. Head branch — only existing remote branches are accepted.
    if input.head.trim().is_empty() {
        match prompt_single_select(reader, out, "Head branch (source):", &choices.branches, "")? {
            Some(v) => input.head = v,
            None => return Ok(None),
        }
        if input.head.trim().is_empty() {
            return Err(
                "head branch is required (pass --head <branch>); nothing was pushed".into(),
            );
        }
    }

    // 4. Base branch — default to the repository's default branch.
    if input.base.trim().is_empty() {
        match prompt_single_select(
            reader,
            out,
            "Base branch (target):",
            &choices.branches,
            &choices.default_branch,
        )? {
            Some(v) => input.base = v,
            None => return Ok(None),
        }
    }
    if input.base.trim().is_empty() {
        return Err("base branch is required (pass --base <branch>)".into());
    }
    if input.base.eq_ignore_ascii_case(&input.head) {
        let _ = writeln!(
            out,
            "Head and base are the same branch ({}); nothing to compare.",
            input.head
        );
        return Ok(None);
    }

    // 5. Draft or normal.
    if full_wizard && !input.draft {
        loop {
            let _ = write!(out, "Draft pull request? [y/N] ");
            let _ = out.flush();
            match read_line_from(reader)? {
                None => return Ok(None),
                Some(line) => {
                    let lower = line.trim().to_ascii_lowercase();
                    match lower.as_str() {
                        "" | "n" | "no" => {
                            input.draft = false;
                            break;
                        }
                        "y" | "yes" | "draft" => {
                            input.draft = true;
                            break;
                        }
                        _ => {
                            let _ = writeln!(out, "Please answer y or n.");
                        }
                    }
                }
            }
        }
    }

    // 6. Reviewers
    if full_wizard && input.reviewers.is_empty() {
        let candidates: Vec<Choice> = choices
            .issue
            .assignees
            .iter()
            .map(|a| Choice::plain(a))
            .collect();
        match prompt_multi_select(reader, out, "Reviewers (logins):", &candidates, &[], true)? {
            Some(selected) => input.reviewers = selected,
            None => return Ok(None),
        }
    }

    // 7. Labels
    if full_wizard && input.labels.is_empty() {
        let candidates: Vec<Choice> = choices.issue.labels.iter().map(Choice::label).collect();
        match prompt_multi_select(reader, out, "Labels:", &candidates, &[], true)? {
            Some(selected) => input.labels = selected,
            None => return Ok(None),
        }
    }

    // 8. Confirm
    let _ = writeln!(
        out,
        "Summary: {} ({} → {}, {}{})",
        input.title,
        input.head,
        input.base,
        if input.draft { "draft" } else { "normal" },
        if input.reviewers.is_empty() {
            String::new()
        } else {
            format!(", reviewers: {}", input.reviewers.join(", "))
        }
    );
    loop {
        let _ = write!(out, "Confirm creation? [y/N] ");
        let _ = out.flush();
        match read_line_from(reader)? {
            None => return Ok(None),
            Some(line) => match parse_confirm_strict(&line) {
                Some(true) => return Ok(Some(input)),
                Some(false) => return Ok(None),
                None => {
                    let _ = writeln!(out, "Please answer y or n.");
                }
            },
        }
    }
}

/// Strict yes/no for PR confirmation prompts: empty means **no**, so hitting
/// Enter never accidentally creates or merges anything.
fn parse_confirm_strict(input: &str) -> Option<bool> {
    match input.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "" | "n" | "no" => Some(false),
        _ => None,
    }
}

/// Fetch remote branches and default branch for the wizard (non-fatal: a
/// failure leaves the lists empty and the user can still provide values).
async fn fetch_pr_choices(session: &Session) -> PrWizardChoices {
    let client = session.client.clone();
    let branches: Vec<String> = match client
        .get_paginated::<serde_json::Value>(
            &format!(
                "{}/repos/{}/{}/branches",
                client.api_base(),
                session.repo.owner,
                session.repo.name
            ),
            &[],
            None,
        )
        .await
    {
        Ok(list) => list
            .into_iter()
            .filter_map(|b| b.get("name").and_then(|n| n.as_str()).map(str::to_string))
            .collect(),
        Err(_) => Vec::new(),
    };
    let default_branch = client
        .get_json::<GhRepo>(
            &format!(
                "{}/repos/{}/{}",
                client.api_base(),
                session.repo.owner,
                session.repo.name
            ),
            &[],
        )
        .await
        .ok()
        .and_then(|r| r.default_branch)
        .unwrap_or_default();
    let issue_service = IssueService::new(client.clone());
    let issue = WizardChoices {
        labels: issue_service
            .list_labels(&session.repo, 0)
            .await
            .unwrap_or_default(),
        assignees: issue_service
            .list_assignees(&session.repo, 0)
            .await
            .unwrap_or_default(),
        milestones: MilestoneService::new(client.clone())
            .list(&session.repo, IssueState::All, 0, None)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.title)
            .collect(),
    };
    PrWizardChoices {
        branches,
        default_branch,
        issue,
    }
}

async fn create_cmd(args: PrCreateArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let mut body = args.body.clone();
    if let Some(file) = args.body_file.as_deref() {
        match read_text_file(&session, file) {
            Ok(text) => body = Some(text),
            Err(msg) => {
                print_error(&session, &msg);
                return ExitCode::from(1);
            }
        }
    }
    let mut title = args.title.clone();
    let mut head = args.head.clone();
    let mut base = args.base.clone();
    let mut draft = args.draft;
    let mut reviewers = args.reviewers.clone();
    let mut labels = args.labels.clone();

    // Full wizard when no flags were supplied at all (interactive TTY only).
    let no_flags = title.is_none()
        && body.is_none()
        && head.is_none()
        && base.is_none()
        && !draft
        && reviewers.is_empty()
        && labels.is_empty()
        && args.assignees.is_empty()
        && args.milestone.is_none();
    if no_flags {
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            print_error(
                &session,
                "missing --title and --head (and --base) for non-interactive input; pass --title --head feature/branch --base dev (the wizard needs a TTY)",
            );
            return ExitCode::from(2);
        }
        let choices = fetch_pr_choices(&session).await;
        let prefill = PrCreateInput::default();
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut out = std::io::stdout();
        match prompt_pr_create(&mut reader, &mut out, &prefill, &choices, true) {
            Ok(Some(input)) => {
                title = Some(input.title);
                body = input.body;
                head = Some(input.head);
                base = Some(input.base);
                draft = input.draft;
                reviewers = input.reviewers;
                labels = input.labels;
            }
            Ok(None) => {
                if !session.quiet {
                    eprintln!("Pull request creation cancelled.");
                }
                return ExitCode::SUCCESS;
            }
            Err(msg) => {
                print_error(&session, &msg);
                return ExitCode::from(2);
            }
        }
    }

    let Some(title) = title else {
        print_error(
            &session,
            "pull request title is required (use --title, or run `pr create` without flags in a TTY for the wizard)",
        );
        return ExitCode::from(2);
    };
    let Some(head) = head else {
        print_error(
            &session,
            "pull request head branch is required (--head <branch>)",
        );
        return ExitCode::from(2);
    };
    // Base defaults to the repository default branch when omitted.
    let base = match base {
        Some(b) => b,
        None => {
            let client = session.client.clone();
            let gh: Result<GhRepo, _> = client
                .get_json(
                    &format!(
                        "{}/repos/{}/{}",
                        client.api_base(),
                        session.repo.owner,
                        session.repo.name
                    ),
                    &[],
                )
                .await;
            match gh.ok().and_then(|r| r.default_branch) {
                Some(b) => b,
                None => {
                    print_error(
                        &session,
                        "base branch is required (--base <branch>); could not determine the default branch",
                    );
                    return ExitCode::from(2);
                }
            }
        }
    };
    let service = PullRequestService::new(session.client.clone());
    let issue_service = IssueService::new(session.client.clone());
    let milestone = match args
        .milestone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(reference) => match issue_service
            .resolve_milestone_ref(&session.repo, reference)
            .await
        {
            Ok(n) => Some(n),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let opts = PrCreateOptions {
        title,
        body,
        head,
        base,
        draft,
        reviewers,
        assignees: args.assignees,
        labels,
        milestone,
    };
    let pr = match service.create(&session.repo, &opts).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let detail = PrDetailJson {
        repository: session.repo.full_name(),
        pull_request: pr,
    };
    let text = session.formatter.pr_changed("created", &detail);
    session.emit(&detail, &text)
}

// ---------------------------------------------------------------------------
// Edit
// ---------------------------------------------------------------------------

/// Combine a replace-style flag with additive/removal flags against the
/// current set. Returns the target set, or an error message on misuse.
fn combine_set_edit(
    replace: Option<&Vec<String>>,
    add: &[String],
    remove: &[String],
    current: &[String],
    flag: &str,
    add_flag: &str,
    remove_flag: &str,
) -> Result<Option<Vec<String>>, String> {
    let additive = !add.is_empty() || !remove.is_empty();
    if replace.is_some() && additive {
        return Err(format!(
            "--{flag} cannot be combined with --{add_flag}/--{remove_flag}; use either the replace form (--{flag}) or the additive form"
        ));
    }
    if let Some(replace) = replace {
        return Ok(Some(replace.clone()));
    }
    if !additive {
        return Ok(None);
    }
    let mut set: Vec<String> = current.to_vec();
    for r in remove {
        set.retain(|x| !x.eq_ignore_ascii_case(r.trim()));
    }
    for a in add {
        let a = a.trim();
        if !a.is_empty() && !set.iter().any(|x| x.eq_ignore_ascii_case(a)) {
            set.push(a.to_string());
        }
    }
    Ok(Some(set))
}

async fn edit_cmd(args: PrEditArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    let body = match args.body_file.as_deref() {
        Some(file) => match read_text_file(&session, file) {
            Ok(text) => Some(text),
            Err(msg) => {
                print_error(&session, &msg);
                return ExitCode::from(1);
            }
        },
        None => args.body.clone(),
    };
    let has_any = args.title.is_some()
        || body.is_some()
        || args.base.is_some()
        || args.labels.is_some()
        || !args.add_label.is_empty()
        || !args.remove_label.is_empty()
        || args.assignees.is_some()
        || !args.add_assignee.is_empty()
        || !args.remove_assignee.is_empty()
        || args.reviewers.is_some()
        || !args.add_reviewer.is_empty()
        || !args.remove_reviewer.is_empty();
    if !has_any {
        print_error(
            &session,
            "nothing to edit: pass at least one of --title, --body, --base, --labels, --assignees, --reviewers (or --add-label/--remove-label/--add-assignee/--remove-assignee/--add-reviewer/--remove-reviewer)",
        );
        return ExitCode::from(2);
    }

    // Current state is needed to resolve additive/removal flags.
    let service = PullRequestService::new(session.client.clone());
    let current = match service.view(&session.repo, args.number).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let labels = match combine_set_edit(
        args.labels.as_ref(),
        &args.add_label,
        &args.remove_label,
        &current.labels,
        "labels",
        "add-label",
        "remove-label",
    ) {
        Ok(v) => v,
        Err(msg) => {
            print_error(&session, &msg);
            return ExitCode::from(2);
        }
    };
    let assignees = match combine_set_edit(
        args.assignees.as_ref(),
        &args.add_assignee,
        &args.remove_assignee,
        &current.assignees,
        "assignees",
        "add-assignee",
        "remove-assignee",
    ) {
        Ok(v) => v,
        Err(msg) => {
            print_error(&session, &msg);
            return ExitCode::from(2);
        }
    };
    let reviewers = match combine_set_edit(
        args.reviewers.as_ref(),
        &args.add_reviewer,
        &args.remove_reviewer,
        &current.reviewers,
        "reviewers",
        "add-reviewer",
        "remove-reviewer",
    ) {
        Ok(v) => v,
        Err(msg) => {
            print_error(&session, &msg);
            return ExitCode::from(2);
        }
    };
    let update = PrUpdateOptions {
        title: args.title,
        body,
        base: args.base,
        assignees,
        labels,
        reviewers,
    };
    let pr = match service.edit(&session.repo, args.number, &update).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let detail = PrDetailJson {
        repository: session.repo.full_name(),
        pull_request: pr,
    };
    let text = session.formatter.pr_changed("updated", &detail);
    session.emit(&detail, &text)
}

// ---------------------------------------------------------------------------
// Merge (explicit confirmation)
// ---------------------------------------------------------------------------

async fn merge_cmd(args: PrMergeArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(session) => session,
        Err(code) => return code,
    };
    if args.auto && args.disable_auto {
        print_error(&session, "--auto and --disable-auto are mutually exclusive");
        return ExitCode::from(2);
    }
    if (args.auto || args.disable_auto) && args.delete_branch {
        print_error(
            &session,
            "--delete-branch only applies to an immediate merge and cannot be combined with --auto/--disable-auto",
        );
        return ExitCode::from(2);
    }
    let method = match MergeMethod::parse(&args.method) {
        Ok(m) => m,
        Err(e) => return session.fail(&e),
    };
    let service = PullRequestService::new(session.client.clone());

    // Auto-merge enable / disable: no merge happens, so no merge confirmation
    // is needed; the user explicitly asked for the auto-merge state change.
    if args.auto || args.disable_auto {
        let result = if args.auto {
            service
                .enable_auto_merge(&session.repo, args.number, method)
                .await
        } else {
            service.disable_auto_merge(&session.repo, args.number).await
        };
        let payload: PrAutoMergeJson = match result {
            Ok(p) => p,
            Err(e) => return session.fail(&e),
        };
        let text = session.formatter.pr_auto_merge(&payload);
        return session.emit(&payload, &text);
    }

    // Strict safety: inspect the PR first and show the target + method.
    let pr = match service.view(&session.repo, args.number).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    if pr.merged || pr.state == "closed" {
        print_error(
            &session,
            &format!(
                "pull request #{} is {}; only open pull requests can be merged",
                args.number,
                if pr.merged {
                    "already merged"
                } else {
                    "closed"
                }
            ),
        );
        return ExitCode::from(2);
    }
    if pr.draft {
        print_error(
            &session,
            &format!(
                "pull request #{} is a draft; mark it ready first with `pr ready {}`",
                args.number, args.number
            ),
        );
        return ExitCode::from(2);
    }
    if pr.mergeable == Some(false) {
        print_error(
            &session,
            &format!(
                "pull request #{} has merge conflicts (mergeable_state: {}); resolve them before merging",
                args.number,
                pr.mergeable_state.as_deref().unwrap_or("dirty")
            ),
        );
        return ExitCode::from(2);
    }

    let mut out = String::new();
    out.push_str(&format!(
        "Merging {} #{}: {}\n",
        session.repo.full_name(),
        pr.number,
        pr.title
    ));
    out.push_str(&format!("  method:  {}\n", method.as_api_str()));
    out.push_str(&format!("  branch:  {} → {}\n", pr.head, pr.base));
    out.push_str(&format!(
        "  head:    {}\n",
        pr.head_sha.get(..12).unwrap_or(&pr.head_sha)
    ));
    out.push_str(&format!(
        "  changes: {} file(s), +{} -{}, {} commit(s)\n",
        pr.changed_files,
        pr.additions,
        pr.deletions,
        pr.commits.unwrap_or(0)
    ));
    out.push_str(&format!(
        "  mergeable: {}\n",
        match (pr.mergeable, pr.mergeable_state.as_deref()) {
            (Some(true), Some(s)) => format!("yes ({s})"),
            (Some(true), None) => "yes".to_string(),
            (None, _) => "unknown yet (GitHub has not computed mergeability; it will be re-checked by the merge call)"
                .to_string(),
            (Some(false), s) => format!("no ({})", s.unwrap_or("dirty")),
        }
    ));
    if args.delete_branch {
        out.push_str(&format!(
            "  after merge: delete remote branch {} (local branches are never touched)\n",
            pr.head
        ));
    }
    if !args.yes {
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            print_error(
                &session,
                "merge requires explicit confirmation: re-run with --yes to confirm non-interactively (nothing was merged)",
            );
            return ExitCode::from(2);
        }
        print!("{out}");
        let _ = std::io::stdout().flush();
        loop {
            print!("Type 'yes' to merge, anything else cancels: ");
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            match std::io::stdin().read_line(&mut line) {
                Ok(0) => {
                    if !session.quiet {
                        eprintln!("Merge cancelled.");
                    }
                    return ExitCode::SUCCESS;
                }
                Ok(_) => {
                    let answer = line.trim();
                    if answer.eq_ignore_ascii_case("yes") {
                        break;
                    }
                    if answer.is_empty() || parse_confirm_strict(answer) == Some(false) {
                        if !session.quiet {
                            eprintln!("Merge cancelled.");
                        }
                        return ExitCode::SUCCESS;
                    }
                    eprintln!("Please type 'yes' to confirm or 'no' to cancel.");
                }
                Err(e) => {
                    print_error(&session, &format!("stdin: {e}"));
                    return ExitCode::from(1);
                }
            }
        }
    }

    let sha_guard = pr.head_sha.clone();
    let payload: PrMergeJson = match service
        .merge(
            &session.repo,
            args.number,
            method,
            Some(sha_guard.as_str()),
            args.delete_branch,
        )
        .await
    {
        Ok(m) => m,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.pr_merged(&payload);
    session.emit(&payload, &text)
}

// Keep the formatter import used in tests / future hooks.
#[allow(dead_code)]
fn _formatter_type_hint(_: OutputFormatter) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn wizard_choices() -> PrWizardChoices {
        PrWizardChoices {
            branches: vec![
                "dev".to_string(),
                "main".to_string(),
                "feature/network-monitor".to_string(),
            ],
            default_branch: "dev".to_string(),
            issue: WizardChoices {
                labels: vec![crate::github::LabelJson {
                    name: "enhancement".into(),
                    color: Some("a2eeef".into()),
                    description: Some("New feature".into()),
                }],
                assignees: vec!["alice".into(), "bob".into()],
                milestones: vec![],
            },
        }
    }

    #[test]
    fn confirm_strict_defaults_to_no() {
        assert_eq!(parse_confirm_strict(""), Some(false));
        assert_eq!(parse_confirm_strict("n"), Some(false));
        assert_eq!(parse_confirm_strict("yes"), Some(true));
        assert_eq!(parse_confirm_strict("Y"), Some(true));
        assert_eq!(parse_confirm_strict("maybe"), None);
    }

    #[test]
    fn wizard_full_flow_creates_draft_pr() {
        let choices = wizard_choices();
        let prefill = PrCreateInput::default();
        // Title, description (two lines then '.'), head (3),
        // base (blank keeps default 'dev'), draft (y), reviewers: toggle 1
        // (alice) then blank, labels: toggle 1 then blank, confirm (y).
        let input = "Add network monitor\nMonitors the network.\n.\n3\n\ny\n1\n\n1\n\ny\n";
        let mut reader = std::io::Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        let result = prompt_pr_create(&mut reader, &mut out, &prefill, &choices, true).unwrap();
        let created = result.expect("wizard should confirm");
        assert_eq!(created.title, "Add network monitor");
        assert_eq!(created.body.as_deref(), Some("Monitors the network."));
        assert_eq!(created.head, "feature/network-monitor");
        assert_eq!(created.base, "dev");
        assert!(created.draft);
        assert_eq!(created.reviewers, vec!["alice".to_string()]);
        assert_eq!(created.labels, vec!["enhancement".to_string()]);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Create GitHub Pull Request"));
        assert!(text.contains("Head branch"));
        assert!(text.contains("Base branch"));
        assert!(text.contains("Draft pull request?"));
        assert!(text.contains("Reviewers"));
        assert!(text.contains("Labels"));
        assert!(text.contains("Confirm creation?"));
    }

    #[test]
    fn wizard_default_no_cancels_creation() {
        let choices = wizard_choices();
        let prefill = PrCreateInput::default();
        // Title, blank description line, head 3, base blank, draft blank
        // (no), reviewers blank, labels blank, confirm blank (no).
        let input = "Title\n\n3\n\n\n\n\n\n";
        let mut reader = std::io::Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        let result = prompt_pr_create(&mut reader, &mut out, &prefill, &choices, true).unwrap();
        assert!(result.is_none());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Confirm creation? [y/N]"));
    }

    #[test]
    fn wizard_rejects_same_head_and_base() {
        let choices = wizard_choices();
        let prefill = PrCreateInput::default();
        // head 1 (dev), base blank → default dev → same branch.
        let input = "Title\n\n1\n\n";
        let mut reader = std::io::Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        let result = prompt_pr_create(&mut reader, &mut out, &prefill, &choices, true).unwrap();
        assert!(result.is_none());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("same branch"));
    }

    #[test]
    fn wizard_requires_title_on_eof() {
        let choices = wizard_choices();
        let prefill = PrCreateInput::default();
        let mut reader = std::io::Cursor::new(b"");
        let mut out = Vec::new();
        let err = prompt_pr_create(&mut reader, &mut out, &prefill, &choices, true).unwrap_err();
        assert!(err.contains("title is required"));
    }

    #[test]
    fn wizard_non_full_skips_optional_prompts() {
        // `--title`, `--draft`, `--reviewers`, `--labels` given: only
        // head and base are asked.
        let choices = wizard_choices();
        let prefill = PrCreateInput {
            title: "T".into(),
            body: Some("B".into()),
            head: String::new(),
            base: String::new(),
            draft: true,
            reviewers: vec!["alice".into()],
            labels: vec!["enhancement".into()],
        };
        let input = "3\n\ny\n";
        let mut reader = std::io::Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        let created = prompt_pr_create(&mut reader, &mut out, &prefill, &choices, false)
            .unwrap()
            .unwrap();
        assert_eq!(created.head, "feature/network-monitor");
        assert_eq!(created.base, "dev");
        assert!(created.draft);
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("Draft pull request?"));
        assert!(!text.contains("Reviewers"));
        assert!(!text.contains("Labels"));
    }

    #[test]
    fn combine_set_edit_replace_additive_and_conflict() {
        let current = vec!["a".to_string(), "b".to_string()];
        // replace wins
        let r = combine_set_edit(
            Some(&vec!["x".to_string()]),
            &[],
            &[],
            &current,
            "labels",
            "add-label",
            "remove-label",
        )
        .unwrap();
        assert_eq!(r, Some(vec!["x".to_string()]));
        // additive add/remove (case-insensitive)
        let r = combine_set_edit(
            None,
            &["c".to_string(), "A".to_string()],
            &["b".to_string()],
            &current,
            "labels",
            "add-label",
            "remove-label",
        )
        .unwrap();
        assert_eq!(r, Some(vec!["a".to_string(), "c".to_string()]));
        // nothing
        let r = combine_set_edit(
            None,
            &[],
            &[],
            &current,
            "labels",
            "add-label",
            "remove-label",
        )
        .unwrap();
        assert!(r.is_none());
        // conflict
        let err = combine_set_edit(
            Some(&vec!["x".to_string()]),
            &["c".to_string()],
            &[],
            &current,
            "labels",
            "add-label",
            "remove-label",
        )
        .unwrap_err();
        assert!(err.contains("--labels cannot be combined"));
    }
}
