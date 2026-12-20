//! `rtools git issue ...` / `rtools git github ...` / `rtools git repo ...` —
//! GitHub integration CLI.
//!
//! This module only parses arguments and routes them: every network call goes
//! through `github::*` services (`GitHubClient`, `RepositoryResolver`,
//! `GitHubService`, `IssueService`, `CommentService`, `MilestoneService`,
//! `LabelService`) and output is rendered by `OutputFormatter`.

use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::CommonArgs;
use crate::context::ToolContext;
use crate::github::types::{
    CommentListJson, DeletedJson, IssueCommentJson, IssueDetailJson, IssueListJson,
    IssueResultJson, IssueStateJson, LabelJson, LabelListJson, LabelResultJson, MilestoneListJson,
    MilestoneResultJson,
};
use crate::github::{
    repo_url_json, CommentCreateOptions, CommentListOptions, CommentService, GitHubClient,
    GitHubConfig, GitHubError, GitHubRepository, GitHubService, IssueCreateOptions,
    IssueListOptions, IssueSearchOptions, IssueService, IssueSort, IssueState, IssueUpdate,
    LabelCreateOptions, LabelService, LabelUpdateOptions, MilestoneCreateOptions, MilestoneService,
    MilestoneUpdate, MilestoneUpdateOptions, OutputFormatter, RepositoryResolver, SearchReason,
    SearchType, SortDirection,
};

/// `rtools git github` subcommands.
#[derive(Debug, Subcommand)]
pub enum GithubCmd {
    /// Check API reachability, token validity and repository accessibility.
    Check(GithubCheckArgs),
}

/// `rtools git repo` subcommands.
#[derive(Debug, Subcommand)]
pub enum RepoCmd {
    /// Show repository information from the GitHub API (or git remote).
    Info(RepoInfoArgs),
    /// Print the repository web URL.
    Url(RepoUrlArgs),
}

/// `rtools git milestone` subcommands (repository milestone CRUD).
#[derive(Debug, Subcommand)]
pub enum MilestoneCmd {
    /// List milestones in the repository.
    List(MilestoneListArgs),
    /// Show a single milestone.
    View(MilestoneNumberArgs),
    /// Create a milestone.
    Create(MilestoneCreateArgs),
    /// Edit a milestone.
    Edit(MilestoneEditArgs),
    /// Delete a milestone.
    Delete(MilestoneDeleteArgs),
}

/// `rtools git label` subcommands (repository label CRUD).
#[derive(Debug, Subcommand)]
pub enum LabelCmd {
    /// List labels in the repository.
    List(LabelListArgs),
    /// Show a single label.
    View(LabelNameArgs),
    /// Create a label.
    Create(LabelCreateArgs),
    /// Edit a label.
    Edit(LabelEditArgs),
    /// Delete a label.
    Delete(LabelDeleteArgs),
}

/// Shared flags for `git github ...` and `git repo ...`.
#[derive(Debug, Args, Clone, Default)]
pub struct RepoTargetArgs {
    /// Target repository as `owner/repo` (defaults to the Git remote).
    #[arg(long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
    /// Workspace root used to discover the git remote (default `.`).
    #[arg(long, default_value = ".")]
    pub workspace: PathBuf,
    /// Suppress diagnostics on stderr.
    #[arg(long)]
    pub quiet: bool,
}

/// `github check` arguments.
#[derive(Debug, Args)]
pub struct GithubCheckArgs {
    /// Override the GitHub REST API base URL.
    #[arg(long, value_name = "URL", env = "GITHUB_API_URL")]
    pub api_url: Option<String>,
    /// Disable ANSI colors in text output.
    #[arg(long)]
    pub no_color: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[arg(long, default_value = "text")]
    pub format: String,
    /// Pretty JSON (only with --format json).
    #[arg(long)]
    pub pretty: bool,
    #[command(flatten)]
    pub target: RepoTargetArgs,
}

/// `repo info` arguments.
#[derive(Debug, Args)]
pub struct RepoInfoArgs {
    /// Override the GitHub REST API base URL.
    #[arg(long, value_name = "URL", env = "GITHUB_API_URL")]
    pub api_url: Option<String>,
    /// Disable ANSI colors in text output.
    #[arg(long)]
    pub no_color: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[arg(long, default_value = "text")]
    pub format: String,
    /// Pretty JSON (only with --format json).
    #[arg(long)]
    pub pretty: bool,
    #[command(flatten)]
    pub target: RepoTargetArgs,
}

/// `repo url` arguments.
#[derive(Debug, Args)]
pub struct RepoUrlArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[arg(long, default_value = "text")]
    pub format: String,
    /// Pretty JSON (only with --format json).
    #[arg(long)]
    pub pretty: bool,
    #[command(flatten)]
    pub target: RepoTargetArgs,
}

