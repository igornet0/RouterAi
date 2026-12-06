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
use crate::git::log::{format_json as log_json, format_text as log_text, git_log, GitLogOptions};
use crate::git::status::{
    format_json as status_json, format_text as status_text, git_status, GitStatusOptions,
};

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
}

pub fn run(cmd: GitCmd) -> ExitCode {
    match cmd {
        GitCmd::Status(a) => status_cmd(a),
        GitCmd::Diff(a) => diff_cmd(a),
        GitCmd::Log(a) => log_cmd(a),
        GitCmd::Blame(a) => blame_cmd(a),
        GitCmd::Branch(a) => branch_cmd(a),
        GitCmd::Changes(a) => changes_cmd(a),
        GitCmd::Commit(a) => commit_cmd(a),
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
pub struct GitBranchArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub name: Option<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn branch_cmd(args: GitBranchArgs) -> ExitCode {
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
    match fmt {
        ReportFormat::Text => {
            print!("{}", branch_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match branch_json(&report, args.common.pretty) {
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
                eprintln!("error: --format not supported for `git branch`");
            }
            ExitCode::from(2)
        }
    }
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
