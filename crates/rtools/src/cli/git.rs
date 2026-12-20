//! `rtools git` subcommands — read-only inspection (P5).

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::{validate_format, CommonArgs};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;
use crate::git::blame::{
    format_json as blame_json, format_text as blame_text, git_blame, GitBlameOptions,
};
use crate::git::branch::{
    format_json as branch_json, format_text as branch_text, git_branch, GitBranchOptions,
};
use crate::git::changes::{
    format_json as changes_json, format_text as changes_text, git_changes, GitChangesOptions,
};
use crate::git::commit::{
    format_json as commit_json, format_text as commit_text, git_commit, GitCommitOptions,
};
use crate::git::diff::{
    format_json as diff_json, format_text as diff_text, git_diff, GitDiffOptions,
};
use crate::git::error::GitError;
use crate::git::log::{format_json as log_json, format_text as log_text, git_log, GitLogOptions};
use crate::git::status::{
    format_json as status_json, format_text as status_text, git_status, GitStatusOptions,
};

#[derive(Debug, Args)]
#[command(
    after_help = "GITHUB: --repo <OWNER/REPO> may be given before or after the subcommand name\n  (e.g. `rtools git --repo o/r issue list` or `rtools git issue list --repo o/r`);\n  the subcommand-level --repo wins when both are set. It is ignored by the\n  local git commands (status/diff/log/blame/branch/changes/commit/merge).\n  GitHub families: issue (issues, comments, assignees), milestone (milestone CRUD),
  label (repository label CRUD), repo (info/url), github (check),
  pr (pull requests: list/view/diff/commits/files/create/edit/close/reopen/ready/draft/reviews/review/checks/status/merge),
  actions (GitHub Actions: workflows/workflow, runs/run, jobs/job, secrets, variables, diagnose),
  tag (tags: list/view/create/delete),
  release (GitHub Releases: list/latest/view/create/edit/delete/assets/upload/download/asset/notes/validate)."
)]
pub struct GitArgs {
    /// Target GitHub repository as `owner/repo` for GitHub subcommands
    /// (`issue`, `pr`, `milestone`, `label`, `github`, `repo`, `actions`). May be given before or after the
    /// subcommand; the subcommand-level `--repo` takes precedence.
    #[arg(long, value_name = "OWNER/REPO", global = true)]
    pub repo: Option<String>,
    #[command(subcommand)]
    pub command: GitCmd,
}

#[derive(Debug, Subcommand)]
pub enum GitCmd {
    /// Working-tree status.
    Status(GitStatusArgs),
    /// Unified diff.
    Diff(GitDiffArgs),
    /// Commit history.
    Log(GitLogArgs),
    /// Per-line authorship.
    Blame(GitBlameArgs),
    /// List branches.
    Branch(GitBranchArgs),
    /// Aggregated change report for commit-message generation.
    Changes(GitChangesArgs),
    /// Create a commit (requires GitWrite).
    Commit(GitCommitArgs),
    /// Local merge of `<source>` into the checked-out `<target>` branch with
    /// target-policy validation and reconciliation.
    Merge(GitMergeArgs),
    /// Local CI engine: stages, plan, run, history, reports.
    Ci(GitCiArgs),
    /// GitHub API diagnostics (`check`).
    #[command(subcommand)]
    Github(crate::cli::github::GithubCmd),
    /// GitHub repository information (`info`, `url`).
    #[command(subcommand)]
    Repo(crate::cli::github::RepoCmd),
    /// GitHub Issues management (list/view/create/edit/close/reopen/search/comment/label/assign).
    #[command(subcommand)]
    Issue(crate::cli::github::IssueCmd),
    /// GitHub milestone CRUD (list/view/create/edit/delete).
    #[command(subcommand)]
    Milestone(crate::cli::github::MilestoneCmd),
    /// GitHub repository label CRUD (list/view/create/edit/delete).
    #[command(subcommand)]
    Label(crate::cli::github::LabelCmd),
    /// GitHub Pull Request management (list/view/diff/commits/files/create/edit/close/reopen/ready/draft/reviews/review/checks/status/merge).
    #[command(subcommand)]
    Pr(crate::cli::pr::PrCmd),
    /// GitHub Actions management (workflows/runs/jobs/logs/secrets/variables/diagnose).
    #[command(subcommand)]
    Actions(crate::cli::actions::ActionsCmd),
    /// GitHub tag management (list/view/create/delete).
    #[command(subcommand)]
    Tag(crate::cli::tag::TagCmd),
    /// GitHub Releases management (list/latest/view/create/edit/delete/assets/upload/download/asset/notes/validate).
    #[command(subcommand)]
    Release(crate::cli::release::ReleaseCmd),
}

pub fn run(args: GitArgs) -> ExitCode {
    let global_repo = args.repo;
    match args.command {
        GitCmd::Status(a) => status_cmd(a),
        GitCmd::Diff(a) => diff_cmd(a),
        GitCmd::Log(a) => log_cmd(a),
        GitCmd::Blame(a) => blame_cmd(a),
        GitCmd::Branch(a) => branch_cmd(a),
        GitCmd::Changes(a) => changes_cmd(a),
        GitCmd::Commit(a) => commit_cmd(a),
        GitCmd::Merge(a) => merge_cmd(a),
        GitCmd::Ci(a) => ci_cmd(a),
        GitCmd::Github(c) => crate::cli::github::run_github(c, global_repo),
        GitCmd::Repo(c) => crate::cli::github::run_repo(c, global_repo),
        GitCmd::Issue(c) => crate::cli::github::run(c, global_repo),
        GitCmd::Milestone(c) => crate::cli::github::run_milestone(c, global_repo),
        GitCmd::Label(c) => crate::cli::github::run_label(c, global_repo),
        GitCmd::Pr(c) => crate::cli::pr::run(c, global_repo),
        GitCmd::Actions(c) => crate::cli::actions::run(c, global_repo),
        GitCmd::Tag(c) => crate::cli::tag::run(c, global_repo),
        GitCmd::Release(c) => crate::cli::release::run(c, global_repo),
    }
}