/// `milestone list` arguments.
#[derive(Debug, Args)]
pub struct MilestoneListArgs {
    /// Milestone state filter: open | closed | all.
    #[arg(long, default_value = "open")]
    pub state: String,
    /// Maximum milestones to return (0 = all).
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `milestone view` arguments.
#[derive(Debug, Args)]
pub struct MilestoneNumberArgs {
    /// Milestone number.
    pub number: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `milestone create` arguments.
#[derive(Debug, Args)]
pub struct MilestoneCreateArgs {
    /// Milestone title (required).
    #[arg(long)]
    pub title: String,
    /// Initial state: open | closed (default open).
    #[arg(long)]
    pub state: Option<String>,
    /// Milestone description (Markdown).
    #[arg(long)]
    pub description: Option<String>,
    /// Due date (ISO 8601, e.g. `2026-06-30T00:00:00Z`).
    #[arg(long, value_name = "ISO8601")]
    pub due_on: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `milestone edit` arguments.
#[derive(Debug, Args)]
pub struct MilestoneEditArgs {
    /// Milestone number.
    pub number: u64,
    /// New title.
    #[arg(long)]
    pub title: Option<String>,
    /// New state: open | closed.
    #[arg(long)]
    pub state: Option<String>,
    /// New description.
    #[arg(long)]
    pub description: Option<String>,
    /// New due date (ISO 8601); empty string clears it.
    #[arg(long, value_name = "ISO8601")]
    pub due_on: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `milestone delete` arguments.
#[derive(Debug, Args)]
pub struct MilestoneDeleteArgs {
    /// Milestone number.
    pub number: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `label list` arguments.
#[derive(Debug, Args)]
pub struct LabelListArgs {
    /// Maximum labels to return (0 = all).
    #[arg(long, default_value_t = 0)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `label view` arguments.
#[derive(Debug, Args)]
pub struct LabelNameArgs {
    /// Label name.
    pub name: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `label create` arguments.
#[derive(Debug, Args)]
pub struct LabelCreateArgs {
    /// Label name (required).
    #[arg(long)]
    pub name: String,
    /// Label color: 6-digit hex, with or without leading `#`.
    #[arg(long)]
    pub color: String,
    /// Label description.
    #[arg(long)]
    pub description: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `label edit` arguments.
#[derive(Debug, Args)]
pub struct LabelEditArgs {
    /// Current label name.
    pub name: String,
    /// New label name (renames the label).
    #[arg(long)]
    pub name_new: Option<String>,
    /// New color: 6-digit hex.
    #[arg(long)]
    pub color: Option<String>,
    /// New description.
    #[arg(long)]
    pub description: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `label delete` arguments.
#[derive(Debug, Args)]
pub struct LabelDeleteArgs {
    /// Label name.
    pub name: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `rtools git issue` subcommands.
#[derive(Debug, Subcommand)]
pub enum IssueCmd {
    /// List issues in the current repository (default: open).
    List(IssueListArgs),
    /// View a single issue with its description and comments.
    View(IssueViewArgs),
    /// Create a new issue (interactive when --title is omitted).
    Create(IssueCreateArgs),
    /// Edit an existing issue.
    Edit(IssueEditArgs),
    /// Close an issue.
    Close(IssueCloseArgs),
    /// Reopen a closed issue.
    Reopen(IssueNumberArgs),
    /// Search issues in the current repository.
    Search(IssueSearchArgs),
    /// Comment on an issue (body from argument or --file).
    Comment(IssueCommentArgs),
    /// List comments on an issue.
    Comments(IssueCommentsArgs),
    /// Add labels to an issue.
    Label(IssueLabelArgs),
    /// Remove labels from an issue.
    Unlabel(IssueLabelArgs),
    /// Assign users to an issue.
    Assign(IssueAssignArgs),
    /// Unassign users from an issue.
    Unassign(IssueAssignArgs),
    /// List available labels in the repository.
    Labels(IssueLabelsArgs),
}

/// Shared flags for every `issue` subcommand.
#[derive(Debug, Args, Clone)]
pub struct IssueCommonArgs {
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
    pub common: CommonArgs,
}

/// `issue list` arguments.
#[derive(Debug, Args)]
pub struct IssueListArgs {
    /// Issue state filter: open | closed | all.
    #[arg(long, default_value = "open")]
    pub state: String,
    /// Filter by author login.
    #[arg(long, value_name = "LOGIN")]
    pub author: Option<String>,
    /// Filter by assignee login.
    #[arg(long, value_name = "LOGIN")]
    pub assignee: Option<String>,
    /// Filter by label (repeatable or comma-separated).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub label: Vec<String>,
    /// Filter by milestone: a title, a number, `*` (any) or `none`.
    #[arg(long, value_name = "MILESTONE")]
    pub milestone: Option<String>,
    /// Filter by creator login.
    #[arg(long, value_name = "LOGIN")]
    pub creator: Option<String>,
    /// Filter by mentioned user login.
    #[arg(long, value_name = "LOGIN")]
    pub mentioned: Option<String>,
    /// Sort key: created | updated | comments.
    #[arg(long)]
    pub sort: Option<String>,
    /// Sort direction: asc | desc.
    #[arg(long)]
    pub direction: Option<String>,
    /// Maximum number of issues to return.
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue view` arguments.
#[derive(Debug, Args)]
pub struct IssueViewArgs {
    /// Issue number.
    pub number: u64,
    /// Maximum comments to display (0 = all).
    #[arg(long, default_value_t = 100)]
    pub limit: usize,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue create` arguments.
#[derive(Debug, Args)]
pub struct IssueCreateArgs {
    /// Issue title. When omitted, prompts interactively.
    #[arg(long)]
    pub title: Option<String>,
    /// Issue body (Markdown).
    #[arg(long)]
    pub body: Option<String>,
    /// Read the issue body from a file (path relative to the workspace).
    #[arg(long, value_name = "FILE")]
    pub body_file: Option<PathBuf>,
    /// Labels (repeatable or comma-separated).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub labels: Vec<String>,
    /// Assignee logins (repeatable or comma-separated).
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub assignees: Vec<String>,
    /// Milestone title.
    #[arg(long)]
    pub milestone: Option<String>,
    /// Prompt for the body interactively (TTY only; end with a line containing only '.').
    #[arg(long)]
    pub interactive: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue edit` arguments.
#[derive(Debug, Args)]
pub struct IssueEditArgs {
    /// Issue number.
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
    /// Replace the label set with these labels (mutually exclusive with --add-label/--remove-label).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub labels: Option<Vec<String>>,
    /// Add labels without touching the others (repeatable or comma-separated).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub add_label: Vec<String>,
    /// Remove labels without touching the others (repeatable or comma-separated).
    #[arg(long, value_name = "LABEL", value_delimiter = ',')]
    pub remove_label: Vec<String>,
    /// Replace the assignee set with these logins.
    #[arg(long, value_name = "LOGIN", value_delimiter = ',')]
    pub assignees: Option<Vec<String>>,
    /// Milestone title or number (`none` clears the milestone).
    #[arg(long)]
    pub milestone: Option<String>,
    /// Move the issue between states: open | closed.
    #[arg(long)]
    pub state: Option<String>,
    /// State reason when closing: completed | not_planned.
    #[arg(long)]
    pub state_reason: Option<String>,
    /// Pick labels/assignees/milestone interactively (TTY only).
    #[arg(long)]
    pub interactive: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue close` arguments.
#[derive(Debug, Args)]
pub struct IssueCloseArgs {
    /// Issue number.
    pub number: u64,
    /// Close reason: completed | not_planned.
    #[arg(long)]
    pub reason: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue reopen` arguments.
#[derive(Debug, Args)]
pub struct IssueNumberArgs {
    /// Issue number.
    pub number: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue search` arguments.
#[derive(Debug, Args)]
pub struct IssueSearchArgs {
    /// Search query (GitHub search syntax; repo and is:issue/is:pr qualifiers are added).
    pub query: Vec<String>,
    /// Result type: issue | pr (default issue).
    #[arg(long = "type", default_value = "issue")]
    pub type_: String,
    /// State filter: open | closed | all.
    #[arg(long)]
    pub state: Option<String>,
    /// Close reason filter: completed | not_planned (adds `reason:` qualifier).
    #[arg(long)]
    pub reason: Option<String>,
    /// Maximum number of results.
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
    /// Fetch a single page.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue comment` arguments.
#[derive(Debug, Args)]
pub struct IssueCommentArgs {
    /// Issue number.
    pub number: u64,
    /// Comment text (Markdown). Omit to read from stdin or pass --file.
    pub message: Option<String>,
    /// Read the comment text from a file (preserves Markdown).
    #[arg(long, value_name = "FILE")]
    pub file: Option<PathBuf>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue comments` arguments.
#[derive(Debug, Args)]
pub struct IssueCommentsArgs {
    /// Issue number.
    pub number: u64,
    /// Maximum comments to return (0 = all).
    #[arg(long, default_value_t = 100)]
    pub limit: usize,
    /// Fetch a single page.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue label` / `issue unlabel` arguments.
#[derive(Debug, Args)]
pub struct IssueLabelArgs {
    /// Issue number.
    pub number: u64,
    /// Labels (repeatable or comma-separated).
    #[arg(long, value_name = "LABEL", value_delimiter = ',', required = true)]
    pub label: Vec<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue assign` / `issue unassign` arguments.
#[derive(Debug, Args)]
pub struct IssueAssignArgs {
    /// Issue number.
    pub number: u64,
    /// Logins (repeatable or comma-separated).
    #[arg(long, value_name = "LOGIN", value_delimiter = ',', required = true)]
    pub assignee: Vec<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// `issue labels` arguments.
#[derive(Debug, Args)]
pub struct IssueLabelsArgs {
    /// Maximum labels to return (0 = all).
    #[arg(long, default_value_t = 0)]
    pub limit: usize,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: IssueCommonArgs,
}

/// Run an `issue` subcommand on a Tokio runtime (the `rtools` binary is sync).
///
/// `global_repo` is the value of the global `rtools git --repo owner/repo`
/// flag (may be `None`). The subcommand-level `--repo` wins when both are set.
pub fn run(cmd: IssueCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async_run(cmd, global_repo))
}

/// Run a `github` subcommand on a Tokio runtime.
pub fn run_github(cmd: GithubCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            GithubCmd::Check(a) => check_cmd(a, global_repo).await,
        }
    })
}

/// Run a `repo` subcommand on a Tokio runtime.
pub fn run_repo(cmd: RepoCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            RepoCmd::Info(a) => repo_info_cmd(a, global_repo).await,
            RepoCmd::Url(a) => repo_url_cmd(a, global_repo),
        }
    })
}

/// Run a `milestone` subcommand on a Tokio runtime.
pub fn run_milestone(cmd: MilestoneCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            MilestoneCmd::List(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                milestone_list_cmd(a).await
            }
            MilestoneCmd::View(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                milestone_view_cmd(a).await
            }
            MilestoneCmd::Create(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                milestone_create_cmd(a).await
            }
            MilestoneCmd::Edit(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                milestone_edit_cmd(a).await
            }
            MilestoneCmd::Delete(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                milestone_delete_cmd(a).await
            }
        }
    })
}

/// Run a `label` subcommand on a Tokio runtime.
pub fn run_label(cmd: LabelCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            LabelCmd::List(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                label_list_cmd(a).await
            }
            LabelCmd::View(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                label_view_cmd(a).await
            }
            LabelCmd::Create(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                label_create_cmd(a).await
            }
            LabelCmd::Edit(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                label_edit_cmd(a).await
            }
            LabelCmd::Delete(mut a) => {
                apply_global_repo(&mut a.github, global_repo.as_deref());
                label_delete_cmd(a).await
            }
        }
    })
}

/// Pick the repository override: the subcommand-level `--repo` wins over the
/// global `rtools git --repo`. Empty values are treated as unset.
pub(crate) fn effective_repo(local: Option<&String>, global: Option<&str>) -> Option<String> {
    local
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .or_else(|| global.map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string)
}

pub(crate) fn with_runtime<F: std::future::Future<Output = ExitCode>>(fut: F) -> ExitCode {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: cannot start async runtime: {e}");
            return ExitCode::from(1);
        }
    };
    rt.block_on(fut)
}

pub(crate) struct Session {
    pub(crate) common: crate::cli::CommonArgs,
    pub(crate) formatter: OutputFormatter,
    pub(crate) json: bool,
    pub(crate) pretty: bool,
    pub(crate) quiet: bool,
    pub(crate) repo: GitHubRepository,
    pub(crate) client: GitHubClient,
}

impl Session {
    /// Workspace security context for the session's `--workspace`.
    ///
    /// SEC-11: CLI-supplied input/output paths (`--file`, `--body-file`,
    /// `--notes-file`, `--output`, download directories) are resolved through
    /// this context, so they stay inside the workspace: relative paths are
    /// anchored at the workspace, `..` and absolute paths are rejected, and
    /// symlinks that resolve outside the workspace are refused.
    pub(crate) fn workspace_context(&self) -> Result<ToolContext, String> {
        ToolContext::new(&self.common.workspace).map_err(|e| e.to_string())
    }

    /// Resolve an existing input file inside the workspace.
    pub(crate) fn resolve_input(&self, path: &std::path::Path) -> Result<PathBuf, String> {
        let ctx = self.workspace_context()?;
        crate::security::WorkspaceSecurity::resolve_existing(&ctx, path).map_err(|e| e.to_string())
    }

    /// Resolve a new output file inside the workspace (creating missing
    /// parent directories component by component, verified inside it).
    pub(crate) fn resolve_output_file(&self, path: &std::path::Path) -> Result<PathBuf, String> {
        let ctx = self.workspace_context()?;
        crate::security::WorkspaceSecurity::resolve_new_creating(&ctx, path, true)
            .map(|(file, _)| file)
            .map_err(|e| e.to_string())
    }

    /// Resolve an output directory inside the workspace, creating it (and
    /// any missing parents) component by component. Every existing component
    /// and every created directory is verified to stay inside the workspace;
    /// a symlink in the middle of the path cannot redirect it outside.
    /// Returns the canonical absolute path.
    pub(crate) fn resolve_output_dir(&self, path: &std::path::Path) -> Result<PathBuf, String> {
        use std::path::Component;
        let ctx = self.workspace_context()?;
        let workspace = ctx.workspace();
        if path.is_absolute() {
            return Err(format!(
                "Permission denied: absolute paths are not allowed: {} (workspace: {})",
                path.display(),
                workspace.display()
            ));
        }
        let mut components: Vec<std::ffi::OsString> = Vec::new();
        for comp in path.components() {
            match comp {
                Component::CurDir => {}
                Component::Normal(part) => components.push(part.to_os_string()),
                Component::ParentDir => {
                    return Err("Invalid argument: '..' components are not allowed".into());
                }
                _ => {
                    return Err(format!(
                        "Permission denied: invalid path: {} (workspace: {})",
                        path.display(),
                        workspace.display()
                    ));
                }
            }
        }
        let mut current = workspace.to_path_buf();
        for part in components {
            let next = current.join(&part);
            match std::fs::canonicalize(&next) {
                Ok(canon) => {
                    if !canon.starts_with(workspace) {
                        return Err(format!(
                            "Permission denied: destination outside workspace: {} (workspace: {})",
                            path.display(),
                            workspace.display()
                        ));
                    }
                    if !canon.is_dir() {
                        return Err(format!(
                            "Execution failed: not a directory: {} (resolved to {})",
                            next.display(),
                            canon.display()
                        ));
                    }
                    current = canon;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    match std::fs::create_dir(&next) {
                        Ok(()) => {}
                        Err(create_err)
                            if create_err.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(create_err) => {
                            return Err(format!(
                                "cannot create output directory {}: {create_err}",
                                next.display()
                            ));
                        }
                    }
                    let canon = std::fs::canonicalize(&next).map_err(|e| {
                        format!("cannot create output directory {}: {e}", next.display())
                    })?;
                    if !canon.starts_with(workspace) || !canon.is_dir() {
                        let _ = std::fs::remove_dir(&next);
                        return Err(format!(
                            "Permission denied: destination outside workspace: {} (workspace: {})",
                            path.display(),
                            workspace.display()
                        ));
                    }
                    current = canon;
                }
                Err(e) => {
                    return Err(format!(
                        "cannot resolve output directory {}: {e}",
                        next.display()
                    ));
                }
            }
        }
        Ok(current)
    }

    /// Emit a JSON response (`machine`, serialized from `json`) when `--json`
    /// was requested, otherwise render the human summary (`human`). When
    /// `json` is `None` the value is itself the JSON payload and also the
    /// human-readable text when `--format text`.
    pub(crate) fn emit<T: serde::Serialize>(&self, json: &T, human: &str) -> ExitCode {
        if self.json {
            // `--json` selects JSON regardless of `--format`; `--pretty` applies
            // to either way of enabling JSON output.
            match crate::github::format::to_json(json, self.pretty) {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => self.fail(&e),
            }
        } else {
            print!("{human}");
            ExitCode::SUCCESS
        }
    }

    pub(crate) fn fail(&self, err: &GitHubError) -> ExitCode {
        if !self.quiet {
            eprintln!("{}", self.formatter.error(err));
        }
        match err {
            GitHubError::Validation { .. }
            | GitHubError::NotFound { .. }
            | GitHubError::Conflict { .. } => ExitCode::from(2),
            _ => ExitCode::from(1),
        }
    }
}

fn resolve_format(common: &CommonArgs, json: bool) -> Result<bool, String> {
    // `--json` is a shorthand for `--format json`, so `--json --pretty` is valid
    // even though `--format` keeps its `text` default.
    let effective_pretty = common.pretty && !json;
    let fmt = crate::cli::validate_format(&common.format, effective_pretty)?;
    match fmt {
        crate::common::format::ReportFormat::Json => Ok(true),
        crate::common::format::ReportFormat::Text => Ok(json),
        _ => Err("--format csv|ndjson is not supported for `git issue`".into()),
    }
}

async fn async_run(cmd: IssueCmd, global_repo: Option<String>) -> ExitCode {
    match cmd {
        IssueCmd::List(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            list_cmd(a).await
        }
        IssueCmd::View(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            view_cmd(a).await
        }
        IssueCmd::Create(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            create_cmd(a).await
        }
        IssueCmd::Edit(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            edit_cmd(a).await
        }
        IssueCmd::Close(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            close_cmd(a).await
        }
        IssueCmd::Reopen(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            reopen_cmd(a).await
        }
        IssueCmd::Search(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            search_cmd(a).await
        }
        IssueCmd::Comment(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            comment_cmd(a).await
        }
        IssueCmd::Comments(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            comments_cmd(a).await
        }
        IssueCmd::Label(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            label_cmd(a, true).await
        }
        IssueCmd::Unlabel(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            label_cmd(a, false).await
        }
        IssueCmd::Assign(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            assign_cmd(a, true).await
        }
        IssueCmd::Unassign(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            assign_cmd(a, false).await
        }
        IssueCmd::Labels(mut a) => {
            apply_global_repo(&mut a.github, global_repo.as_deref());
            labels_cmd(a).await
        }
    }
}

/// Merge `rtools git --repo owner/repo` into a subcommand's `--repo`; the
/// subcommand-level value wins when both are set.
fn apply_global_repo(github: &mut IssueCommonArgs, global_repo: Option<&str>) {
    github.repo = effective_repo(github.repo.as_ref(), global_repo);
}

/// Resolve the output mode for the `git github` / `git repo` family, which
/// share `--format` / `--json` / `--pretty` with `git issue`.
fn resolve_output(format: &str, pretty: bool, json: bool, sub: &str) -> Result<bool, String> {
    let effective_pretty = pretty && !json;
    let fmt = crate::cli::validate_format(format, effective_pretty)?;
    match fmt {
        crate::common::format::ReportFormat::Json => Ok(true),
        crate::common::format::ReportFormat::Text => Ok(json),
        _ => Err(format!("--format csv|ndjson is not supported for `{sub}`")),
    }
}

pub(crate) fn make_formatter(no_color: bool) -> OutputFormatter {
    if no_color {
        OutputFormatter::plain()
    } else {
        OutputFormatter::auto()
    }
}

pub(crate) async fn open_session(
    github: &IssueCommonArgs,
    json: bool,
) -> Result<(Session, bool), (ExitCode, String, bool)> {
    if github.common.quiet && resolve_format(&github.common, json).is_err() {
        return Err((ExitCode::from(2), String::new(), true));
    }
    let want_json = match resolve_format(&github.common, json) {
        Ok(j) => j,
        Err(e) => return Err((ExitCode::from(2), e, github.common.quiet)),
    };
    let ctx = match ToolContext::new(&github.common.workspace) {
        Ok(c) => c,
        Err(e) => return Err((ExitCode::from(1), e.to_string(), github.common.quiet)),
    };
    let config = GitHubConfig::load();
    let repo = match RepositoryResolver::resolve(
        &ctx,
        github.repo.as_deref(),
        config.default_repository(),
    ) {
        Ok(r) => r,
        Err(e) => return Err((ExitCode::from(1), e.to_string(), github.common.quiet)),
    };
    let client = match build_client(&config, github.api_url.as_deref()) {
        Ok(c) => c,
        Err(e) => return Err((ExitCode::from(1), e.to_string(), github.common.quiet)),
    };
    let quiet = github.common.quiet;
    let formatter = make_formatter(github.no_color);
    Ok((
        Session {
            common: github.common.clone(),
            formatter,
            json: want_json,
            pretty: github.common.pretty,
            quiet,
            repo,
            client,
        },
        want_json,
    ))
}

fn build_client(config: &GitHubConfig, api_url: Option<&str>) -> Result<GitHubClient, GitHubError> {
    let base = api_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| config.api_base().to_string());
    let timeout = std::time::Duration::from_secs(
        std::env::var("RTOOLS_GITHUB_TIMEOUT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(30),
    );
    GitHubClient::build(
        &base,
        config.token().map(crate::github::config::token_zeroizing),
        timeout,
    )
}

macro_rules! ready {
    ($session:expr, $res:expr) => {
        match $session {
            Ok((s, _)) => s,
            Err((code, msg, quiet)) => {
                if !quiet && !msg.is_empty() {
                    eprintln!("error: {msg}");
                }
                return code;
            }
        }
    };
}

async fn list_cmd(args: IssueListArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let state = match IssueState::parse(&args.state) {
        Ok(s) => s,
        Err(e) => return session.fail(&e),
    };
    let sort = match args.sort.as_deref() {
        Some(s) => match IssueSort::parse(s) {
            Ok(v) => Some(v),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let direction = match args.direction.as_deref() {
        Some(s) => match SortDirection::parse(s) {
            Ok(v) => Some(v),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let opts = IssueListOptions {
        state,
        author: args.author,
        assignee: args.assignee,
        labels: args.label,
        milestone: args.milestone,
        creator: args.creator,
        mentioned: args.mentioned,
        sort,
        direction,
        limit: args.limit,
        page: args.page,
    };
    let service = IssueService::new(session.client.clone());
    let items = match service.list(&session.repo, &opts).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = IssueListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.issue_table(&payload);
    session.emit(&payload, &text)
}

async fn view_cmd(args: IssueViewArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let client = session.client.clone();
    let issue_service = IssueService::new(client.clone());
    let issue = match issue_service.view(&session.repo, args.number).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let comment_service = CommentService::new(client);
    let comments = match comment_service
        .list(
            &session.repo,
            args.number,
            &CommentListOptions {
                limit: args.limit,
                page: None,
            },
        )
        .await
    {
        Ok(c) => c,
        Err(e) => return session.fail(&e),
    };
    let payload = IssueDetailJson {
        repository: session.repo.full_name(),
        issue,
        comments,
    };
    let text = session.formatter.issue_detail(&payload);
    session.emit(&payload, &text)
}

/// Everything collected for `issue create`, either from flags or prompts.
#[derive(Debug, Clone, Default)]
struct CreateInput {
    title: String,
    body: Option<String>,
    labels: Vec<String>,
    assignees: Vec<String>,
    milestone: String,
}

/// Initial values for the interactive `issue edit` selection prompts.
#[derive(Debug, Clone, Default)]
struct EditInput {
    title: String,
    /// `None` = leave the label set unchanged (not asked).
    labels: Option<Vec<String>>,
    /// `None` = leave assignees unchanged (not asked).
    assignees: Option<Vec<String>>,
    /// `None` = leave the milestone unchanged (not asked).
    milestone: Option<String>,
}

/// Repository choices offered by the interactive wizard.
#[derive(Debug, Clone, Default)]
pub(crate) struct WizardChoices {
    pub(crate) labels: Vec<LabelJson>,
    pub(crate) assignees: Vec<String>,
    pub(crate) milestones: Vec<String>,
}

/// Parse the answer to a yes/no prompt. Empty is taken as the default.
pub(crate) fn parse_confirm(input: &str) -> Option<bool> {
    match input.trim().to_ascii_lowercase().as_str() {
        "" | "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

/// Read one line from `reader`, returning `None` on EOF.
pub(crate) fn read_line_from<R: std::io::BufRead>(
    reader: &mut R,
) -> Result<Option<String>, String> {
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("stdin: {e}"))?;
    if n == 0 {
        Ok(None)
    } else {
        Ok(Some(line.trim_end_matches(['\r', '\n']).to_string()))
    }
}

/// Read a multi-line description from `reader` until a line containing only
/// `.` or EOF. An empty first line means "no description".
pub(crate) fn read_description<R: std::io::BufRead>(
    reader: &mut R,
) -> Result<Option<String>, String> {
    let mut body = String::new();
    while let Some(line) = read_line_from(reader)? {
        if line.trim() == "." || (line.is_empty() && body.is_empty()) {
            break;
        }
        body.push_str(&line);
        body.push('\n');
    }
    let trimmed = body.trim_end_matches('\n').to_string();
    if trimmed.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed))
    }
}

// ---------------------------------------------------------------------------
// Interactive selection helpers (pure, unit-tested)
// ---------------------------------------------------------------------------

/// Whether a candidate matches a selection search query (case-insensitive
/// substring). An empty query matches everything.
pub(crate) fn matches_filter(candidate: &str, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    q.is_empty() || candidate.to_ascii_lowercase().contains(&q)
}

/// One line of the selection menu: `[x] name  (description)` or `[ ] name`.
fn format_choice_label(label: &LabelJson, selected: bool) -> String {
    let mark = if selected { "[x]" } else { "[ ]" };
    match label
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(desc) => format!("{mark} {}  ({desc})", label.name),
        None => format!("{mark} {}", label.name),
    }
}

/// A selectable entry: the value that is stored and an optional secondary
/// text (e.g. a label's description) shown next to the name.
#[derive(Debug, Clone)]
pub(crate) struct Choice {
    pub(crate) name: String,
    pub(crate) detail: Option<String>,
}

impl Choice {
    pub(crate) fn plain(name: &str) -> Self {
        Self {
            name: name.to_string(),
            detail: None,
        }
    }

    pub(crate) fn label(label: &LabelJson) -> Self {
        Self {
            name: label.name.clone(),
            detail: label
                .description
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
        }
    }

    /// Whether the choice matches a search/filter query. Both the name and
    /// the detail text are searched.
    fn matches(&self, query: &str) -> bool {
        matches_filter(&self.name, query)
            || self
                .detail
                .as_deref()
                .is_some_and(|d| matches_filter(d, query))
    }

    /// Render as `[x] name  (detail)`.
    fn render(&self, selected: bool) -> String {
        format_choice_label(
            &LabelJson {
                name: self.name.clone(),
                color: None,
                description: self.detail.clone(),
            },
            selected,
        )
    }
}

/// Instruction line shown above a selection menu.
fn selection_help(kind: &str, count: usize, allow_empty: bool) -> String {
    let skip = if allow_empty {
        "empty = none/skip"
    } else {
        "empty = keep current"
    };
    format!(
        "{kind} ({count} available) — numbers to toggle (e.g. `1` or `1,3`), text to search, `-N` remove, `!N` add, `all` every item, `none` clear, `?text` filter, `{skip}`:"
    )
}

/// Render the numbered candidate list with selection marks.
fn render_choices(out: &mut dyn std::io::Write, candidates: &[Choice], selected: &[String]) {
    for (i, choice) in candidates.iter().enumerate() {
        let marked = selected
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&choice.name));
        let _ = writeln!(out, "  {:>2}) {}", i + 1, choice.render(marked));
    }
}

/// What a non-empty selection answer means.
enum SelectAction {
    /// Replace the selection with this set (toggle/add/remove/all/none).
    Update(Vec<String>),
    /// Show only the candidates matching this text.
    Filter(String),
    /// The answer was invalid; show the message and re-ask.
    Error(String),
}

/// Parse a selection answer against the candidates currently displayed.
fn parse_select_action(input: &str, candidates: &[Choice], current: &[String]) -> SelectAction {
    let trimmed = input.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower == "all" {
        return SelectAction::Update(candidates.iter().map(|c| c.name.clone()).collect());
    }
    if lower == "none" {
        return SelectAction::Update(Vec::new());
    }
    // `?query` forces a filter (the list is not modified).
    if let Some(query) = trimmed.strip_prefix('?') {
        return SelectAction::Filter(query.trim().to_string());
    }
    let mut next: Vec<String> = current.to_vec();
    let mut changed = false;
    let mut saw_numeric = false;
    for raw in trimmed.split(',') {
        let tok = raw.trim();
        if tok.is_empty() {
            continue;
        }
        let (mode, rest) = if let Some(rest) = tok.strip_prefix('-') {
            ('-', rest)
        } else if let Some(rest) = tok.strip_prefix('!') {
            ('+', rest)
        } else if let Some(rest) = tok.strip_prefix('+') {
            ('+', rest)
        } else {
            ('~', tok)
        };
        let Ok(pos) = rest.trim().parse::<usize>() else {
            continue;
        };
        saw_numeric = true;
        if pos == 0 || pos > candidates.len() {
            return SelectAction::Error(format!(
                "selection {tok:?} is out of range (1..={})",
                candidates.len()
            ));
        }
        let name = &candidates[pos - 1].name;
        let present = next.iter().position(|x| x.eq_ignore_ascii_case(name));
        match mode {
            '-' | '~' if present.is_some() => {
                next.remove(present.unwrap());
                changed = true;
            }
            '-' => {}
            _ if present.is_none() => {
                next.push(name.clone());
                changed = true;
            }
            _ => {}
        }
    }
    if changed {
        return SelectAction::Update(next);
    }
    if saw_numeric {
        // Valid number(s), but nothing changed (e.g. `-N` on an unselected
        // item or the same number twice): keep the selection as-is.
        return SelectAction::Update(next);
    }
    // Not a number: treat the text as a search. A query that matches exactly
    // one candidate selects/toggles it; anything else filters the list.
    let matches: Vec<&Choice> = candidates.iter().filter(|c| c.matches(trimmed)).collect();
    if matches.len() == 1 {
        let name = &matches[0].name;
        match next.iter().position(|x| x.eq_ignore_ascii_case(name)) {
            Some(i) => {
                next.remove(i);
            }
            None => next.push(name.clone()),
        }
        return SelectAction::Update(next);
    }
    SelectAction::Filter(trimmed.to_string())
}

/// Multi-select loop: the user toggles numbered items (optionally searching by
/// text) until a blank line. Returns the selected set, or `None` on EOF
/// (wizard aborted).
pub(crate) fn prompt_multi_select<R: std::io::BufRead, W: std::io::Write>(
    reader: &mut R,
    out: &mut W,
    header: &str,
    candidates: &[Choice],
    initial: &[String],
    allow_empty: bool,
) -> Result<Option<Vec<String>>, String> {
    let _ = writeln!(out, "{header}");
    let _ = out.flush();
    if candidates.is_empty() {
        let _ = writeln!(out, "(no options available; empty keeps current)");
        let _ = out.flush();
        return Ok(Some(initial.to_vec()));
    }
    let mut selected: Vec<String> = initial.to_vec();
    let mut visible: Vec<&Choice> = candidates.iter().collect();
    let mut filter: Option<String> = None;
    loop {
        let _ = writeln!(
            out,
            "{}",
            selection_help("Select", visible.len(), allow_empty)
        );
        if let Some(q) = &filter {
            let _ = writeln!(out, "Filter: {q:?} (empty input clears the filter)");
        }
        if visible.is_empty() {
            let _ = writeln!(out, "(no matches; empty input clears the filter)");
        } else {
            let shown: Vec<Choice> = visible.iter().map(|c| (*c).clone()).collect();
            render_choices(out, &shown, &selected);
        }
        let _ = write!(out, "Select: ");
        let _ = out.flush();
        match read_line_from(reader)? {
            None => return Ok(None),
            Some(line) if line.trim().is_empty() => {
                if filter.is_some() && visible.is_empty() {
                    // Clear the filter instead of ending with an empty menu.
                    filter = None;
                    visible = candidates.iter().collect();
                    continue;
                }
                return Ok(Some(selected));
            }
            Some(line) => {
                let shown: Vec<Choice> = visible.iter().map(|c| (*c).clone()).collect();
                match parse_select_action(&line, &shown, &selected) {
                    SelectAction::Update(next) => {
                        selected = next;
                        if filter.is_some() {
                            // Keep the filtered view after a toggle.
                            let q = filter.clone().unwrap_or_default();
                            visible = candidates.iter().filter(|c| c.matches(&q)).collect();
                        }
                    }
                    SelectAction::Filter(q) => {
                        if q.is_empty() {
                            filter = None;
                            visible = candidates.iter().collect();
                        } else {
                            visible = candidates.iter().filter(|c| c.matches(&q)).collect();
                            filter = Some(q);
                        }
                    }
                    SelectAction::Error(msg) => {
                        let _ = writeln!(out, "{msg}");
                    }
                }
            }
        }
    }
}

/// Single-choice prompt for the milestone: numbered list, blank keeps the
/// current value, `none` clears it (sets the answer to `none`).
pub(crate) fn prompt_single_select<R: std::io::BufRead, W: std::io::Write>(
    reader: &mut R,
    out: &mut W,
    header: &str,
    candidates: &[String],
    current: &str,
) -> Result<Option<String>, String> {
    let _ = writeln!(out, "{header}");
    let _ = out.flush();
    if candidates.is_empty() {
        let _ = writeln!(
            out,
            "(no milestones available; empty keeps current, `none` clears)"
        );
        let _ = out.flush();
        return Ok(Some(current.to_string()));
    }
    let selected = current.to_string();
    loop {
        for (i, name) in candidates.iter().enumerate() {
            let mark = if name.eq_ignore_ascii_case(&selected) {
                "[x]"
            } else {
                "[ ]"
            };
            let _ = writeln!(out, "  {:>2}) {mark} {}", i + 1, name);
        }
        let _ = writeln!(
            out,
            "Select (number or title, `none` clears, empty keeps current{}):",
            if selected.is_empty() {
                String::new()
            } else {
                format!(" [{selected}]")
            }
        );
        let _ = write!(out, "Select: ");
        let _ = out.flush();
        match read_line_from(reader)? {
            None => return Ok(None),
            Some(line) if line.trim().is_empty() => return Ok(Some(selected)),
            Some(line) => {
                let t = line.trim();
                if t.eq_ignore_ascii_case("none") {
                    return Ok(Some("none".to_string()));
                }
                if let Ok(n) = t.parse::<usize>() {
                    if n >= 1 && n <= candidates.len() {
                        return Ok(Some(candidates[n - 1].clone()));
                    }
                    let _ = writeln!(
                        out,
                        "selection {t:?} is out of range (1..={})",
                        candidates.len()
                    );
                    continue;
                }
                if let Some(found) = candidates.iter().find(|c| c.eq_ignore_ascii_case(t)) {
                    return Ok(Some(found.clone()));
                }
                // Try a prefix/substring search so long lists are easier to use.
                let hits: Vec<&String> =
                    candidates.iter().filter(|c| matches_filter(c, t)).collect();
                if hits.len() == 1 {
                    return Ok(Some(hits[0].clone()));
                }
                if hits.len() > 1 {
                    let _ = writeln!(out, "multiple milestones match {t:?}:");
                    for hit in hits {
                        let _ = writeln!(out, "  - {hit}");
                    }
                    continue;
                }
                let _ = writeln!(out, "unknown milestone {t:?}");
            }
        }
    }
}

/// Prompted fields, parameterised over the input/output streams so the flow
/// can be tested without a TTY.
fn prompt_create_input<R: std::io::BufRead, W: std::io::Write>(
    reader: &mut R,
    out: &mut W,
    prefill: &CreateInput,
    choices: &WizardChoices,
    ask_labels: bool,
    ask_assignees: bool,
    ask_milestone: bool,
) -> Result<Option<CreateInput>, String> {
    let _ = writeln!(out, "Create GitHub Issue");
    let _ = out.flush();

    let mut input = prefill.clone();

    // Title (required).
    let title = if input.title.trim().is_empty() {
        loop {
            let _ = write!(out, "Title:\n> ");
            let _ = out.flush();
            match read_line_from(reader)? {
                Some(line) if !line.trim().is_empty() => break Some(line.trim().to_string()),
                Some(_) => {
                    let _ = writeln!(out, "Title is required.");
                }
                None => break None,
            }
        }
    } else {
        Some(input.title.trim().to_string())
    };
    let Some(title) = title else {
        return Err("issue title is required (use --title or run interactively)".into());
    };
    input.title = title;

    // Description (only when not supplied via --body / --body-file).
    if input.body.is_none() {
        let _ = writeln!(
            out,
            "Description (end with a line containing only '.'; empty line skips):"
        );
        let _ = write!(out, "> ");
        let _ = out.flush();
        input.body = read_description(reader)?;
    }

    if ask_labels && input.labels.is_empty() {
        let candidates: Vec<Choice> = choices.labels.iter().map(Choice::label).collect();
        match prompt_multi_select(reader, out, "Labels:", &candidates, &[], true)? {
            Some(selected) => input.labels = selected,
            None => return Ok(None),
        }
    }

    if ask_assignees && input.assignees.is_empty() {
        let candidates: Vec<Choice> = choices.assignees.iter().map(|a| Choice::plain(a)).collect();
        match prompt_multi_select(reader, out, "Assignees (logins):", &candidates, &[], true)? {
            Some(selected) => input.assignees = selected,
            None => return Ok(None),
        }
    }

    if ask_milestone && input.milestone.trim().is_empty() {
        match prompt_single_select(reader, out, "Milestone:", &choices.milestones, "")? {
            Some(selected) => input.milestone = selected,
            None => return Ok(None),
        }
    }

    // Confirmation; EOF (Ctrl-D) aborts without creating anything.
    loop {
        let _ = write!(out, "Confirm creation? [Y/n] ");
        let _ = out.flush();
        match read_line_from(reader)? {
            None => return Ok(None),
            Some(line) => match parse_confirm(&line) {
                Some(true) => return Ok(Some(input)),
                Some(false) => return Ok(None),
                None => {
                    let _ = writeln!(out, "Please answer y or n.");
                }
            },
        }
    }
}

/// Interactive labels/assignees/milestone selection for `issue edit`.
fn prompt_edit_input<R: std::io::BufRead, W: std::io::Write>(
    reader: &mut R,
    out: &mut W,
    choices: &WizardChoices,
    prefill: &EditInput,
    ask_labels: bool,
    ask_assignees: bool,
    ask_milestone: bool,
) -> Result<Option<EditInput>, String> {
    let _ = writeln!(out, "Edit GitHub Issue: {}", prefill.title);
    let _ = out.flush();
    let mut input = prefill.clone();

    if ask_labels {
        let candidates: Vec<Choice> = choices.labels.iter().map(Choice::label).collect();
        let current = input.labels.clone().unwrap_or_default();
        match prompt_multi_select(reader, out, "Labels:", &candidates, &current, true)? {
            Some(selected) => input.labels = Some(selected),
            None => return Ok(None),
        }
    }
    if ask_assignees {
        let candidates: Vec<Choice> = choices.assignees.iter().map(|a| Choice::plain(a)).collect();
        let current = input.assignees.clone().unwrap_or_default();
        match prompt_multi_select(
            reader,
            out,
            "Assignees (logins):",
            &candidates,
            &current,
            true,
        )? {
            Some(selected) => input.assignees = Some(selected),
            None => return Ok(None),
        }
    }
    if ask_milestone {
        let current = input.milestone.clone().unwrap_or_default();
        match prompt_single_select(reader, out, "Milestone:", &choices.milestones, &current)? {
            Some(selected) => input.milestone = Some(selected),
            None => return Ok(None),
        }
    }
    Ok(Some(input))
}

async fn create_cmd(args: IssueCreateArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let mut title = args.title.clone();
    let mut body = args.body.clone();
    if let Some(file) = args.body_file.as_deref() {
        match read_text_file(&session, file) {
            Ok(text) => body = Some(text),
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                return ExitCode::from(1);
            }
        }
    }
    let mut labels = args.labels.clone();
    let mut assignees = args.assignees.clone();
    let mut milestone = args.milestone.clone();

    // Interactive wizard when the user runs `issue create` without any flags
    // (`--title`, `--body`, `--body-file`, `--labels`, `--assignees`,
    // `--milestone`), or explicitly requested `--interactive` for the body.
    let interactive_body = args.interactive && body.is_none() && args.body_file.is_none();
    let wizard = title.is_none();
    if wizard || interactive_body {
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            let msg = if wizard {
                "missing --title for non-interactive input; pass --title (and --body/--body-file)"
                    .to_string()
            } else {
                "--interactive requires a TTY on stdin; use --body or --body-file".to_string()
            };
            if !session.quiet {
                eprintln!("error: {msg}");
            }
            return ExitCode::from(2);
        }
        let prefill = CreateInput {
            title: title.clone().unwrap_or_default(),
            body: body.clone(),
            labels: labels.clone(),
            assignees: assignees.clone(),
            milestone: milestone.clone().unwrap_or_default(),
        };
        // Fetch available labels/assignees/milestones up front; failures are
        // non-fatal (the user can still type the values as text).
        let service = IssueService::new(session.client.clone());
        let choices = WizardChoices {
            labels: service
                .list_labels(&session.repo, 0)
                .await
                .unwrap_or_default(),
            assignees: service
                .list_assignees(&session.repo, 0)
                .await
                .unwrap_or_default(),
            milestones: MilestoneService::new(session.client.clone())
                .list(&session.repo, IssueState::All, 0, None)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|m| m.title)
                .collect(),
        };
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut out = std::io::stdout();
        let result = if wizard && !args.interactive {
            // Full wizard: Title, Description, Labels, Assignees, Milestone, Confirm.
            prompt_create_input(&mut reader, &mut out, &prefill, &choices, true, true, true)
        } else {
            // `--interactive` only adds the missing prompts to the given flags.
            let ask_labels = labels.is_empty();
            let ask_assignees = assignees.is_empty();
            let ask_milestone = milestone.is_none();
            prompt_create_input(
                &mut reader,
                &mut out,
                &prefill,
                &choices,
                ask_labels,
                ask_assignees,
                ask_milestone,
            )
        };
        match result {
            Ok(Some(input)) => {
                title = Some(input.title);
                body = input.body;
                labels = input.labels;
                assignees = input.assignees;
                milestone = if input.milestone.trim().is_empty() {
                    None
                } else {
                    Some(input.milestone)
                };
            }
            Ok(None) => {
                if !session.quiet {
                    eprintln!("Issue creation cancelled.");
                }
                return ExitCode::SUCCESS;
            }
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                return ExitCode::from(2);
            }
        }
    }

    let Some(title) = title else {
        if !session.quiet {
            eprintln!("error: issue title is required (use --title or run interactively)");
        }
        return ExitCode::from(2);
    };
    let service = IssueService::new(session.client.clone());
    let milestone = match milestone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(reference) => match service
            .resolve_milestone_ref(&session.repo, reference)
            .await
        {
            Ok(n) => Some(n),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let opts = IssueCreateOptions {
        title,
        body,
        labels,
        assignees,
        milestone,
    };
    let created = match service.create(&session.repo, &opts).await {
        Ok(c) => c,
        Err(e) => return session.fail(&e),
    };
    let payload = IssueResultJson {
        repository: session.repo.full_name(),
        issue: created.issue.clone(),
    };
    let text =
        session
            .formatter
            .issue_changed("created", &session.repo.full_name(), &created.issue);
    session.emit(&payload, &text)
}

async fn edit_cmd(args: IssueEditArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    // `--labels` (replace) and `--add-label`/`--remove-label` (additive) are
    // mutually exclusive: mixing them is a usage error (exit 2).
    let additive = !args.add_label.is_empty() || !args.remove_label.is_empty();
    if args.labels.is_some() && additive {
        if !session.quiet {
            eprintln!(
                "error: --labels cannot be combined with --add-label/--remove-label; use either the replace form (--labels) or the additive form"
            );
        }
        return ExitCode::from(2);
    }
    let body = match args.body_file.as_deref() {
        Some(file) => match read_text_file(&session, file) {
            Ok(text) => Some(text),
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                return ExitCode::from(1);
            }
        },
        None => args.body.clone(),
    };
    let state = match args.state.as_deref() {
        Some(s) => match IssueState::parse(s) {
            Ok(IssueState::All) => {
                if !session.quiet {
                    eprintln!("error: --state must be open or closed for edit");
                }
                return ExitCode::from(2);
            }
            Ok(st) => Some(st),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let service = IssueService::new(session.client.clone());

    let mut title = args.title.clone();
    let mut labels_edit = args.labels.clone();
    let mut add_labels = args.add_label.clone();
    let mut remove_labels = args.remove_label.clone();
    let mut assignees_edit = args.assignees.clone();
    let mut milestone_edit = args.milestone.clone();

    // Interactive selection: `--interactive`, or `edit <N>` with no edit
    // flags at all, and a TTY on stdin. Non-TTY falls through to the normal
    // validation ("nothing to edit", exit 2).
    let no_flags = title.is_none()
        && body.is_none()
        && labels_edit.is_none()
        && !additive
        && assignees_edit.is_none()
        && milestone_edit.is_none()
        && state.is_none()
        && args.state_reason.is_none();
    let want_wizard =
        (args.interactive || no_flags) && std::io::IsTerminal::is_terminal(&std::io::stdin());
    if want_wizard {
        let current = match service.view(&session.repo, args.number).await {
            Ok(i) => i,
            Err(e) => return session.fail(&e),
        };
        let choices = WizardChoices {
            labels: service
                .list_labels(&session.repo, 0)
                .await
                .unwrap_or_default(),
            assignees: service
                .list_assignees(&session.repo, 0)
                .await
                .unwrap_or_default(),
            milestones: MilestoneService::new(session.client.clone())
                .list(&session.repo, IssueState::All, 0, None)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|m| m.title)
                .collect(),
        };
        let ask_labels = labels_edit.is_none() && !additive;
        let ask_assignees = assignees_edit.is_none();
        let ask_milestone = milestone_edit.is_none();
        let prefill = EditInput {
            title: title.clone().unwrap_or_default(),
            labels: if ask_labels {
                Some(current.labels.clone())
            } else {
                None
            },
            assignees: if ask_assignees {
                Some(current.assignees.clone())
            } else {
                None
            },
            milestone: if ask_milestone {
                Some(current.milestone.clone().unwrap_or_default())
            } else {
                None
            },
        };
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut out = std::io::stdout();
        match prompt_edit_input(
            &mut reader,
            &mut out,
            &choices,
            &prefill,
            ask_labels,
            ask_assignees,
            ask_milestone,
        ) {
            Ok(Some(input)) => {
                if ask_labels {
                    // The prompt returns the full target label set; turn it
                    // into an additive diff against the current labels.
                    let target = input.labels.clone().unwrap_or_default();
                    for l in &current.labels {
                        if !target.iter().any(|n| n.eq_ignore_ascii_case(l)) {
                            remove_labels.push(l.clone());
                        }
                    }
                    for l in &target {
                        if !current.labels.iter().any(|c| c.eq_ignore_ascii_case(l)) {
                            add_labels.push(l.clone());
                        }
                    }
                }
                if ask_assignees {
                    assignees_edit = input.assignees.clone();
                }
                if ask_milestone {
                    milestone_edit = input.milestone.clone();
                }
            }
            Ok(None) => {
                if !session.quiet {
                    eprintln!("Issue edit cancelled.");
                }
                return ExitCode::SUCCESS;
            }
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                return ExitCode::from(2);
            }
        }
    }

    let milestone = match milestone_edit
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(m) if m.eq_ignore_ascii_case("none") => Some(MilestoneUpdate::Clear),
        Some(reference) => match service
            .resolve_milestone_ref(&session.repo, reference)
            .await
        {
            Ok(n) => Some(MilestoneUpdate::Set(n)),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let update = IssueUpdate {
        title: title.take(),
        body,
        state,
        state_reason: args.state_reason,
        labels: labels_edit.take(),
        add_labels,
        remove_labels,
        assignees: assignees_edit,
        milestone,
    };
    let issue = match service.edit(&session.repo, args.number, &update).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let text = session
        .formatter
        .issue_changed("updated", &session.repo.full_name(), &issue);
    session.emit(
        &IssueResultJson {
            repository: session.repo.full_name(),
            issue,
        },
        &text,
    )
}

async fn close_cmd(args: IssueCloseArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = IssueService::new(session.client.clone());
    let issue = match service
        .close(&session.repo, args.number, args.reason.as_deref())
        .await
    {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let text = session
        .formatter
        .issue_changed("closed", &session.repo.full_name(), &issue);
    session.emit(
        &IssueStateJson {
            repository: session.repo.full_name(),
            changed: true,
            issue: issue.clone(),
        },
        &text,
    )
}

async fn reopen_cmd(args: IssueNumberArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = IssueService::new(session.client.clone());
    let issue = match service.reopen(&session.repo, args.number).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let text = session
        .formatter
        .issue_changed("reopened", &session.repo.full_name(), &issue);
    session.emit(
        &IssueStateJson {
            repository: session.repo.full_name(),
            changed: true,
            issue: issue.clone(),
        },
        &text,
    )
}

async fn search_cmd(args: IssueSearchArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let query = args.query.join(" ").trim().to_string();
    let type_ = match SearchType::parse(&args.type_) {
        Ok(t) => t,
        Err(e) => return session.fail(&e),
    };
    let state = match args.state.as_deref() {
        Some(s) => match IssueState::parse(s) {
            Ok(st) => Some(st),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let reason = match args.reason.as_deref() {
        Some(r) => match SearchReason::parse(r) {
            Ok(v) => Some(v),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let service = IssueService::new(session.client.clone());
    let opts = IssueSearchOptions {
        query,
        state,
        type_,
        reason,
        limit: args.limit,
        page: args.page,
    };
    let items = match service.search(&session.repo, &opts).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = IssueListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.issue_table(&payload);
    session.emit(&payload, &text)
}

pub(crate) fn read_comment_text(
    session: &Session,
    message: Option<&str>,
    file: Option<&PathBuf>,
) -> Result<String, (ExitCode, String)> {
    if let Some(file) = file {
        let resolved = session.resolve_input(file).map_err(|msg| {
            (
                ExitCode::from(1),
                format!("cannot read --file {}: {msg}", file.display()),
            )
        })?;
        let text = std::fs::read_to_string(&resolved).map_err(|e| {
            (
                ExitCode::from(1),
                format!("cannot read --file {}: {e}", file.display()),
            )
        })?;
        return Ok(normalize_markdown(text));
    }
    if let Some(msg) = message {
        return Ok(normalize_markdown(msg.to_string()));
    }
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf).map_err(|e| {
        (
            ExitCode::from(1),
            format!("cannot read comment from stdin: {e}"),
        )
    })?;
    Ok(normalize_markdown(buf))
}

/// Preserve Markdown verbatim; only normalize CRLF line endings.
fn normalize_markdown(text: String) -> String {
    text.replace("\r\n", "\n")
}

async fn comment_cmd(args: IssueCommentArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let body = match read_comment_text(&session, args.message.as_deref(), args.file.as_ref()) {
        Ok(b) => b,
        Err((code, msg)) => {
            if !session.quiet {
                eprintln!("error: {msg}");
            }
            return code;
        }
    };
    let service = CommentService::new(session.client.clone());
    let created = match service
        .create(&session.repo, args.number, &CommentCreateOptions { body })
        .await
    {
        Ok(c) => c,
        Err(e) => return session.fail(&e),
    };
    let payload = IssueCommentJson {
        repository: session.repo.full_name(),
        issue: args.number,
        comment: created.clone(),
    };
    let text = session
        .formatter
        .comment_created(&session.repo.full_name(), args.number, &created);
    session.emit(&payload, &text)
}

async fn comments_cmd(args: IssueCommentsArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = CommentService::new(session.client.clone());
    let comments = match service
        .list(
            &session.repo,
            args.number,
            &CommentListOptions {
                limit: args.limit,
                page: args.page,
            },
        )
        .await
    {
        Ok(c) => c,
        Err(e) => return session.fail(&e),
    };
    let payload = CommentListJson {
        repository: session.repo.full_name(),
        issue: args.number,
        count: comments.len(),
        items: comments.clone(),
    };
    let text = session
        .formatter
        .comment_list(&session.repo.full_name(), args.number, &comments);
    session.emit(&payload, &text)
}

async fn label_cmd(args: IssueLabelArgs, add: bool) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = IssueService::new(session.client.clone());
    let result = if add {
        service.label(&session.repo, args.number, &args.label).await
    } else {
        service
            .unlabel(&session.repo, args.number, &args.label)
            .await
    };
    let issue = match result {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let verb = if add { "labeled" } else { "unlabeled" };
    let text = session
        .formatter
        .issue_changed(verb, &session.repo.full_name(), &issue);
    session.emit(
        &IssueResultJson {
            repository: session.repo.full_name(),
            issue,
        },
        &text,
    )
}

async fn assign_cmd(args: IssueAssignArgs, add: bool) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = IssueService::new(session.client.clone());
    let result = if add {
        service
            .assign(&session.repo, args.number, &args.assignee)
            .await
    } else {
        service
            .unassign(&session.repo, args.number, &args.assignee)
            .await
    };
    let issue = match result {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let verb = if add { "assigned" } else { "unassigned" };
    let text = session
        .formatter
        .issue_changed(verb, &session.repo.full_name(), &issue);
    session.emit(
        &IssueResultJson {
            repository: session.repo.full_name(),
            issue,
        },
        &text,
    )
}

async fn labels_cmd(args: IssueLabelsArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = IssueService::new(session.client.clone());
    let items = match service.list_labels(&session.repo, args.limit).await {
        Ok(l) => l,
        Err(e) => return session.fail(&e),
    };
    let payload = LabelListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.label_list(&payload);
    session.emit(&payload, &text)
}

/// Read a text file safely: relative paths resolve against the cwd, and
/// absolute paths are allowed (the user explicitly passed --file).
pub(crate) fn read_text_file(session: &Session, path: &std::path::Path) -> Result<String, String> {
    let resolved = session.resolve_input(path)?;
    std::fs::read_to_string(&resolved).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Parse an issue number helper used in unit tests.
pub fn parse_issue_number(s: &str) -> Result<u64, String> {
    let trimmed = s.trim().trim_start_matches('#');
    trimmed
        .parse::<u64>()
        .map_err(|_| format!("invalid issue number {s:?}"))
}

// ---------------------------------------------------------------------------
// `rtools git milestone ...` — repository milestone CRUD
// ---------------------------------------------------------------------------

async fn milestone_list_cmd(args: MilestoneListArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let state = match IssueState::parse(&args.state) {
        Ok(s) => s,
        Err(e) => return session.fail(&e),
    };
    let service = MilestoneService::new(session.client.clone());
    let items = match service
        .list(&session.repo, state, args.limit, args.page)
        .await
    {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = MilestoneListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.milestone_list(&payload);
    session.emit(&payload, &text)
}

async fn milestone_view_cmd(args: MilestoneNumberArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = MilestoneService::new(session.client.clone());
    let milestone = match service.view(&session.repo, args.number).await {
        Ok(m) => m,
        Err(e) => return session.fail(&e),
    };
    let payload = MilestoneResultJson {
        repository: session.repo.full_name(),
        milestone: milestone.clone(),
    };
    let text = session
        .formatter
        .milestone_detail(&session.repo.full_name(), &milestone);
    session.emit(&payload, &text)
}

async fn milestone_create_cmd(args: MilestoneCreateArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = MilestoneService::new(session.client.clone());
    let opts = MilestoneCreateOptions {
        title: args.title,
        state: args.state,
        description: args.description,
        due_on: args.due_on,
    };
    let milestone = match service.create(&session.repo, &opts).await {
        Ok(m) => m,
        Err(e) => return session.fail(&e),
    };
    let text =
        session
            .formatter
            .milestone_changed("created", &session.repo.full_name(), &milestone);
    session.emit(
        &MilestoneResultJson {
            repository: session.repo.full_name(),
            milestone,
        },
        &text,
    )
}

async fn milestone_edit_cmd(args: MilestoneEditArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = MilestoneService::new(session.client.clone());
    let update = MilestoneUpdateOptions {
        title: args.title,
        state: args.state,
        description: args.description,
        due_on: args.due_on,
    };
    let milestone = match service.edit(&session.repo, args.number, &update).await {
        Ok(m) => m,
        Err(e) => return session.fail(&e),
    };
    let text =
        session
            .formatter
            .milestone_changed("updated", &session.repo.full_name(), &milestone);
    session.emit(
        &MilestoneResultJson {
            repository: session.repo.full_name(),
            milestone,
        },
        &text,
    )
}

async fn milestone_delete_cmd(args: MilestoneDeleteArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = MilestoneService::new(session.client.clone());
    if let Err(e) = service.delete(&session.repo, args.number).await {
        return session.fail(&e);
    }
    let payload = DeletedJson {
        repository: session.repo.full_name(),
        deleted: format!("milestone#{}", args.number),
    };
    let text = session
        .formatter
        .milestone_deleted(&session.repo.full_name(), args.number);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// `rtools git label ...` — repository label CRUD
// ---------------------------------------------------------------------------

async fn label_list_cmd(args: LabelListArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = LabelService::new(session.client.clone());
    let items = match service.list(&session.repo, args.limit, args.page).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = LabelListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.label_list(&payload);
    session.emit(&payload, &text)
}

async fn label_view_cmd(args: LabelNameArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = LabelService::new(session.client.clone());
    let label = match service.view(&session.repo, &args.name).await {
        Ok(l) => l,
        Err(e) => return session.fail(&e),
    };
    let payload = LabelResultJson {
        repository: session.repo.full_name(),
        label: label.clone(),
    };
    let text = session
        .formatter
        .label_detail(&session.repo.full_name(), &label);
    session.emit(&payload, &text)
}

async fn label_create_cmd(args: LabelCreateArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = LabelService::new(session.client.clone());
    let opts = LabelCreateOptions {
        name: args.name,
        color: args.color,
        description: args.description,
    };
    let label = match service.create(&session.repo, &opts).await {
        Ok(l) => l,
        Err(e) => return session.fail(&e),
    };
    let text = session
        .formatter
        .label_changed("created", &session.repo.full_name(), &label);
    session.emit(
        &LabelResultJson {
            repository: session.repo.full_name(),
            label,
        },
        &text,
    )
}

async fn label_edit_cmd(args: LabelEditArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = LabelService::new(session.client.clone());
    let update = LabelUpdateOptions {
        new_name: args.name_new,
        new_color: args.color,
        new_description: args.description,
    };
    let label = match service.edit(&session.repo, &args.name, &update).await {
        Ok(l) => l,
        Err(e) => return session.fail(&e),
    };
    let text = session
        .formatter
        .label_changed("updated", &session.repo.full_name(), &label);
    session.emit(
        &LabelResultJson {
            repository: session.repo.full_name(),
            label,
        },
        &text,
    )
}

async fn label_delete_cmd(args: LabelDeleteArgs) -> ExitCode {
    let session = ready!(open_session(&args.github, args.json).await, ());
    let service = LabelService::new(session.client.clone());
    if let Err(e) = service.delete(&session.repo, &args.name).await {
        return session.fail(&e);
    }
    let payload = DeletedJson {
        repository: session.repo.full_name(),
        deleted: format!("label:{}", args.name),
    };
    let text = session
        .formatter
        .label_deleted(&session.repo.full_name(), &args.name);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// `rtools git github check`
// ---------------------------------------------------------------------------

async fn check_cmd(mut args: GithubCheckArgs, global_repo: Option<String>) -> ExitCode {
    args.target.repo = effective_repo(args.target.repo.as_ref(), global_repo.as_deref());
    let sub = "git github check";
    let quiet = args.target.quiet;
    let want_json = match resolve_output(&args.format, args.pretty, args.json, sub) {
        Ok(j) => j,
        Err(e) => {
            if !quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let formatter = make_formatter(args.no_color);
    // The repository is optional here: `check` still reports API/token status
    // when no GitHub remote can be resolved. An *explicit* `--repo` that
    // cannot be parsed must fail instead of being silently reported as omitted.
    let explicit_repo = args.target.repo.as_deref();
    let ctx = ToolContext::new(&args.target.workspace);
    let config = GitHubConfig::load();
    let repo = match ctx {
        Ok(ctx) => {
            match RepositoryResolver::resolve(&ctx, explicit_repo, config.default_repository()) {
                Ok(repo) => Some(repo),
                Err(e) if explicit_repo.is_some() => {
                    if !quiet {
                        eprintln!("error: {e}");
                    }
                    return ExitCode::from(2);
                }
                Err(_) => None,
            }
        }
        Err(e) if explicit_repo.is_some() => {
            if !quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
        Err(_) => None,
    };
    let client = match build_client(&config, args.api_url.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            if !quiet {
                eprintln!("{}", formatter.error(&e));
            }
            return ExitCode::from(1);
        }
    };
    let service = GitHubService::new(client);
    let check = service.check(repo.as_ref()).await;
    let text = formatter.github_check(&check);
    let emit = |pretty: bool| -> Result<String, GitHubError> {
        crate::github::format::to_json(&check, pretty)
    };
    let code = if want_json {
        match emit(args.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !quiet {
                    eprintln!("{}", formatter.error(&e));
                }
                ExitCode::from(1)
            }
        }
    } else {
        print!("{text}");
        ExitCode::SUCCESS
    };
    // `ok` and `unauthenticated` (public read-only) exit 0; `error` exits 1.
    if check.passed() {
        code
    } else {
        ExitCode::from(1)
    }
}

// ---------------------------------------------------------------------------
// `rtools git repo info` / `repo url`
// ---------------------------------------------------------------------------

fn resolve_repo_target(target: &RepoTargetArgs) -> Result<GitHubRepository, String> {
    let ctx = ToolContext::new(&target.workspace).map_err(|e| e.to_string())?;
    let config = GitHubConfig::load();
    RepositoryResolver::resolve(&ctx, target.repo.as_deref(), config.default_repository())
        .map_err(|e| e.to_string())
}

async fn repo_info_cmd(mut args: RepoInfoArgs, global_repo: Option<String>) -> ExitCode {
    args.target.repo = effective_repo(args.target.repo.as_ref(), global_repo.as_deref());
    let sub = "git repo info";
    let quiet = args.target.quiet;
    let want_json = match resolve_output(&args.format, args.pretty, args.json, sub) {
        Ok(j) => j,
        Err(e) => {
            if !quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let formatter = make_formatter(args.no_color);
    let repo = match resolve_repo_target(&args.target) {
        Ok(r) => r,
        Err(msg) => {
            if !quiet {
                eprintln!("error: {msg}");
            }
            return ExitCode::from(1);
        }
    };
    let config = GitHubConfig::load();
    let client = match build_client(&config, args.api_url.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            if !quiet {
                eprintln!("{}", formatter.error(&e));
            }
            return ExitCode::from(1);
        }
    };
    let service = GitHubService::new(client);
    let info = match service.repo_info(&repo).await {
        Ok(i) => i,
        Err(e) => {
            if !quiet {
                eprintln!("{}", formatter.error(&e));
            }
            return match e {
                GitHubError::Validation { .. } | GitHubError::NotFound { .. } => ExitCode::from(2),
                _ => ExitCode::from(1),
            };
        }
    };
    if want_json {
        match crate::github::format::to_json(&info, args.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !quiet {
                    eprintln!("{}", formatter.error(&e));
                }
                ExitCode::from(1)
            }
        }
    } else {
        print!("{}", formatter.repo_info(&info));
        ExitCode::SUCCESS
    }
}

fn repo_url_cmd(mut args: RepoUrlArgs, global_repo: Option<String>) -> ExitCode {
    args.target.repo = effective_repo(args.target.repo.as_ref(), global_repo.as_deref());
    let sub = "git repo url";
    let quiet = args.target.quiet;
    let want_json = match resolve_output(&args.format, args.pretty, args.json, sub) {
        Ok(j) => j,
        Err(e) => {
            if !quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let repo = match resolve_repo_target(&args.target) {
        Ok(r) => r,
        Err(msg) => {
            if !quiet {
                eprintln!("error: {msg}");
            }
            return ExitCode::from(1);
        }
    };
    let payload = repo_url_json(&repo);
    if want_json {
        match crate::github::format::to_json(&payload, args.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        }
    } else {
        print!("{}", OutputFormatter::plain().repo_url(&payload));
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices_of(names: &[&str]) -> Vec<Choice> {
        names.iter().map(|n| Choice::plain(n)).collect()
    }

    fn label(name: &str, description: Option<&str>) -> LabelJson {
        LabelJson {
            name: name.to_string(),
            color: Some("ff0000".to_string()),
            description: description.map(str::to_string),
        }
    }

    fn wizard_choices() -> WizardChoices {
        WizardChoices {
            labels: vec![
                label("bug", Some("Something is broken")),
                label("documentation", None),
            ],
            assignees: vec!["alice".to_string(), "bob".to_string()],
            milestones: vec!["v1.0".to_string(), "v2.0".to_string()],
        }
    }

    #[test]
    fn parse_confirm_defaults_to_yes() {
        assert_eq!(parse_confirm(""), Some(true));
        assert_eq!(parse_confirm("y"), Some(true));
        assert_eq!(parse_confirm("Y"), Some(true));
        assert_eq!(parse_confirm("yes"), Some(true));
        assert_eq!(parse_confirm("n"), Some(false));
        assert_eq!(parse_confirm("NO"), Some(false));
        assert_eq!(parse_confirm("maybe"), None);
    }

    #[test]
    fn read_description_stops_at_dot_line() {
        let mut input = "line one\nline two\n.\nignored\n".as_bytes();
        let body = read_description(&mut input).unwrap();
        assert_eq!(body.as_deref(), Some("line one\nline two"));
    }

    #[test]
    fn read_description_empty_line_skips() {
        let mut input = "\nrest".as_bytes();
        assert_eq!(read_description(&mut input).unwrap(), None);
    }

    #[test]
    fn matches_filter_is_case_insensitive_substring() {
        assert!(matches_filter("Bug Report", "bug"));
        assert!(matches_filter("bug", "  BUG  "));
        assert!(matches_filter("anything", ""));
        assert!(!matches_filter("bug", "docs"));
    }

    #[test]
    fn format_choice_label_shows_description_when_present() {
        assert_eq!(
            format_choice_label(&label("bug", Some("Something is broken")), true),
            "[x] bug  (Something is broken)"
        );
        assert_eq!(
            format_choice_label(&label("docs", Some("   ")), false),
            "[ ] docs"
        );
        assert_eq!(format_choice_label(&label("docs", None), true), "[x] docs");
    }

    #[test]
    fn choice_matches_name_and_detail() {
        let c = Choice::label(&label("bug", Some("Something is broken")));
        assert!(c.matches("BUG"));
        assert!(c.matches("broken"));
        assert!(!c.matches("feature"));
        let plain = Choice::plain("alice");
        assert!(plain.matches("ali"));
        assert!(!plain.matches("bob"));
    }

    #[test]
    fn selection_help_mentions_actions_and_skip() {
        let help = selection_help("Labels", 3, true);
        assert!(help.contains("3 available"), "{help}");
        assert!(help.contains("`all`"), "{help}");
        assert!(help.contains("`none`"), "{help}");
        assert!(help.contains("empty = none/skip"), "{help}");
        let help = selection_help("Labels", 3, false);
        assert!(help.contains("empty = keep current"), "{help}");
    }

    #[test]
    fn parse_select_toggles_adds_removes_and_clears() {
        let candidates = choices_of(&["bug", "docs", "question"]);
        let apply = |input: &str, current: &[&str]| {
            let cur: Vec<String> = current.iter().map(|s| s.to_string()).collect();
            match parse_select_action(input, &candidates, &cur) {
                SelectAction::Update(v) => Ok(v),
                SelectAction::Filter(q) => Err(format!("filter:{q}")),
                SelectAction::Error(e) => Err(e),
            }
        };
        // Toggle on / off.
        assert_eq!(apply("1", &[]), Ok(vec!["bug".to_string()]));
        assert_eq!(apply("1", &["bug"]), Ok(Vec::new()));
        // Comma-separated list toggles each item.
        assert_eq!(
            apply("1, 3", &[]),
            Ok(vec!["bug".to_string(), "question".to_string()])
        );
        // `-N` removes, `!N` / `+N` add (idempotent).
        assert_eq!(apply("-1", &["bug", "docs"]), Ok(vec!["docs".to_string()]));
        assert_eq!(apply("-2", &["bug"]), Ok(vec!["bug".to_string()]));
        assert_eq!(
            apply("!2", &["bug"]),
            Ok(vec!["bug".to_string(), "docs".to_string()])
        );
        assert_eq!(
            apply("+2", &["bug", "docs"]),
            Ok(vec!["bug".to_string(), "docs".to_string()])
        );
        // `all` and `none`.
        assert_eq!(
            apply("all", &[]),
            Ok(vec![
                "bug".to_string(),
                "docs".to_string(),
                "question".to_string()
            ])
        );
        assert_eq!(apply("none", &["bug"]), Ok(Vec::new()));
        assert_eq!(apply("NONE", &["bug"]), Ok(Vec::new()));
        // Text matching exactly one candidate toggles it on or off.
        assert_eq!(apply("doc", &[]), Ok(vec!["docs".to_string()]));
        assert_eq!(apply("DOC", &["docs"]), Ok(Vec::new()));
    }

    #[test]
    fn parse_select_errors_on_out_of_range_and_filters_on_text() {
        let candidates = choices_of(&["bug", "docs", "question"]);
        let cur: Vec<String> = Vec::new();
        assert!(matches!(
            parse_select_action("9", &candidates, &cur),
            SelectAction::Error(e) if e.contains("out of range")
        ));
        assert!(matches!(
            parse_select_action("0", &candidates, &cur),
            SelectAction::Error(e) if e.contains("out of range")
        ));
        // Unknown text filters the list.
        assert!(matches!(
            parse_select_action("zzz", &candidates, &cur),
            SelectAction::Filter(q) if q == "zzz"
        ));
        // Text matching exactly one candidate toggles it.
        assert!(matches!(
            parse_select_action("doc", &candidates, &cur),
            SelectAction::Update(v) if v == vec!["docs".to_string()]
        ));
        // `?query` always filters, even when it matches one item.
        assert!(matches!(
            parse_select_action("?doc", &candidates, &cur),
            SelectAction::Filter(q) if q == "doc"
        ));
        // A single-item filter toggles the item off if it is already selected.
        assert!(matches!(
            parse_select_action("doc", &candidates, &["docs".to_string()]),
            SelectAction::Update(v) if v.is_empty()
        ));
    }

    #[test]
    fn render_choices_marks_selected_items() {
        let candidates = vec![
            Choice::label(&label("bug", Some("Something is broken"))),
            Choice::plain("docs"),
        ];
        let mut out = Vec::new();
        render_choices(&mut out, &candidates, &["docs".to_string()]);
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains(" 1) [ ] bug  (Something is broken)"),
            "{text}"
        );
        assert!(text.contains(" 2) [x] docs"), "{text}");
    }

    #[test]
    fn prompt_multi_select_empty_candidates_returns_initial() {
        let mut reader = "".as_bytes();
        let mut out = Vec::new();
        let initial = vec!["bug".to_string()];
        let result = prompt_multi_select(&mut reader, &mut out, "Labels:", &[], &initial, true)
            .unwrap()
            .unwrap();
        assert_eq!(result, initial);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("no options available"), "{text}");
    }

    #[test]
    fn prompt_multi_select_toggles_filters_and_removes_existing_label() {
        let candidates = vec![
            Choice::label(&label("bug", Some("Something is broken"))),
            Choice::label(&label("docs", None)),
            Choice::label(&label("question", None)),
        ];
        // Initial has `bug` selected. Filter to "doc" (matches `docs` only),
        // select `1` (docs, filtered index 1), then clear filter with `?`
        // (empty query), remove `bug` with `-1`, add `3`, finish with blank.
        let script = "?doc\n1\n?\n-1\n3\n\n";
        let mut reader = script.as_bytes();
        let mut out = Vec::new();
        let result = prompt_multi_select(
            &mut reader,
            &mut out,
            "Labels:",
            &candidates,
            &["bug".to_string()],
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(result, vec!["docs", "question"]);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Filter: \"doc\""), "{text}");
        assert!(text.contains("[x] bug"), "{text}");
        assert!(text.contains("(Something is broken)"), "{text}");
    }

    #[test]
    fn prompt_multi_select_eof_aborts() {
        let candidates = choices_of(&["bug", "docs"]);
        let mut reader = "1\n".as_bytes();
        let mut out = Vec::new();
        let result =
            prompt_multi_select(&mut reader, &mut out, "Labels:", &candidates, &[], true).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn prompt_multi_select_blank_keeps_current_selection() {
        let candidates = choices_of(&["bug", "docs"]);
        let mut reader = "\n".as_bytes();
        let mut out = Vec::new();
        let result = prompt_multi_select(
            &mut reader,
            &mut out,
            "Labels:",
            &candidates,
            &["bug".to_string()],
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(result, vec!["bug"]);
    }

    #[test]
    fn prompt_multi_select_reasks_after_invalid_selection() {
        let candidates = choices_of(&["bug", "docs"]);
        let script = "9\n1\n\n";
        let mut reader = script.as_bytes();
        let mut out = Vec::new();
        let result = prompt_multi_select(&mut reader, &mut out, "Labels:", &candidates, &[], true)
            .unwrap()
            .unwrap();
        assert_eq!(result, vec!["bug"]);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("out of range"), "{text}");
    }

    #[test]
    fn prompt_single_select_number_title_none_and_blank() {
        let candidates = vec!["v1.0".to_string(), "v2.0".to_string()];
        let run = |script: &str, current: &str| {
            let mut reader = script.as_bytes();
            let mut out = Vec::new();
            let res =
                prompt_single_select(&mut reader, &mut out, "Milestone:", &candidates, current)
                    .unwrap()
                    .unwrap();
            (res, String::from_utf8(out).unwrap())
        };
        assert_eq!(run("2\n", "").0, "v2.0");
        assert_eq!(run("V1.0\n", "").0, "v1.0");
        assert_eq!(run("none\n", "v1.0").0, "none");
        assert_eq!(run("\n", "v1.0").0, "v1.0");
        // A unique substring match selects the title.
        assert_eq!(run("2.0\n", "").0, "v2.0");
        // Invalid then valid re-asks.
        let (res, out) = run("9\nnope\n1\n", "");
        assert_eq!(res, "v1.0");
        assert!(out.contains("out of range"), "{out}");
        assert!(out.contains("unknown milestone"), "{out}");
    }

    #[test]
    fn prompt_single_select_no_candidates_keeps_current() {
        let mut reader = "".as_bytes();
        let mut out = Vec::new();
        let res = prompt_single_select(&mut reader, &mut out, "Milestone:", &[], "v1.0")
            .unwrap()
            .unwrap();
        assert_eq!(res, "v1.0");
        assert!(String::from_utf8(out)
            .unwrap()
            .contains("no milestones available"));
    }

    #[test]
    fn prompt_create_full_wizard_with_menus() {
        // Title, description terminated by `.`; labels: toggle 1 (bug); empty
        // finishes the menu; assignees: toggle 1 (alice); empty finishes;
        // milestone: 2 (v2.0); confirm default Yes.
        let script =
            "Fix network discovery\nNetwork discovery fails when ...\n.\n1\n\nalice\n\n2\n\n";
        let mut reader = script.as_bytes();
        let prefill = CreateInput::default();
        let choices = wizard_choices();
        let mut out = Vec::new();
        let result =
            prompt_create_input(&mut reader, &mut out, &prefill, &choices, true, true, true)
                .unwrap()
                .unwrap();
        assert_eq!(result.title, "Fix network discovery");
        assert_eq!(
            result.body.as_deref(),
            Some("Network discovery fails when ...")
        );
        assert_eq!(result.labels, vec!["bug"]);
        assert_eq!(result.assignees, vec!["alice"]);
        assert_eq!(result.milestone, "v2.0");
        let prompt = String::from_utf8(out).unwrap();
        for expected in [
            "Create GitHub Issue",
            "Title:",
            "Description",
            "Labels:",
            "[x] bug  (Something is broken)",
            "Assignees (logins):",
            "Milestone:",
            "v2.0",
            "Confirm creation? [Y/n]",
        ] {
            assert!(
                prompt.contains(expected),
                "missing {expected:?} in {prompt}"
            );
        }
    }

    #[test]
    fn prompt_create_supports_multiline_description_and_skips() {
        // Labels/assignees/milestone menus are finished with blank (empty).
        let script = "T\nline one\nline two\n.\n\n\n\ny\n";
        let mut reader = script.as_bytes();
        let mut out = Vec::new();
        let result = prompt_create_input(
            &mut reader,
            &mut out,
            &CreateInput::default(),
            &wizard_choices(),
            true,
            true,
            true,
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.title, "T");
        assert_eq!(result.body.as_deref(), Some("line one\nline two"));
        assert!(result.labels.is_empty());
        assert!(result.assignees.is_empty());
        assert!(result.milestone.is_empty());
    }

    #[test]
    fn prompt_create_declined_returns_none() {
        let script = "T\n\n\n\n\nn\n";
        let mut reader = script.as_bytes();
        let mut out = Vec::new();
        let result = prompt_create_input(
            &mut reader,
            &mut out,
            &CreateInput::default(),
            &wizard_choices(),
            true,
            true,
            true,
        )
        .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn prompt_create_eof_in_menu_aborts() {
        // Title + empty description then EOF at the label menu: the wizard
        // aborts (None) instead of selecting anything.
        let mut reader = "T\n\n".as_bytes();
        let mut out = Vec::new();
        let result = prompt_create_input(
            &mut reader,
            &mut out,
            &CreateInput::default(),
            &wizard_choices(),
            true,
            true,
            true,
        )
        .unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn prompt_create_reasks_on_invalid_confirmation_and_skips_prefilled_fields() {
        // Title prefilled, body prefilled, lists prefilled: only the
        // confirmation prompt is shown; `x` re-asks, then `n` aborts.
        let script = "x\nn\n";
        let mut reader = script.as_bytes();
        let prefill = CreateInput {
            title: "Prefilled".into(),
            body: Some("body".into()),
            labels: vec!["bug".into()],
            assignees: vec!["alice".into()],
            milestone: "v1.0".into(),
        };
        let mut out = Vec::new();
        let result = prompt_create_input(
            &mut reader,
            &mut out,
            &prefill,
            &wizard_choices(),
            true,
            true,
            true,
        )
        .unwrap();
        assert!(result.is_none());
        let prompt = String::from_utf8(out).unwrap();
        assert!(!prompt.contains("Labels"), "{prompt}");
        assert!(!prompt.contains("Assignees"), "{prompt}");
        assert!(!prompt.contains("Milestone"), "{prompt}");
        assert!(prompt.contains("Please answer y or n."), "{prompt}");
    }

    #[test]
    fn prompt_create_empty_title_reprompts() {
        let script = "\nReal title\n\n\n\n\n\ny\n";
        let mut reader = script.as_bytes();
        let mut out = Vec::new();
        let result = prompt_create_input(
            &mut reader,
            &mut out,
            &CreateInput::default(),
            &wizard_choices(),
            false,
            false,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.title, "Real title");
        assert_eq!(result.body, None);
    }

    #[test]
    fn prompt_create_eof_on_title_is_error() {
        let mut reader = "\n".as_bytes();
        let mut out = Vec::new();
        let err = prompt_create_input(
            &mut reader,
            &mut out,
            &CreateInput::default(),
            &wizard_choices(),
            true,
            true,
            true,
        )
        .unwrap_err();
        assert!(err.contains("title is required"), "{err}");
    }

    #[test]
    fn prompt_edit_preselects_current_and_allows_removal() {
        let choices = wizard_choices();
        let prefill = EditInput {
            title: "Fix network discovery".into(),
            labels: Some(vec!["bug".to_string()]),
            assignees: Some(vec!["alice".to_string()]),
            milestone: Some("v1.0".to_string()),
        };
        // Labels: toggle 1 (removes pre-selected `bug`), toggle 2 (adds docs),
        // blank. Assignees: blank (keep). Milestone: `none` (clear).
        let script = "1\n2\n\n\nnone\n";
        let mut reader = script.as_bytes();
        let mut out = Vec::new();
        let result = prompt_edit_input(&mut reader, &mut out, &choices, &prefill, true, true, true)
            .unwrap()
            .unwrap();
        assert_eq!(result.labels, Some(vec!["documentation".to_string()]));
        assert_eq!(result.assignees, Some(vec!["alice".to_string()]));
        assert_eq!(result.milestone.as_deref(), Some("none"));
        let prompt = String::from_utf8(out).unwrap();
        assert!(
            prompt.contains("Edit GitHub Issue: Fix network discovery"),
            "{prompt}"
        );
        assert!(prompt.contains("[x] bug"), "{prompt}");
        assert!(prompt.contains("[x] alice"), "{prompt}");
        assert!(prompt.contains("[x] v1.0"), "{prompt}");
    }

    #[test]
    fn prompt_edit_skips_unasked_fields_and_aborts_on_eof() {
        let choices = wizard_choices();
        let prefill = EditInput {
            title: "T".into(),
            labels: Some(vec!["bug".to_string()]),
            assignees: None,
            milestone: None,
        };
        // Only labels asked; EOF aborts.
        let mut reader = "".as_bytes();
        let mut out = Vec::new();
        let result = prompt_edit_input(
            &mut reader,
            &mut out,
            &choices,
            &prefill,
            true,
            false,
            false,
        )
        .unwrap();
        assert!(result.is_none());
        let prompt = String::from_utf8(out).unwrap();
        assert!(!prompt.contains("Assignees"), "{prompt}");
        assert!(!prompt.contains("Milestone"), "{prompt}");
    }
}