#[derive(Debug, Args)]
pub struct GitStatusArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn status_cmd(args: GitStatusArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = GitStatusOptions { path: args.path };
    let report = match git_status(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", status_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match status_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `git status`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct GitDiffArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub staged: bool,
    #[arg(long)]
    pub base: Option<String>,
    #[arg(long)]
    pub head: Option<String>,
    #[arg(long)]
    pub file: Option<String>,
    #[arg(long, default_value_t = 2 * 1024 * 1024)]
    pub max_bytes: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn diff_cmd(args: GitDiffArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = GitDiffOptions {
        path: args.path,
        staged: args.staged,
        base: args.base,
        head: args.head,
        file: args.file,
        max_bytes: args.max_bytes,
    };
    let report = match git_diff(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", diff_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match diff_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `git diff`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct GitLogArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, default_value_t = 50)]
    pub limit: u64,
    #[arg(long)]
    pub since: Option<i64>,
    #[arg(long)]
    pub until: Option<i64>,
    #[arg(long)]
    pub author: Option<String>,
    #[arg(long)]
    pub message_pattern: Option<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn log_cmd(args: GitLogArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = GitLogOptions {
        path: args.path,
        limit: args.limit,
        since: args.since,
        until: args.until,
        author: args.author,
        message_pattern: args.message_pattern,
    };
    let report = match git_log(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", log_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match log_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `git log`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct GitBlameArgs {
    pub path: String,
    #[arg(long)]
    pub start_line: Option<u64>,
    #[arg(long)]
    pub end_line: Option<u64>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn blame_cmd(args: GitBlameArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = GitBlameOptions {
        path: args.path,
        start_line: args.start_line,
        end_line: args.end_line,
    };
    let report = match git_blame(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", blame_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match blame_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `git blame`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "EXAMPLES:\n  rtools git branch list\n  rtools git branch view dev\n  rtools git branch config --init\n  rtools git branch config discover [--branches dev,main] [--json]\n  rtools git branch config generate [--branches dev,main] [--output .github/branch.toml] [--apply] [--dry-run] [--yes]\n  rtools git branch config import-legacy [--output .github/branch.toml] [--apply] [--yes]\n  rtools git branch config check\n  rtools git branch config show\n  rtools git branch validate\n  rtools git branch diff dev main\n  rtools git branch sync dev main --dry-run\n  rtools git branch sync dev main --apply\n  rtools git branch sync dev main --apply --yes\n  rtools git branch sync dev main --apply --force --yes\n  rtools git branch restore <backup-id>\n  rtools git branch backups\n\nBRANCH MANAGEMENT (real Git operations, policy config untouched):\n  rtools git branch create <name> [--base <branch>] [--checkout]\n  rtools git branch checkout <name | remote/branch>\n  rtools git branch rename <old> <new>\n  rtools git branch delete <name> [--remote <remote>] [--force] [--yes]\n  rtools git branch track <remote>/<branch> [--local <branch>] [--force]\n  rtools git branch track <remote>/<branch> [--local <branch>] [--force]\n  rtools git branch publish <name> [--remote <remote>] [--no-set-upstream]\n\nPOLICY CONFIG: `.github/branch.toml` (multi-branch, version 1) takes precedence\nper branch over the legacy `.rtools/branch.toml` stored in the branch tree.\n`config discover|generate|import-legacy` are dry-run by default; writing\nrequires --apply and explicit confirmation (`--yes` in scripts).\n\nSAFETY: sync always computes a plan first; files are removed only after explicit\nconfirmation (type 'yes' in a TTY, or pass --yes). --force applies despite a dirty\nworking tree and requires a second confirmation. Branch management never\nstashes or discards uncommitted changes, delete refuses the current branch and\nunmerged branches without --force, publish never force-pushes, and no branch\nmanagement command reads or modifies branch policy files.\n\nExit codes:\n  0  success\n  1  runtime error (io, git, network/remote failure)\n  2  invalid arguments / unsupported format / refused operation / validation or policy conflict"
)]
pub struct GitBranchArgs {
    /// Repository path (defaults to the workspace root).
    #[arg(default_value = ".")]
    pub path: String,
    /// Filter by branch name (shortcut for `rtools git branch list --name`).
    #[arg(long, global = true)]
    pub name: Option<String>,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(subcommand)]
    pub command: Option<BranchCmd>,
}

#[derive(Debug, Subcommand)]
pub enum BranchCmd {
    /// List local branches (and their policies).
    List(BranchListArgs),
    /// Show the policy and composition of a branch.
    View(BranchViewArgs),
    /// Show, initialize, or edit `.rtools/branch.toml` for a branch.
    Config(BranchConfigArgs),
    /// Validate policies and branch files.
    Validate(BranchValidateArgs),
    /// Compare two branches' policies and file compositions.
    Diff(BranchDiffArgs),
    /// Synchronize the file composition of `target` from `source`.
    Sync(BranchSyncArgs),
    /// Restore files removed by a previous sync from a backup.
    Restore(BranchRestoreArgs),
    /// List sync backups.
    Backups(BranchBackupsArgs),
    /// Create a local branch from HEAD or --base (no checkout unless --checkout).
    Create(BranchCreateArgs),
    /// Switch the working tree to a local branch or an explicit remote/branch.
    Checkout(BranchCheckoutArgs),
    /// Rename a local branch (keeps upstream tracking; remotes unchanged).
    Rename(BranchRenameArgs),
    /// Delete a local or (with --remote) remote branch.
    Delete(BranchDeleteArgs),
    /// Configure the upstream (`<remote>/<branch>`) of a local branch.
    Track(BranchTrackArgs),
    /// Push a local branch to a remote (never forces or overwrites divergence).
    Publish(BranchPublishArgs),
}

#[derive(Debug, Args)]
#[command(
    after_help = "Creates a local branch pointing at HEAD (or --base <BRANCH>). Nothing is\nchecked out unless --checkout is given. An existing branch is never overwritten.\n\nEXAMPLES:\n  rtools git branch create feature/x\n  rtools git branch create feature/x --base develop\n  rtools git branch create feature/x --checkout\n\nExit codes: 0 success, 1 runtime error, 2 invalid arguments / refused operation"
)]
pub struct BranchCreateArgs {
    /// Name of the new branch.
    #[arg(allow_hyphen_values = true)]
    pub name: String,
    /// Base branch (local branch or remote-tracking ref like origin/dev); defaults to HEAD.
    #[arg(long)]
    pub base: Option<String>,
    /// Check out the new branch after creating it.
    #[arg(long)]
    pub checkout: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Switches the working tree to a local branch, or to an explicit\n<remote>/<branch> spec (creates a local tracking branch if it does not exist).\nThe working tree must be clean; uncommitted changes are never stashed or\ndiscarded and no forced checkout is performed.\n\nEXAMPLES:\n  rtools git branch checkout dev\n  rtools git branch checkout origin/dev\n\nExit codes: 0 success, 1 runtime error, 2 invalid arguments / refused operation"
)]
pub struct BranchCheckoutArgs {
    /// Local branch name or `<remote>/<branch>` (e.g. origin/dev).
    #[arg(allow_hyphen_values = true)]
    pub name: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Renames a local branch and moves its branch.<name>.* configuration\n(upstream tracking is preserved). Remote branches are never renamed.\n\nEXAMPLES:\n  rtools git branch rename old-name new-name\n\nExit codes: 0 success, 1 runtime error, 2 invalid arguments / refused operation"
)]
pub struct BranchRenameArgs {
    /// Existing local branch.
    #[arg(allow_hyphen_values = true)]
    pub old_name: String,
    /// New branch name (must not exist).
    #[arg(allow_hyphen_values = true)]
    pub new_name: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Deletes a branch. The current branch is never deleted. By default only a\nbranch fully merged into HEAD is deleted; --force is required for an unmerged\nbranch and asks for a separate confirmation. --remote <REMOTE> deletes the\nbranch on the remote instead of locally. Non-interactive runs require --yes\n(the deletion summary is printed first).\n\nEXAMPLES:\n  rtools git branch delete feature/old\n  rtools git branch delete feature/old --force --yes\n  rtools git branch delete feature/old --remote origin --yes\n\nExit codes: 0 success, 1 runtime error, 2 invalid arguments / refused operation / confirmation required"
)]
pub struct BranchDeleteArgs {
    /// Branch to delete.
    #[arg(allow_hyphen_values = true)]
    pub name: String,
    /// Delete the branch on this remote instead of locally.
    #[arg(long)]
    pub remote: Option<String>,
    /// Delete even when the branch is not fully merged into HEAD.
    #[arg(long)]
    pub force: bool,
    /// Confirm non-interactively (required without a TTY).
    #[arg(long)]
    pub yes: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Configures the upstream of a local branch to <remote>/<branch>. The local\nremote-tracking ref must exist (run `git fetch <remote>` first); nothing is\nmerged, rebased or fetched. Without --local the current branch is used.\n--force replaces an existing, different upstream.\n\nEXAMPLES:\n  rtools git branch track origin/dev\n  rtools git branch track origin/main --local dev\n  rtools git branch track upstream/main --local main --force\n\nExit codes: 0 success, 1 runtime error, 2 invalid arguments / refused operation"
)]
pub struct BranchTrackArgs {
    /// Upstream to track: `<remote>/<branch>`.
    #[arg(allow_hyphen_values = true)]
    pub upstream: String,
    /// Local branch to configure (defaults to the current branch).
    #[arg(long)]
    pub local: Option<String>,
    /// Replace an existing, different upstream.
    #[arg(long)]
    pub force: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Pushes a local branch to a remote (default: origin) with `git push -u\norigin <branch>`. Never force-pushes. An existing remote branch is only\nfast-forwarded: if the local branch is behind or diverged from the remote\nbranch, nothing is pushed. --no-set-upstream omits -u (the upstream is then\nleft as configured).\n\nEXAMPLES:\n  rtools git branch publish feature/x\n  rtools git branch publish feature/x --remote upstream\n  rtools git branch publish feature/x --no-set-upstream\n\nExit codes: 0 success, 1 runtime/remote error, 2 invalid arguments / refused operation"
)]
pub struct BranchPublishArgs {
    /// Local branch to publish.
    #[arg(allow_hyphen_values = true)]
    pub name: String,
    /// Remote to push to (default: origin).
    #[arg(long, default_value = "origin")]
    pub remote: String,
    /// Do not pass -u (do not configure the upstream).
    #[arg(long)]
    pub no_set_upstream: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchListArgs {
    /// Include remote-tracking branches.
    #[arg(long)]
    pub remote: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchViewArgs {
    /// Branch to inspect.
    pub branch: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchConfigArgs {
    /// Branch whose policy to edit (defaults to the checked-out branch).
    #[arg(long)]
    pub branch: Option<String>,
    /// Create a default `.rtools/branch.toml` for the branch.
    #[arg(long)]
    pub init: bool,
    /// Replace the include patterns (comma-separated or repeated).
    #[arg(long, value_delimiter = ',')]
    pub include: Option<Vec<String>>,
    /// Replace the exclude patterns (comma-separated or repeated).
    #[arg(long, value_delimiter = ',')]
    pub exclude: Option<Vec<String>>,
    /// Add one or more include patterns.
    #[arg(long)]
    pub add_include: Vec<String>,
    /// Add one or more exclude patterns.
    #[arg(long)]
    pub add_exclude: Vec<String>,
    /// Show the resulting config without writing it.
    #[arg(long)]
    pub dry_run: bool,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(subcommand)]
    pub command: Option<BranchConfigCmd>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum BranchConfigCmd {
    /// Analyse local branches and print the suggested `.github/branch.toml`
    /// policies without writing anything.
    Discover(BranchConfigDiscoverArgs),
    /// Analyse branches, render the suggested `.github/branch.toml` and
    /// (optionally, with --apply) write it after confirmation.
    Generate(BranchConfigGenerateArgs),
    /// Compose `.github/branch.toml` from legacy `.rtools/branch.toml` files
    /// found in branch trees (legacy files are never removed).
    ImportLegacy(BranchConfigImportLegacyArgs),
    /// Validate `.github/branch.toml` and legacy `.rtools/branch.toml` and
    /// their precedence per branch.
    Check(BranchConfigCheckArgs),
    /// Show the effective policies per branch (source, policy, patterns).
    Show(BranchConfigShowArgs),
}

#[derive(Debug, Clone, Args)]
#[command(
    after_help = "Read-only: analyses the Git trees and history of local branches\nwithout checkout, index or working-tree access. Never writes files.\n\nEXAMPLES:\n  rtools git branch config discover\n  rtools git branch config discover --branches dev,main\n  rtools git branch config discover --json --pretty"
)]
pub struct BranchConfigDiscoverArgs {
    /// Analyse only these branches (comma-separated or repeated).
    #[arg(long, value_delimiter = ',')]
    pub branches: Vec<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Clone, Args)]
#[command(
    after_help = "Dry-run by default: prints the report and the suggested TOML.\nWriting requires --apply; the existing file (if any) is backed up under\n<git-common-dir>/rtools-branch-backups/ and replaced atomically.\nIn a TTY without --branches an interactive wizard lets you pick branches,\nconfirm includes, exclude directories, add patterns and set policies.\n\nEXAMPLES:\n  rtools git branch config generate --dry-run\n  rtools git branch config generate --output .github/branch.toml --apply --yes\n  rtools git branch config generate --branches dev,main --apply"
)]
pub struct BranchConfigGenerateArgs {
    /// Analyse only these branches (comma-separated or repeated).
    #[arg(long, value_delimiter = ',')]
    pub branches: Vec<String>,
    /// Output path relative to the repository root.
    #[arg(long, default_value = ".github/branch.toml", value_name = "PATH")]
    pub output: String,
    /// Write the configuration (requires confirmation: type 'yes' in a TTY or pass --yes).
    #[arg(long)]
    pub apply: bool,
    /// Show what would be written without writing (default).
    #[arg(long)]
    pub dry_run: bool,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Clone, Args)]
#[command(
    after_help = "Reads `.rtools/branch.toml` from every local branch tree, composes\n`.github/branch.toml` and merges with the existing file. Conflicts (the\nsame branch already has a different `.github/branch.toml` entry) stop the\nimport before anything is written. Legacy files are never removed.\n\nEXAMPLES:\n  rtools git branch config import-legacy\n  rtools git branch config import-legacy --apply --yes"
)]
pub struct BranchConfigImportLegacyArgs {
    /// Output path relative to the repository root.
    #[arg(long, default_value = ".github/branch.toml", value_name = "PATH")]
    pub output: String,
    /// Write the configuration (requires confirmation: type 'yes' in a TTY or pass --yes).
    #[arg(long)]
    pub apply: bool,
    /// Show what would be written without writing (default).
    #[arg(long)]
    pub dry_run: bool,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Clone, Args)]
#[command(
    after_help = "EXAMPLES:\n  rtools git branch config check\n  rtools git branch config check --json"
)]
pub struct BranchConfigCheckArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Clone, Args)]
#[command(
    after_help = "EXAMPLES:\n  rtools git branch config show\n  rtools git branch config show --json --pretty"
)]
pub struct BranchConfigShowArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "EXAMPLES:\n  rtools git merge dev main\n  rtools git merge dev main --apply\n  rtools git merge dev main --apply --commit --yes\n\nSAFETY: the target policy is read from the target's Git tree (never from the\nworking tree) and validated before anything is touched. The plan is always\ncomputed first and printed; the merge is performed only after explicit\nconfirmation (type 'yes' in a TTY, or pass --yes). Conflicts are never\nresolved automatically: the merge is aborted and the branch is left unchanged.\nAfter a clean merge the actual result is checked against the target policy and\nforbidden tracked files are removed from the index and working tree (backed up\nunder <git-common-dir>/rtools-branch-backups/); untracked files and local\nmodifications are never touched. The merge is never committed or pushed\nwithout `--commit` and a second confirmation (or `--yes`).\n\nLOCAL CI (--ci): after reconciliation and before any merge commit the local CI\nengine (`rtools git ci`) runs on the uncommitted merge result. If CI fails the\nmerge is never committed: `--ci-on-fail=keep` (default) leaves the reconciled\nmerge uncommitted for fixing (exit 2), `--ci-on-fail=abort` aborts the merge\nand leaves the branch unchanged (exit 2). A failed CI is never treated as an\nimplicit reason to discard or keep the merge: the policy is explicit.\n`rtools git merge --abort` aborts an in-progress uncommitted merge.\n\nExit codes:\n  0  success\n  1  runtime error (io, git, domain error)\n  2  invalid arguments / policy error / dirty tree / merge conflict / CI failed"
)]
pub struct GitMergeArgs {
    /// Branch whose content is merged (read from its Git tree). Not needed
    /// with `--abort`.
    #[arg(required_unless_present = "abort")]
    pub source: Option<String>,
    /// Target branch (must be checked out; its policy decides the result).
    /// Not needed with `--abort`.
    #[arg(required_unless_present = "abort")]
    pub target: Option<String>,
    /// Compute and print the plan only (default).
    #[arg(long)]
    pub dry_run: bool,
    /// Perform the merge after explicit confirmation.
    #[arg(long)]
    pub apply: bool,
    /// Create the merge commit after a successful policy check (requires an
    /// extra confirmation; never pushes).
    #[arg(long)]
    pub commit: bool,
    /// Skip the interactive confirmation prompts (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    /// Run the local CI (`.github/ci.toml`, built-in defaults when absent) on
    /// the reconciled merge result before any merge commit is created.
    #[arg(long)]
    pub ci: bool,
    /// What to do with the uncommitted merge when `--ci` fails: `keep` leaves
    /// the reconciled merge uncommitted for fixing (default); `abort` aborts
    /// the merge and leaves the branch unchanged.
    #[arg(long, value_name = "keep|abort", default_value = "keep")]
    pub ci_on_fail: String,
    /// Abort an in-progress uncommitted merge (restores the pre-merge state).
    #[arg(long)]
    pub abort: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchValidateArgs {
    /// Validate only this branch (defaults to every branch with a policy).
    pub branch: Option<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchDiffArgs {
    /// Source branch.
    pub source: String,
    /// Target branch.
    pub target: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchSyncArgs {
    /// Source branch (content is read from its Git tree).
    pub source: String,
    /// Target branch (its policy decides the resulting composition).
    pub target: String,
    /// Compute and print the plan only (default).
    #[arg(long)]
    pub dry_run: bool,
    /// Apply the plan after explicit confirmation.
    #[arg(long)]
    pub apply: bool,
    /// Force apply despite a dirty working tree (requires an extra confirmation).
    #[arg(long)]
    pub force: bool,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchRestoreArgs {
    /// Backup id (see `rtools git branch backups`).
    pub backup: String,
    /// Show what would be restored without writing.
    #[arg(long)]
    pub dry_run: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct BranchBackupsArgs {
    #[command(flatten)]
    pub common: CommonArgs,
}

fn branch_cmd(args: GitBranchArgs) -> ExitCode {
    let ctx_result = ToolContext::new(&args.common.workspace);
    // Common validation for the legacy leaf form.
    if args.command.is_none() {
        let fmt = match validate_format(&args.common.format, args.common.pretty) {
            Ok(f) => f,
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                return ExitCode::from(2);
            }
        };
        let ctx = match ctx_result {
            Ok(c) => c,
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                return ExitCode::from(1);
            }
        };
        let opts = GitBranchOptions {
            path: args.path,
            name: args.name,
        };
        let report = match git_branch(&ctx, opts) {
            Ok(r) => r,
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                return ExitCode::from(1);
            }
        };
        return emit_branch_legacy(&report, fmt, args.common.pretty, args.common.quiet);
    }
    let path = args.path.clone();
    let name_filter = args.name.clone();
    let Some(command) = args.command else {
        return ExitCode::from(2);
    };
    match command {
        BranchCmd::List(a) => branch_list_cmd(&path, a, name_filter.as_deref()),
        BranchCmd::View(a) => branch_view_cmd(&path, a),
        BranchCmd::Config(a) => branch_config_cmd(&path, a),
        BranchCmd::Validate(a) => branch_validate_cmd(&path, a),
        BranchCmd::Diff(a) => branch_diff_cmd(&path, a),
        BranchCmd::Sync(a) => branch_sync_cmd(&path, a),
        BranchCmd::Restore(a) => branch_restore_cmd(&path, a),
        BranchCmd::Backups(a) => branch_backups_cmd(&path, a),
        BranchCmd::Create(a) => branch_create_cmd(&path, a),
        BranchCmd::Checkout(a) => branch_checkout_cmd(&path, a),
        BranchCmd::Rename(a) => branch_rename_cmd(&path, a),
        BranchCmd::Delete(a) => branch_delete_cmd(&path, a),
        BranchCmd::Track(a) => branch_track_cmd(&path, a),
        BranchCmd::Publish(a) => branch_publish_cmd(&path, a),
    }
}

fn emit_branch_legacy(
    report: &crate::git::branch::GitBranchReport,
    fmt: ReportFormat,
    pretty: bool,
    quiet: bool,
) -> ExitCode {
    match fmt {
        ReportFormat::Text => {
            print!("{}", branch_text(report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match branch_json(report, pretty) {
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
        },
        _ => {
            if !quiet {
                eprintln!("error: --format not supported for `git branch`");
            }
            ExitCode::from(2)
        }
    }
}

fn branch_emit<T: serde::Serialize>(
    report: &T,
    text: String,
    common: &CommonArgs,
    fmt: ReportFormat,
) -> ExitCode {
    match fmt {
        ReportFormat::Text => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::git::branch::report::BranchReport::to_json(report, common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            if !common.quiet {
                eprintln!("error: --format not supported for `git branch`");
            }
            ExitCode::from(2)
        }
    }
}

fn branch_setup(common: &CommonArgs, path: &str) -> Result<(ReportFormat, ToolContext), ExitCode> {
    let fmt = match validate_format(&common.format, common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return Err(ExitCode::from(2));
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return Err(ExitCode::from(1));
        }
    };
    // The positional/inherited `path` is resolved against the workspace (it
    // may be absolute, relative or `..`). An explicit path that resolves
    // outside the workspace is reported as such (exit 2); a relative path
    // that escapes is reported by the resolver as a tool error. `.` (the
    // default) always resolves to the workspace root.
    if !path.is_empty() && path != "." {
        if let Err(e) = crate::security::WorkspaceSecurity::resolve_existing(&ctx, path) {
            let git_err = match e {
                crate::registry::ToolError::PermissionDenied(msg) => {
                    GitError::OutsideWorkspace(msg)
                }
                other => GitError::from(other),
            };
            // The operation name is not known at this point (the caller owns
            // the leaf command); the error is reported with an empty
            // operation and the same structured contract.
            if fmt == ReportFormat::Json {
                let payload =
                    crate::git::branch::management::ManagementError::from_error("", &git_err);
                if let Ok(s) = serde_json::to_string(&payload) {
                    println!("{s}");
                }
            }
            return Err(fail_common(common, &git_err, 1));
        }
    }
    Ok((fmt, ctx))
}

fn fail_common(common: &CommonArgs, e: &GitError, code: u8) -> ExitCode {
    if !common.quiet {
        eprintln!("error: {e}");
    }
    // Invalid arguments (policy conflicts, dirty tree, target not checked out,
    // traversal, bad branch/backup names) are user errors → exit 2; runtime
    // and git failures keep the caller-provided code (usually 1).
    let code = match e {
        GitError::InvalidArgument(_)
        | GitError::NotFound(_)
        | GitError::NotARepository(_)
        | GitError::NotADirectory(_)
        | GitError::NotAFile(_)
        | GitError::OutsideWorkspace(_)
        | GitError::PermissionDenied(_)
        | GitError::UnsupportedObjectFormat { .. } => 2,
        GitError::Tool(
            crate::registry::ToolError::PermissionDenied(_)
            | crate::registry::ToolError::InvalidArguments(_)
            | crate::registry::ToolError::NotFound(_),
        ) => 2,
        _ => code,
    };
    ExitCode::from(code)
}

fn branch_list_cmd(path: &str, args: BranchListArgs, name_filter: Option<&str>) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let mut report = match crate::git::branch_ops::list(&ctx, path, args.remote) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    if let Some(filter) = name_filter.filter(|f| !f.is_empty()) {
        report.branches.retain(|b| b.name == filter);
    }
    let text = crate::git::branch::report::BranchReport::list_text(&report);
    branch_emit(&report, text, &args.common, fmt)
}

fn branch_view_cmd(path: &str, args: BranchViewArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::view(&ctx, path, &args.branch) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    let text = crate::git::branch::report::BranchReport::view_text(&report);
    branch_emit(&report, text, &args.common, fmt)
}

fn branch_config_cmd(path: &str, args: BranchConfigArgs) -> ExitCode {
    if let Some(command) = args.command.clone() {
        return match command {
            BranchConfigCmd::Discover(a) => config_discover_cmd(path, &args, a),
            BranchConfigCmd::Generate(a) => config_generate_cmd(path, &args, a),
            BranchConfigCmd::ImportLegacy(a) => config_import_legacy_cmd(path, &args, a),
            BranchConfigCmd::Check(a) => config_check_cmd(path, &args, a),
            BranchConfigCmd::Show(a) => config_show_cmd(path, &args, a),
        };
    }
    let common = args.common.clone();
    let (fmt, ctx) = match branch_setup(&common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::config_cmd(
        &ctx,
        path,
        args.branch.as_deref(),
        args.init,
        args.include.as_deref(),
        args.exclude.as_deref(),
        &args.add_include,
        &args.add_exclude,
        args.dry_run,
    ) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let mut text = String::new();
    text.push_str(&format!("Config: {}\n", report.path));
    if report.created {
        text.push_str("Created: yes\n");
    }
    if report.written {
        text.push_str("Written: yes\n");
    }
    text.push_str(&format!("Valid: {}\n", report.valid));
    for e in &report.errors {
        text.push_str(&format!("Error: {e}\n"));
    }
    let exit = branch_emit(&report, text, &common, fmt);
    if report.valid {
        exit
    } else {
        ExitCode::from(2)
    }
}

/// Resolve the effective `CommonArgs` for a `branch config` subcommand:
/// the subcommand's own `--json` is an alias for `--format json`, while the
/// parent `branch config --format ... --pretty --quiet --workspace ...` flags
/// apply when the subcommand did not specify them. Returns the resolved
/// common args and the validated format.
fn config_effective_common(
    parent: &BranchConfigArgs,
    sub: &CommonArgs,
    sub_json: bool,
) -> Result<(CommonArgs, ReportFormat), String> {
    let mut common = sub.clone();
    if common.workspace == std::path::Path::new(".") {
        common.workspace = parent.common.workspace.clone();
    }
    if common.format == "text" && parent.common.format != "text" {
        common.format = parent.common.format.clone();
    }
    if !common.pretty {
        common.pretty = parent.common.pretty;
    }
    if !common.quiet {
        common.quiet = parent.common.quiet;
    }
    if sub_json {
        common.format = "json".to_string();
    }
    let fmt = validate_format(&common.format, common.pretty)?;
    Ok((common, fmt))
}

/// Interactive wizard state returned by `generate_wizard`.
struct WizardOutcome {
    branches: Vec<String>,
    output: String,
}

/// TTY wizard for `rtools git branch config generate`: choose branches,
/// confirm include patterns, exclude directories, add patterns, change the
/// policy, review the TOML and confirm writing.
fn generate_wizard(
    ctx: &ToolContext,
    path: &str,
    common: &CommonArgs,
) -> Result<Option<WizardOutcome>, ExitCode> {
    use std::io::Write;

    let report = match crate::git::branch_ops::discover(ctx, path, None) {
        Ok(r) => r,
        Err(e) => return Err(fail_common(common, &e, 1)),
    };
    let mut available: Vec<String> = report.analysed_branches.clone();
    for skipped in &report.skipped_branches {
        if !available.contains(&skipped.branch) {
            available.push(skipped.branch.clone());
        }
    }

    let prompt = |text: &str| -> Result<String, ExitCode> {
        print!("{text}");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) | Err(_) => Err(ExitCode::from(1)),
            Ok(_) => Ok(line.trim().to_string()),
        }
    };

    println!("Branch Policy Auto Discovery — interactive generator");
    println!(
        "Repository: {}",
        crate::github::format::sanitize_terminal_text(&report.repository)
    );
    println!("Detected branches: {}", available.join(", "));
    let answer = prompt(&format!(
        "Branches to analyse (comma-separated, empty = all: {}): ",
        available.join(", ")
    ))?;
    let mut selected: Vec<String> = Vec::new();
    if !answer.is_empty() {
        for part in answer.split(',') {
            let name = part.trim();
            if name.is_empty() {
                continue;
            }
            if !available.iter().any(|b| b == name) {
                if !common.quiet {
                    eprintln!("error: unknown branch: {name}");
                }
                return Err(ExitCode::from(2));
            }
            if !selected.iter().any(|b| b == name) {
                selected.push(name.to_string());
            }
        }
    }
    let analysed: Vec<String> = if selected.is_empty() {
        available.clone()
    } else {
        selected.clone()
    };
    let filter: Option<Vec<String>> = if selected.is_empty() {
        None
    } else {
        Some(selected.clone())
    };
    let report = match crate::git::branch_ops::discover(ctx, path, filter.as_deref()) {
        Ok(r) => r,
        Err(e) => return Err(fail_common(common, &e, 1)),
    };

    // Suggested policies of the analysed branches (editable).
    let mut policies: Vec<crate::git::branch::auto::SuggestedPolicy> = report
        .suggested
        .iter()
        .filter(|s| analysed.iter().any(|b| b == &s.branch))
        .cloned()
        .collect();
    for b in &analysed {
        if !policies.iter().any(|s| &s.branch == b) {
            policies.push(crate::git::branch::auto::SuggestedPolicy {
                branch: b.clone(),
                policy: crate::git::branch::config::BranchPolicy::Managed,
                include: vec!["**".to_string()],
                exclude: Vec::new(),
                origin: "generated".into(),
                preserved: false,
                uncertain: Vec::new(),
            });
        }
    }

    let mut output = ".github/branch.toml".to_string();
    loop {
        println!();
        for p in &policies {
            println!(
                "[{}] policy={} include={} exclude={}",
                p.branch,
                p.policy.as_str(),
                p.include.len(),
                p.exclude.len()
            );
        }
        for u in report.all_uncertain() {
            println!("  uncertain: {} ({})", u.path, u.reason);
        }
        println!();
        println!("Actions:");
        println!("  1  confirm/keep the suggested include patterns");
        println!("  2  exclude a directory (e.g. docs)");
        println!("  3  add an include or exclude pattern");
        println!("  4  change policy (managed/unmanaged) or set unmanaged");
        println!("  5  show the generated TOML");
        println!("  6  set output path (current: {output})");
        println!("  w  write the configuration (asks for confirmation)");
        println!("  q  cancel without writing");
        let choice = prompt("Action [1-6/w/q]: ")?;
        match choice.as_str() {
            "1" | "" => {
                for p in policies.iter_mut() {
                    let _ = prompt(&format!(
                        "{}: confirm include patterns ({}): [Enter = accept] ",
                        p.branch,
                        p.include.join(", ")
                    ))?;
                }
            }
            "2" => {
                let branch = prompt(&format!(
                    "Branch to add the exclude to (empty = all analysed: {}): ",
                    analysed.join(", ")
                ))?;
                let dir = prompt("Directory or pattern to exclude (e.g. docs or docs/**): ")?;
                if dir.is_empty() {
                    continue;
                }
                if dir.starts_with('-') || dir.starts_with('/') || dir.contains("..") {
                    if !common.quiet {
                        eprintln!("error: invalid pattern: {dir}");
                    }
                    return Err(ExitCode::from(2));
                }
                let pattern = if dir.ends_with('/')
                    || dir.ends_with("/**")
                    || dir.contains('.')
                    || dir.contains('*')
                {
                    dir.clone()
                } else {
                    format!("{dir}/**")
                };
                for p in policies.iter_mut() {
                    if branch.is_empty() || p.branch == branch {
                        p.exclude.retain(|x| x != &pattern);
                        p.exclude.push(pattern.clone());
                    }
                }
            }
            "3" => {
                let branch = prompt("Branch to modify (empty = all analysed): ")?;
                let kind = prompt("Add to which list? [include/exclude]: ")?;
                let pattern = prompt("Pattern: ")?;
                if pattern.is_empty() {
                    continue;
                }
                if pattern.starts_with('-') || pattern.starts_with('/') || pattern.contains("..") {
                    if !common.quiet {
                        eprintln!("error: invalid pattern: {pattern}");
                    }
                    return Err(ExitCode::from(2));
                }
                let is_exclude = match kind.as_str() {
                    "include" => false,
                    "exclude" => true,
                    other => {
                        if !common.quiet {
                            eprintln!("error: expected include or exclude, got {other:?}");
                        }
                        return Err(ExitCode::from(2));
                    }
                };
                for p in policies.iter_mut() {
                    if branch.is_empty() || p.branch == branch {
                        let list = if is_exclude {
                            &mut p.exclude
                        } else {
                            &mut p.include
                        };
                        if !list.iter().any(|x| x == &pattern) {
                            list.push(pattern.clone());
                        }
                    }
                }
            }
            "4" => {
                let branch = prompt("Branch whose policy to change: ")?;
                let policy = prompt("Policy [managed/unmanaged]: ")?;
                let parsed = match policy.as_str() {
                    "managed" => Some(crate::git::branch::config::BranchPolicy::Managed),
                    "unmanaged" => Some(crate::git::branch::config::BranchPolicy::Unmanaged),
                    _ => None,
                };
                let Some(parsed) = parsed else {
                    if !common.quiet {
                        eprintln!("error: policy must be managed or unmanaged");
                    }
                    return Err(ExitCode::from(2));
                };
                for p in policies.iter_mut() {
                    if p.branch == branch {
                        p.policy = parsed;
                    }
                }
            }
            "5" => match crate::git::branch::auto::build_toml(&policies) {
                Ok(toml) => println!("\n--- {output} ---\n{toml}"),
                Err(e) => return Err(fail_common(common, &e, 1)),
            },
            "6" => {
                let p = prompt("Output path (relative to the repository root): ")?;
                match crate::git::branch::multi_config::validate_output_path(&p) {
                    Ok(p) => output = p,
                    Err(e) => return Err(fail_common(common, &e, 2)),
                }
            }
            "w" => break,
            "q" => {
                println!("Cancelled. No files modified.");
                return Ok(None);
            }
            other => {
                println!("Unknown action: {other}");
            }
        }
    }

    let toml = match crate::git::branch::auto::build_toml(&policies) {
        Ok(t) => t,
        Err(e) => return Err(fail_common(common, &e, 1)),
    };
    println!("\n--- {output} ---\n{toml}");
    let confirm = prompt("Write this configuration? Type 'yes' to write, anything else cancels: ")?;
    if confirm != "yes" {
        println!("Cancelled. No files modified.");
        return Ok(None);
    }
    Ok(Some(WizardOutcome {
        branches: if selected.is_empty() {
            Vec::new()
        } else {
            selected
        },
        output,
    }))
}

fn config_discover_cmd(
    path: &str,
    parent: &BranchConfigArgs,
    args: BranchConfigDiscoverArgs,
) -> ExitCode {
    let (common, fmt) = match config_effective_common(parent, &args.common, args.json) {
        Ok(v) => v,
        Err(e) => {
            if !parent.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let branches = match crate::git::branch::multi_config::parse_branch_list(&args.branches) {
        Ok(b) if b.is_empty() => None,
        Ok(b) => Some(b),
        Err(e) => return fail_common(&common, &e, 2),
    };
    let report = match crate::git::branch_ops::discover(&ctx, path, branches.as_deref()) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::branch::auto::discovery_text(&report);
    branch_emit(&report, text, &common, fmt)
}

fn config_generate_cmd(
    path: &str,
    parent: &BranchConfigArgs,
    args: BranchConfigGenerateArgs,
) -> ExitCode {
    let (common, fmt) = match config_effective_common(parent, &args.common, args.json) {
        Ok(v) => v,
        Err(e) => {
            if !parent.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let mut branches = match crate::git::branch::multi_config::parse_branch_list(&args.branches) {
        Ok(b) if b.is_empty() => None,
        Ok(b) => Some(b),
        Err(e) => return fail_common(&common, &e, 2),
    };
    let mut output = args.output.clone();
    let write = args.apply && !args.dry_run;

    // Interactive wizard: only in a TTY and only without explicit
    // parameters; non-TTY runs always use the explicit flags.
    let interactive = write
        && !args.yes
        && branches.is_none()
        && std::io::IsTerminal::is_terminal(&std::io::stdin());
    if interactive {
        match generate_wizard(&ctx, path, &common) {
            Ok(Some(w)) => {
                branches = if w.branches.is_empty() {
                    None
                } else {
                    Some(w.branches)
                };
                output = w.output;
            }
            Ok(None) => return ExitCode::SUCCESS,
            Err(code) => return code,
        }
    }

    let mut confirm_err: Option<ExitCode> = None;
    let mut confirm = |toml: &str| -> Result<bool, GitError> {
        match crate::cli::actions::confirm_action(
            &common,
            args.yes,
            "",
            "write .github/branch.toml",
        ) {
            Ok(v) => {
                // The TOML is already part of the report; show the exact
                // content that is about to be written in a TTY.
                if v && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                    println!("--- {output} ---\n{toml}");
                }
                Ok(v)
            }
            Err(code) => {
                confirm_err = Some(code);
                Ok(false)
            }
        }
    };
    let report = match crate::git::branch_ops::generate(
        &ctx,
        path,
        branches.as_deref(),
        &output,
        write,
        args.dry_run,
        &mut confirm,
    ) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    if let Some(code) = confirm_err {
        return code;
    }
    let text = crate::git::branch::auto::generate_text(&report);
    branch_emit(&report, text, &common, fmt)
}

fn config_import_legacy_cmd(
    path: &str,
    parent: &BranchConfigArgs,
    args: BranchConfigImportLegacyArgs,
) -> ExitCode {
    let (common, fmt) = match config_effective_common(parent, &args.common, args.json) {
        Ok(v) => v,
        Err(e) => {
            if !parent.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let write = args.apply && !args.dry_run;
    let mut confirm_err: Option<ExitCode> = None;
    let mut confirm = |toml: &str| -> Result<bool, GitError> {
        match crate::cli::actions::confirm_action(
            &common,
            args.yes,
            "",
            "write .github/branch.toml",
        ) {
            Ok(v) => {
                if v && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                    println!("--- {} ---\n{toml}", args.output);
                }
                Ok(v)
            }
            Err(code) => {
                confirm_err = Some(code);
                Ok(false)
            }
        }
    };
    let report = match crate::git::branch_ops::import_legacy(
        &ctx,
        path,
        &args.output,
        write,
        args.dry_run,
        &mut confirm,
    ) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    if let Some(code) = confirm_err {
        return code;
    }
    let conflicts = !report.conflicts.is_empty();
    let text = crate::git::branch::auto::import_legacy_text(&report);
    let exit = branch_emit(&report, text, &common, fmt);
    if conflicts {
        ExitCode::from(2)
    } else {
        exit
    }
}

fn config_check_cmd(
    path: &str,
    parent: &BranchConfigArgs,
    args: BranchConfigCheckArgs,
) -> ExitCode {
    let (common, fmt) = match config_effective_common(parent, &args.common, args.json) {
        Ok(v) => v,
        Err(e) => {
            if !parent.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let report = match crate::git::branch_ops::check(&ctx, path) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::branch::auto::check_text(&report);
    let exit = branch_emit(&report, text, &common, fmt);
    if report.valid {
        exit
    } else {
        ExitCode::from(2)
    }
}

fn config_show_cmd(path: &str, parent: &BranchConfigArgs, args: BranchConfigShowArgs) -> ExitCode {
    let (common, fmt) = match config_effective_common(parent, &args.common, args.json) {
        Ok(v) => v,
        Err(e) => {
            if !parent.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let report = match crate::git::branch_ops::show(&ctx, path) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::branch::auto::show_text(&report);
    let exit = branch_emit(&report, text, &common, fmt);
    if report.valid {
        exit
    } else {
        ExitCode::from(2)
    }
}

fn merge_cmd(args: GitMergeArgs) -> ExitCode {
    let mut common = args.common.clone();
    if args.json {
        common.format = "json".to_string();
    }
    let fmt = match validate_format(&common.format, common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let ci_on_fail = match crate::git::branch::merge::CiOnFail::parse(&args.ci_on_fail) {
        Ok(p) => p,
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if args.abort {
        // Abort an in-progress uncommitted merge: restore the branch.
        match crate::git::branch_ops::abort_merge(&ctx, ".") {
            Ok(true) => {
                if fmt == ReportFormat::Text {
                    println!("Merge aborted: the branch was restored to its pre-merge state.");
                }
                return ExitCode::SUCCESS;
            }
            Ok(false) => {
                if !common.quiet {
                    eprintln!("error: no merge is in progress");
                }
                return ExitCode::from(2);
            }
            Err(e) => return fail_common(&common, &e, 1),
        }
    }
    let (Some(source), Some(target)) = (args.source.as_deref(), args.target.as_deref()) else {
        if !common.quiet {
            eprintln!("error: <SOURCE> and <TARGET> are required");
        }
        return ExitCode::from(2);
    };
    let report = match crate::git::branch_ops::merge_plan(&ctx, ".", source, target) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::branch::merge::merge_text(&report);

    // Dry-run is the default: never mutate without `--apply`.
    if args.dry_run || !args.apply {
        return branch_emit(&report, text, &common, fmt);
    }

    if report.conflicted {
        // Defensive: a plan never carries conflicts.
    }
    if !report.policy_valid || !report.policy_errors.is_empty() {
        if fmt == ReportFormat::Text {
            print!("{text}");
        } else {
            let _ = branch_emit(&report, String::new(), &common, fmt);
        }
        if !common.quiet {
            if report.policy_errors.is_empty() {
                eprintln!("error: target policy could not be validated");
            } else {
                eprintln!(
                    "error: target policy is invalid: {}",
                    report.policy_errors.join("; ")
                );
            }
        }
        return ExitCode::from(2);
    }
    if report.analysis == "missing-source" {
        if fmt == ReportFormat::Text {
            print!("{text}");
        } else {
            let _ = branch_emit(&report, String::new(), &common, fmt);
        }
        if !common.quiet {
            eprintln!("error: source branch not found: {}", source);
        }
        return ExitCode::from(2);
    }
    if report.analysis == "up-to-date" {
        if fmt == ReportFormat::Text {
            print!("{text}");
            println!("Nothing to merge: target already contains source.");
        }
        return branch_emit(&report, String::new(), &common, fmt);
    }
    // An uncommitted merge left by an earlier `--apply` (same source/target)
    // is not a dirty working tree: `--commit` finalizes it (the apply path
    // re-checks the policy and never commits over user changes). Any other
    // merge in progress or user change refuses to start.
    let merge_pending = crate::git::branch_ops::merge_pending(&ctx, ".", source, target);
    if report.dirty && (!report.staged.is_empty() || !report.unstaged.is_empty()) && !merge_pending
    {
        if fmt == ReportFormat::Text {
            print!("{text}");
        } else {
            let _ = branch_emit(&report, String::new(), &common, fmt);
        }
        if !common.quiet {
            eprintln!(
                "error: working tree is not clean ({} staged, {} unstaged); commit or stash your changes before merging",
                report.staged.len(),
                report.unstaged.len()
            );
        }
        return ExitCode::from(2);
    }
    if report
        .warnings
        .iter()
        .any(|w| w.starts_with("target branch") && w.contains("not checked out"))
        && !merge_pending
    {
        if fmt == ReportFormat::Text {
            print!("{text}");
        } else {
            let _ = branch_emit(&report, String::new(), &common, fmt);
        }
        if !common.quiet {
            eprintln!(
                "error: target branch {} is not checked out; check it out before merging",
                target
            );
        }
        return ExitCode::from(2);
    }

    // The plan above was computed from the Git trees; re-check the policy on
    // the target Git tree right before asking for confirmation so a stale
    // plan can never drive a destructive apply.
    match crate::git::branch_ops::merge_plan(&ctx, ".", source, target) {
        Ok(r) if r.policy_valid && r.policy_errors.is_empty() => {}
        Ok(r) => {
            if fmt == ReportFormat::Text {
                print!("{}", crate::git::branch::merge::merge_text(&r));
            }
            if !common.quiet {
                if r.policy_errors.is_empty() {
                    eprintln!("error: target policy could not be validated");
                } else {
                    eprintln!(
                        "error: target policy is invalid: {}",
                        r.policy_errors.join("; ")
                    );
                }
            }
            return ExitCode::from(2);
        }
        Err(e) => return fail_common(&common, &e, 1),
    }

    if fmt == ReportFormat::Text {
        print!("{text}");
    }
    let summary = if fmt == ReportFormat::Text {
        String::new()
    } else {
        text.clone()
    };
    match crate::cli::actions::confirm_action(
        &common,
        args.yes,
        &summary,
        &format!("merge {} into {}", source, target),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    if args.commit {
        match crate::cli::actions::confirm_action(
            &common,
            args.yes,
            "A merge commit will be created after the target policy check (never pushes).\n",
            "create the merge commit",
        ) {
            Ok(true) => {}
            Ok(false) => return ExitCode::SUCCESS,
            Err(code) => return code,
        }
    }

    let result = match crate::git::branch_ops::apply_merge_with_ci(
        &ctx,
        ".",
        source,
        target,
        args.commit,
        if args.ci { Some(ci_on_fail) } else { None },
    ) {
        Ok(r) => r,
        Err(crate::git::error::GitError::InvalidArgument(msg)) => {
            // Refused by the apply checks (dirty tree, merge in progress,
            // target not checked out, ...): report the refusal and keep the
            // exit code consistent with the other preconditions (2).
            if !common.quiet {
                eprintln!("error: invalid argument: {msg}");
            }
            return ExitCode::from(2);
        }
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::branch::merge::merge_text(&result);
    let ci_failed = result.ci_requested
        && result
            .ci_status
            .as_deref()
            .map(|s| s != crate::git::ci::RUN_PASSED)
            .unwrap_or(false);
    // The failure explanation goes to stderr for text and JSON output alike
    // (stdout stays valid JSON with --json).
    if ci_failed && !common.quiet {
        eprintln!(
            "error: local CI failed (run {}); {}",
            result.ci_run_id.as_deref().unwrap_or("?"),
            match result.ci_action.as_deref() {
                Some("aborted") => "the merge was aborted and the branch was left unchanged",
                Some("kept-uncommitted") => {
                    "the reconciled merge was left uncommitted for fixing"
                }
                _ => "the merge was not committed",
            }
        );
    }
    let exit = branch_emit(&result, text, &common, fmt);
    if result.conflicted || !result.reconciliation_complete || ci_failed {
        return ExitCode::from(2);
    }
    exit
}

#[derive(Debug, Args)]
#[command(
    after_help = "Local CI engine. Stages are defined in `.github/ci.toml` (built-in\nstages: format, check, clippy (after check), test, docs, security (disabled\nby default, skipped when cargo-audit is not installed); user stages such as\n`custom` are added under [stages.<name>] with a required command).\n\nEverything is local: no GitHub API, no auto-commit, no push. Run history is\nstored under `.rtools/ci/runs/<run_id>/` (run.json + per-stage logs).\n\nSAFETY: stage commands are shell commands. A `.github/ci.toml` that differs\nfrom the version committed on the checked-out branch (modified or untracked\nin the working tree, brought in by a merge from another branch, or used on a\ndetached HEAD) is untrusted: `run` refuses to execute it unless you consent\nwith `--yes` (this invocation only), `--trust` (also records a persistent\ngrant bound to the exact config content under `.rtools/ci/trust/`) or an\ninteractive TTY confirmation. `list` and `plan` never execute anything and\nwork without consent.\n\nEXAMPLES:\n  rtools git ci\n  rtools git ci run test\n  rtools git ci run format,check,clippy\n  rtools git ci plan\n  rtools git ci --offline --verbose\n  rtools git ci --format json\n  rtools git ci history --limit 10\n  rtools git ci report <RUN_ID>\n\nExit codes:\n  0  success / all selected stages passed\n  1  a stage failed (CI FAIL)\n  2  invalid arguments / invalid configuration / untrusted config without consent / unknown run id"
)]
pub struct GitCiArgs {
    /// Repository path (defaults to the workspace root).
    #[arg(default_value = ".")]
    pub path: String,
    /// Force offline mode (Cargo: CARGO_NET_OFFLINE=true). Without a
    /// subcommand: same as `run --offline`.
    #[arg(long)]
    pub offline: bool,
    /// Verbose diagnostics. Without a subcommand: same as `run --verbose`.
    #[arg(long)]
    pub verbose: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(subcommand)]
    pub command: Option<CiCmd>,
}

#[derive(Debug, Subcommand)]
pub enum CiCmd {
    /// List the configured stages (read-only).
    List(CiListArgs),
    /// Run the selected stages (or every enabled stage without arguments).
    Run(CiRunArgs),
    /// Show the execution plan without running anything (read-only).
    Plan(CiPlanArgs),
    /// List recorded runs (newest first).
    History(CiHistoryArgs),
    /// Show the report of one recorded run.
    Report(CiReportArgs),
    /// Write a default `.github/ci.toml`.
    Init(CiInitArgs),
}

#[derive(Debug, Args)]
pub struct CiListArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
#[command(
    after_help = "Runs the selected stages (plus their transitive dependencies) or every\nenabled stage when no stage is given. Stages are executed with `sh -c` in the\nrepository root with RTOOLS_CI=1, RTOOLS_CI_STAGE and RTOOLS_CI_RUN_ID set.\nIndependent stages run in parallel up to `--jobs`; `clippy` runs after\n`check`. A failed dependency blocks its dependents. With `--fail-fast` no new\nstages are started after the first failure.\n\nEXAMPLES:\n  rtools git ci run\n  rtools git ci run test\n  rtools git ci run format,check,clippy --jobs 2\n  rtools git ci run --offline --verbose\n  rtools git ci run --dry-run\n  rtools git ci run --yes        # consent to an untrusted .github/ci.toml\n  rtools git ci run --trust      # consent and remember this exact config"
)]
pub struct CiRunArgs {
    /// Stages to run (comma-separated; dependencies are added). Empty — every enabled stage.
    #[arg(value_delimiter = ',')]
    pub stages: Vec<String>,
    /// Also select stages by name (repeatable, comma-separated).
    #[arg(long = "stage", value_name = "STAGE")]
    pub stage: Vec<String>,
    /// Select more stages (comma-separated or repeated).
    #[arg(long = "stages", value_delimiter = ',', value_name = "STAGE")]
    pub stages_opt: Vec<String>,
    /// Maximum number of stages running concurrently (default: CPUs, capped at 8).
    #[arg(long, value_name = "N")]
    pub jobs: Option<usize>,
    /// Stop scheduling new stages after the first failure.
    #[arg(long)]
    pub fail_fast: bool,
    /// Force offline mode (Cargo: CARGO_NET_OFFLINE=true).
    #[arg(long)]
    pub offline: bool,
    /// Verbose diagnostics (stage progress on stderr, full output tails).
    #[arg(long)]
    pub verbose: bool,
    /// Show the plan without executing anything (no history is written).
    #[arg(long)]
    pub dry_run: bool,
    /// Consent to execute an untrusted `.github/ci.toml` for this invocation only.
    #[arg(long)]
    pub yes: bool,
    /// Consent to execute an untrusted `.github/ci.toml` and record a
    /// persistent grant bound to the exact config content.
    #[arg(long)]
    pub trust: bool,
    /// Optional label stored with the run in the history.
    #[arg(long, value_name = "TEXT")]
    pub label: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct CiPlanArgs {
    /// Stages to plan (comma-separated; dependencies are added). Empty — every enabled stage.
    #[arg(value_delimiter = ',')]
    pub stages: Vec<String>,
    /// Also select stages by name (repeatable, comma-separated).
    #[arg(long = "stage", value_name = "STAGE")]
    pub stage: Vec<String>,
    /// Select more stages (comma-separated or repeated).
    #[arg(long = "stages", value_delimiter = ',', value_name = "STAGE")]
    pub stages_opt: Vec<String>,
    /// Maximum number of stages running concurrently.
    #[arg(long, value_name = "N")]
    pub jobs: Option<usize>,
    /// Plan with fail-fast enabled.
    #[arg(long)]
    pub fail_fast: bool,
    /// Plan with offline mode enabled.
    #[arg(long)]
    pub offline: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct CiHistoryArgs {
    /// Maximum number of runs to show (0 — all).
    #[arg(long, default_value_t = 20, value_name = "N")]
    pub limit: usize,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct CiReportArgs {
    /// Run id as shown by `rtools git ci history`.
    pub run_id: String,
    /// Show stage stdout/stderr for every stage.
    #[arg(long)]
    pub verbose: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

#[derive(Debug, Args)]
pub struct CiInitArgs {
    /// Overwrite an existing `.github/ci.toml`.
    #[arg(long)]
    pub force: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn ci_emit<T: serde::Serialize>(
    report: &T,
    text: String,
    common: &CommonArgs,
    fmt: ReportFormat,
) -> ExitCode {
    match fmt {
        ReportFormat::Text => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            let json = if common.pretty {
                serde_json::to_string_pretty(report)
            } else {
                serde_json::to_string(report)
            };
            match json {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            if !common.quiet {
                eprintln!("error: --format not supported for `git ci` (expected text|json)");
            }
            ExitCode::from(2)
        }
    }
}

fn ci_setup(
    common: &CommonArgs,
    path: &str,
    json: bool,
) -> Result<(CommonArgs, ReportFormat, ToolContext), ExitCode> {
    let mut effective = common.clone();
    if json {
        effective.format = "json".to_string();
    }
    let fmt = match validate_format(&effective.format, effective.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !effective.quiet {
                eprintln!("error: {e}");
            }
            return Err(ExitCode::from(2));
        }
    };
    if !matches!(fmt, ReportFormat::Text | ReportFormat::Json) {
        if !effective.quiet {
            eprintln!("error: --format not supported for `git ci` (expected text|json)");
        }
        return Err(ExitCode::from(2));
    }
    let ctx = match ToolContext::new(&effective.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !effective.quiet {
                eprintln!("error: {e}");
            }
            return Err(ExitCode::from(1));
        }
    };
    let _ = path;
    Ok((effective, fmt, ctx))
}

fn ci_selectors(positional: &[String], flags: &[String], opt: &[String]) -> Vec<String> {
    let mut raw: Vec<String> = Vec::new();
    raw.extend(positional.iter().cloned());
    raw.extend(flags.iter().cloned());
    raw.extend(opt.iter().cloned());
    crate::git::ci::parse_stage_selectors(&raw)
}

fn ci_cmd(args: GitCiArgs) -> ExitCode {
    let path = args.path.as_str();
    match args.command {
        None => ci_run_cmd(
            path,
            CiRunArgs {
                stages: Vec::new(),
                stage: Vec::new(),
                stages_opt: Vec::new(),
                jobs: None,
                fail_fast: false,
                offline: args.offline,
                verbose: args.verbose,
                dry_run: false,
                yes: false,
                trust: false,
                label: None,
                json: args.json,
                common: args.common,
            },
        ),
        Some(CiCmd::List(a)) => ci_list_cmd(path, a),
        Some(CiCmd::Run(a)) => ci_run_cmd(path, a),
        Some(CiCmd::Plan(a)) => ci_plan_cmd(path, a),
        Some(CiCmd::History(a)) => ci_history_cmd(path, a),
        Some(CiCmd::Report(a)) => ci_report_cmd(path, a),
        Some(CiCmd::Init(a)) => ci_init_cmd(path, a),
    }
}

fn ci_list_cmd(path: &str, args: CiListArgs) -> ExitCode {
    let (common, fmt, ctx) = match ci_setup(&args.common, path, args.json) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let (report, trust) = match crate::git::branch_ops::ci_list(&ctx, path) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::ci::list_text(&report, Some(&trust));
    let exit = ci_emit(&report, text, &common, fmt);
    if !report.config_valid {
        if fmt == ReportFormat::Text && !common.quiet {
            eprintln!(
                "error: invalid {}: {}",
                report.config_path,
                report.config_errors.join("; ")
            );
        }
        return ExitCode::from(2);
    }
    exit
}

fn ci_plan_cmd(path: &str, args: CiPlanArgs) -> ExitCode {
    let (common, fmt, ctx) = match ci_setup(&args.common, path, args.json) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let requested = ci_selectors(&args.stages, &args.stage, &args.stages_opt);
    let options = crate::git::ci::RunOptions {
        stages: if requested.is_empty() {
            None
        } else {
            Some(requested)
        },
        jobs: args.jobs.unwrap_or_else(crate::git::ci::default_jobs),
        fail_fast: if args.fail_fast { Some(true) } else { None },
        offline: if args.offline { Some(true) } else { None },
        dry_run: true,
        ..Default::default()
    };
    let selected = options.stages.clone().unwrap_or_default();
    let (report, trust) = match crate::git::branch_ops::ci_plan(&ctx, path, &selected, &options) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::ci::plan_text(&report, Some(&trust));
    ci_emit(&report, text, &common, fmt)
}

fn ci_run_cmd(path: &str, args: CiRunArgs) -> ExitCode {
    let (common, fmt, ctx) = match ci_setup(&args.common, path, args.json) {
        Ok(v) => v,
        Err(c) => return c,
    };
    if let Some(jobs) = args.jobs {
        if jobs == 0 {
            if !common.quiet {
                eprintln!("error: --jobs must be at least 1");
            }
            return ExitCode::from(2);
        }
    }
    let requested = ci_selectors(&args.stages, &args.stage, &args.stages_opt);
    let options = crate::git::ci::RunOptions {
        stages: if requested.is_empty() {
            None
        } else {
            Some(requested)
        },
        jobs: args.jobs.unwrap_or_else(crate::git::ci::default_jobs),
        fail_fast: if args.fail_fast { Some(true) } else { None },
        offline: if args.offline { Some(true) } else { None },
        dry_run: args.dry_run,
        verbose: args.verbose,
        label: args.label.clone(),
        ..Default::default()
    };

    if !args.dry_run {
        let loaded = match crate::git::branch_ops::ci_loaded_config(&ctx, path) {
            Ok(l) => l,
            Err(e) => return fail_common(&common, &e, 1),
        };
        if !loaded.valid {
            if !common.quiet {
                eprintln!(
                    "error: invalid {}: {}",
                    crate::git::ci::GITHUB_CI_CONFIG_PATH,
                    loaded.errors.join("; ")
                );
            }
            return ExitCode::from(2);
        }
        if let Some(stages) = &options.stages {
            if let Err(e) = crate::git::ci::validate_selection(&loaded.config, stages) {
                return fail_common(&common, &e, 2);
            }
        }
        let trust = match crate::git::branch_ops::ci_trust(&ctx, path) {
            Ok(t) => t,
            Err(e) => return fail_common(&common, &e, 1),
        };
        if trust.state == crate::git::ci::TrustState::Untrusted && !args.yes && !args.trust {
            // Interactive TTY: show the commands of the untrusted config and
            // ask for an explicit confirmation; non-TTY: refuse (exit 2) with
            // the consent options.
            if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                if !common.quiet {
                    eprintln!(
                        "error: {} is not trusted: {}",
                        crate::git::ci::GITHUB_CI_CONFIG_PATH,
                        crate::git::ci::sanitize_ci_text(&trust.reason)
                    );
                    eprintln!(
                        "re-run with --yes (this invocation only) or --trust (remember this exact config content)"
                    );
                }
                return ExitCode::from(2);
            }
            let mut summary = format!(
                "{} is not trusted: {}\nStages that will be executed:\n",
                crate::git::ci::GITHUB_CI_CONFIG_PATH,
                crate::git::ci::sanitize_ci_text(&trust.reason)
            );
            for st in &loaded.config.stages {
                if st.enabled {
                    summary.push_str(&format!(
                        "  {}: {}\n",
                        st.name,
                        crate::git::ci::sanitize_ci_text(&st.command)
                    ));
                }
            }
            match crate::cli::actions::confirm_action(
                &common,
                false,
                &summary,
                "execute the untrusted CI configuration",
            ) {
                Ok(true) => {}
                Ok(false) => return ExitCode::SUCCESS,
                Err(code) => return code,
            }
        }
    }

    let report = match crate::git::branch_ops::ci_run(
        &ctx,
        path,
        &options,
        args.yes || args.trust,
        args.trust,
    ) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::ci::run_text(&report, args.verbose);
    let exit = ci_emit(&report, text, &common, fmt);
    if report.status != crate::git::ci::RUN_PASSED {
        if fmt == ReportFormat::Text && !common.quiet {
            eprintln!("CI FAIL (run {})", report.run_id);
        }
        return ExitCode::from(1);
    }
    exit
}

fn ci_history_cmd(path: &str, args: CiHistoryArgs) -> ExitCode {
    let (common, fmt, ctx) = match ci_setup(&args.common, path, args.json) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::ci_history(&ctx, path, args.limit) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::ci::history_text(&report);
    ci_emit(&report, text, &common, fmt)
}

fn ci_report_cmd(path: &str, args: CiReportArgs) -> ExitCode {
    let (common, fmt, ctx) = match ci_setup(&args.common, path, args.json) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::ci_report(&ctx, path, &args.run_id) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::ci::report_text(&report, args.verbose);
    let exit = ci_emit(&report, text, &common, fmt);
    if report.status != crate::git::ci::RUN_PASSED {
        return ExitCode::from(1);
    }
    exit
}

fn ci_init_cmd(path: &str, args: CiInitArgs) -> ExitCode {
    let (common, fmt, ctx) = match ci_setup(&args.common, path, args.json) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::ci_init(&ctx, path, args.force) {
        Ok(r) => r,
        Err(e) => return fail_common(&common, &e, 1),
    };
    let text = crate::git::ci::init_text(&report);
    let exit = ci_emit(&report, text, &common, fmt);
    // An existing invalid config that was left untouched is reported, not
    // overwritten; only a write that produced an invalid file is an error.
    if report.written && !report.valid {
        return ExitCode::from(2);
    }
    exit
}

fn branch_validate_cmd(path: &str, args: BranchValidateArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::validate(&ctx, path, args.branch.as_deref()) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    let text = crate::git::branch::report::BranchReport::validation_text(&report);
    let exit = branch_emit(&report, text, &args.common, fmt);
    if report.valid {
        exit
    } else {
        ExitCode::from(2)
    }
}

fn branch_diff_cmd(path: &str, args: BranchDiffArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::diff(&ctx, path, &args.source, &args.target) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    let text = crate::git::branch::report::BranchReport::diff_text(&report);
    branch_emit(&report, text, &args.common, fmt)
}

fn branch_sync_cmd(path: &str, args: BranchSyncArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let (plan, dirty) = match crate::git::branch_ops::plan(&ctx, path, &args.source, &args.target) {
        Ok(v) => v,
        Err(e) => return fail_common(&args.common, &e, 1),
    };

    let has_sync_changes = crate::git::branch::comparison::has_sync_changes(&plan);

    let text = crate::git::branch::report::BranchReport::plan_text(&plan);
    // Policy conflicts refuse the operation in both dry-run and apply mode
    // (the plan is still reported). Dry-run JSON mirrors apply JSON: the plan
    // JSON goes to stdout and the human plan text to stderr (unless --quiet).
    if !plan.conflicts.is_empty() {
        let mut out = text.clone();
        out.push_str(if args.dry_run || !args.apply {
            "Policy conflicts would prevent synchronization.\n"
        } else {
            "Policy conflicts prevent synchronization.\n"
        });
        if fmt == ReportFormat::Json {
            if !args.common.quiet {
                eprint!("{text}");
            }
            let _ = branch_emit(&plan, String::new(), &args.common, fmt);
        } else {
            let _ = branch_emit(&plan, out, &args.common, fmt);
        }
        return ExitCode::from(2);
    }
    if args.dry_run || !args.apply {
        // Dry-run is the default: never mutate without `--apply`. Policy
        // conflicts (including an invalid or staged-corrupt target policy) are
        // reflected in the reported exit code so callers can refuse early.
        let mut out = text.clone();
        out.push_str("Dry-run: completed\nUse --apply to execute synchronization.\n");
        if !dirty.is_clean() {
            out.push_str(&format!(
                "Working tree: not clean ({} staged, {} unstaged, {} untracked)\n",
                dirty.staged.len(),
                dirty.unstaged.len(),
                dirty.untracked.len()
            ));
        }
        return branch_emit(&plan, out, &args.common, fmt);
    }

    // Apply path: explicit confirmation first.
    // A non-checked-out target cannot be materialized in the working tree;
    // refuse before prompting when there is anything to apply.
    if !args.force {
        match crate::git::branch_ops::checked_out_branch(&ctx, path) {
            Ok(Some(ref current)) if current == &args.target => {}
            Ok(current) => {
                let current = current.as_deref().unwrap_or("detached HEAD");
                return branch_sync_fail(
                    &args.common,
                    &text,
                    fmt,
                    &crate::git::error::GitError::InvalidArgument(format!(
                        "target branch {} is not checked out (current branch: {current}); check it out before applying",
                        args.target
                    )),
                );
            }
            Err(e) => return fail_common(&args.common, &e, 1),
        }
    }
    if has_sync_changes && !args.force && !dirty.is_clean() {
        let msg = format!(
            "working tree is not clean ({} staged, {} unstaged, {} untracked); commit/stash or use --force",
            dirty.staged.len(),
            dirty.unstaged.len(),
            dirty.untracked.len()
        );
        let mut out = text.clone();
        out.push_str(&(msg[..1].to_uppercase() + &msg[1..]));
        out.push_str(".\n");
        if fmt == ReportFormat::Json {
            if !args.common.quiet {
                eprint!("{text}");
                eprintln!("error: {msg}");
            }
            let _ = branch_emit(&plan, String::new(), &args.common, fmt);
        } else {
            if !args.common.quiet {
                eprintln!("error: {msg}");
            }
            let _ = branch_emit(&plan, out, &args.common, fmt);
        }
        return ExitCode::from(2);
    }
    if !has_sync_changes {
        // Idempotent: the effective target (tree + index) already matches
        // the policy; nothing to confirm or apply.
        let mut out = text;
        out.push_str("Nothing to synchronize: target already matches the policy.\n");
        return branch_emit(&plan, out, &args.common, fmt);
    }

    if fmt == ReportFormat::Text {
        print!("{text}");
    }
    let summary = if fmt == ReportFormat::Text {
        String::new()
    } else {
        text.clone()
    };
    match crate::cli::actions::confirm_action(
        &args.common,
        args.yes,
        &summary,
        "apply branch synchronization",
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    if args.force {
        match crate::cli::actions::confirm_action(
            &args.common,
            args.yes,
            "Force apply: the working tree is not clean; user changes will be kept and conflicting files skipped.\n",
            "force branch synchronization",
        ) {
            Ok(true) => {}
            Ok(false) => return ExitCode::SUCCESS,
            Err(code) => return code,
        }
    }

    let result = match crate::git::branch_ops::apply_plan(
        &ctx,
        path,
        &args.source,
        &args.target,
        args.force,
    ) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    let text = crate::git::branch::report::BranchReport::result_text(&result);
    branch_emit(&result, text, &args.common, fmt)
}

/// Emit a sync failure: text reports in text mode, `error: ...` on stderr for
/// JSON mode (so the JSON contract on stdout stays clean).
fn branch_sync_fail(
    common: &CommonArgs,
    plan_text: &str,
    fmt: ReportFormat,
    err: &crate::git::error::GitError,
) -> ExitCode {
    if !common.quiet {
        if fmt == ReportFormat::Text {
            eprint!("{plan_text}");
        }
        eprintln!("error: {err}");
    }
    if fmt == ReportFormat::Json {
        // Keep JSON mode parseable: a refusal is a structured error object on
        // stdout (same shape as the branch-management errors).
        let payload = crate::git::branch::management::ManagementError::from_error("sync", err);
        if let Ok(s) = serde_json::to_string(&payload) {
            println!("{s}");
        }
    }
    ExitCode::from(2)
}

fn branch_restore_cmd(path: &str, args: BranchRestoreArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::restore(&ctx, path, &args.backup, args.dry_run) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    let text = crate::git::branch::report::BranchReport::restore_text(&report);
    branch_emit(&report, text, &args.common, fmt)
}

fn branch_backups_cmd(path: &str, args: BranchBackupsArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let records = match crate::git::branch_ops::backups(&ctx, path) {
        Ok(r) => r,
        Err(e) => return fail_common(&args.common, &e, 1),
    };
    let text = crate::git::branch::report::BranchReport::backups_text(&records);
    branch_emit(&records, text, &args.common, fmt)
}

// ---------------------------------------------------------------------------
// Git Branch Management (`rtools git branch create|checkout|rename|delete|
// track|publish`) — real Git operations, independent of the branch policy
// configuration (which is managed by `list|view|config|validate|diff|sync|
// restore|backups` above).
// ---------------------------------------------------------------------------

/// Emit a structured JSON error on stdout when `--format json` is active and
/// the same message on stderr (as `error: <message>`) unless `--quiet`,
/// then map the `GitError` to the exit code (`2` for invalid arguments,
/// refusals, missing paths and workspace/permission errors; `1` otherwise).
fn fail_management(
    common: &CommonArgs,
    fmt: ReportFormat,
    operation: &str,
    e: &GitError,
) -> ExitCode {
    if fmt == ReportFormat::Json {
        let payload = crate::git::branch::management::ManagementError::from_error(operation, e);
        if let Ok(s) = serde_json::to_string(&payload) {
            println!("{s}");
        }
    }
    fail_common(common, e, 1)
}

/// Emit the management report (text or JSON) and return the exit code.
fn management_emit(
    report: &crate::git::branch::management::ManagementReport,
    common: &CommonArgs,
    fmt: ReportFormat,
) -> ExitCode {
    let text = crate::git::branch::management::management_text(report);
    if fmt == ReportFormat::Json {
        let rendered = if common.pretty {
            serde_json::to_string_pretty(report)
        } else {
            serde_json::to_string(report)
        };
        match rendered {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        }
    } else {
        print!("{text}");
        ExitCode::SUCCESS
    }
}

fn branch_create_cmd(path: &str, args: BranchCreateArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::create_branch(
        &ctx,
        path,
        &args.name,
        args.base.as_deref(),
        args.checkout,
    ) {
        Ok(r) => r,
        Err(e) => return fail_management(&args.common, fmt, "create", &e),
    };
    management_emit(&report, &args.common, fmt)
}

fn branch_checkout_cmd(path: &str, args: BranchCheckoutArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::checkout_branch(&ctx, path, &args.name) {
        Ok(r) => r,
        Err(e) => return fail_management(&args.common, fmt, "checkout", &e),
    };
    management_emit(&report, &args.common, fmt)
}

fn branch_rename_cmd(path: &str, args: BranchRenameArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report =
        match crate::git::branch_ops::rename_branch(&ctx, path, &args.old_name, &args.new_name) {
            Ok(r) => r,
            Err(e) => return fail_management(&args.common, fmt, "rename", &e),
        };
    management_emit(&report, &args.common, fmt)
}

fn branch_track_cmd(path: &str, args: BranchTrackArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::track_branch(
        &ctx,
        path,
        &args.upstream,
        args.local.as_deref(),
        args.force,
    ) {
        Ok(r) => r,
        Err(e) => return fail_management(&args.common, fmt, "track", &e),
    };
    management_emit(&report, &args.common, fmt)
}

fn branch_publish_cmd(path: &str, args: BranchPublishArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    let report = match crate::git::branch_ops::publish_branch(
        &ctx,
        path,
        &args.name,
        &args.remote,
        !args.no_set_upstream,
    ) {
        Ok(r) => r,
        Err(e) => return fail_management(&args.common, fmt, "publish", &e),
    };
    management_emit(&report, &args.common, fmt)
}

fn branch_delete_cmd(path: &str, args: BranchDeleteArgs) -> ExitCode {
    let (fmt, ctx) = match branch_setup(&args.common, path) {
        Ok(v) => v,
        Err(c) => return c,
    };
    // Validate everything before asking for confirmation so nothing is
    // refused after the user already confirmed.
    let report = match crate::git::branch_ops::check_delete_branch(
        &ctx,
        path,
        &args.name,
        args.remote.as_deref(),
        args.force,
    ) {
        Ok(r) => r,
        Err(e) => return fail_management(&args.common, fmt, "delete", &e),
    };
    let summary = crate::git::branch::management::management_text(&report);
    let action = match args.remote.as_deref() {
        Some(remote) => format!("delete remote branch {}/{name}", remote, name = args.name),
        None => format!("delete local branch {}", args.name),
    };
    match crate::cli::actions::confirm_action(&args.common, args.yes, &summary, &action) {
        Ok(true) => {}
        Ok(false) => {
            // Interactive cancellation: nothing was deleted.
            return ExitCode::SUCCESS;
        }
        Err(code) => {
            // Non-TTY without --yes: emit a structured error in JSON mode.
            if fmt == ReportFormat::Json {
                let e = GitError::InvalidArgument(format!(
                    "confirmation required: {action} requires explicit confirmation: \
                     re-run with --yes to confirm non-interactively (nothing was changed)"
                ));
                let payload =
                    crate::git::branch::management::ManagementError::from_error("delete", &e);
                if let Ok(s) = serde_json::to_string(&payload) {
                    println!("{s}");
                }
            }
            return code;
        }
    }
    // `--force` on an unmerged local branch asks for a second, separate
    // confirmation (non-merged is reported by `check_delete`'s `merged` field).
    let unmerged_local = args.remote.is_none()
        && args.force
        && matches!(
            &report.result,
            crate::git::branch::management::ManagementResult::Delete(d)
                if d.merged == Some(false)
        );
    if unmerged_local {
        let warning = format!(
            "WARNING: branch {} is NOT fully merged into HEAD; deleting it with --force may lose commits.\n",
            args.name
        );
        match crate::cli::actions::confirm_action(
            &args.common,
            args.yes,
            &warning,
            &format!("force-delete the unmerged branch {}", args.name),
        ) {
            Ok(true) => {}
            Ok(false) => {
                // Interactive cancellation: nothing was deleted.
                return ExitCode::SUCCESS;
            }
            Err(code) => {
                if fmt == ReportFormat::Json {
                    let e = GitError::InvalidArgument(format!(
                        "confirmation required: force-delete the unmerged branch {} requires explicit confirmation (nothing was changed)",
                        args.name
                    ));
                    let payload =
                        crate::git::branch::management::ManagementError::from_error("delete", &e);
                    if let Ok(s) = serde_json::to_string(&payload) {
                        println!("{s}");
                    }
                }
                return code;
            }
        }
    }
    let result = match crate::git::branch_ops::delete_branch(
        &ctx,
        path,
        &args.name,
        args.remote.as_deref(),
        args.force,
    ) {
        Ok(r) => r,
        Err(e) => return fail_management(&args.common, fmt, "delete", &e),
    };
    if fmt == ReportFormat::Json {
        return management_emit(&result, &args.common, fmt);
    }
    // Text mode: the summary was already printed before the prompt; add a
    // confirmation line after the deletion so the user sees the outcome.
    println!(
        "Deleted {} branch {}{}",
        match args.remote.as_deref() {
            Some(_) => "remote",
            None => "local",
        },
        args.name,
        args.remote
            .as_deref()
            .map(|r| format!(" on remote {r}"))
            .unwrap_or_default()
    );
    ExitCode::SUCCESS
}

#[derive(Debug, Args)]
pub struct GitChangesArgs {
    #[arg(default_value = ".")]
    pub path: String,
    /// Byte budget per patch (staged and unstaged independently).
    #[arg(long, default_value_t = 2 * 1024 * 1024)]
    pub max_bytes: u64,
    /// Skip patch bodies and emit only the file list.
    #[arg(long)]
    pub summary_only: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn changes_cmd(args: GitChangesArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = GitChangesOptions {
        path: args.path,
        max_bytes: args.max_bytes,
        summary_only: args.summary_only,
    };
    let report = match git_changes(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", changes_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match changes_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `git changes`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "MESSAGE: --message / -m <S> (required).\nFILES: --files <P>… restricts the commit to already-staged paths.\nDRY RUN: --dry-run previews without mutating the repository.\nPERMISSIONS: this subcommand requires the `git_write` permission in a\n  non-trusted `ToolContext`; the CLI enables it automatically.\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct GitCommitArgs {
    /// Commit message (required).
    #[arg(short = 'm', long = "message")]
    pub message: String,
    #[arg(default_value = ".")]
    pub path: String,
    /// Restrict the commit to already-staged files (repeatable).
    #[arg(long, value_name = "FILE")]
    pub files: Vec<String>,
    /// Preview the commit without mutating the repository.
    #[arg(long)]
    pub dry_run: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn commit_cmd(args: GitCommitArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = GitCommitOptions {
        path: args.path,
        message: args.message,
        files: args.files,
        dry_run: args.dry_run,
    };
    let report = match git_commit(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", commit_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match commit_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `git commit`");
            }
            ExitCode::from(2)
        }
    }
}
