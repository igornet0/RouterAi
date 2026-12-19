//! `rtools git tag ...` — GitHub tag management CLI.
//!
//! This module only parses arguments and routes them: every network call goes
//! through [`crate::github::tags::TagService`] (which uses the shared
//! [`crate::github::GitHubClient`]) and output is rendered by
//! [`OutputFormatter`].
//!
//! Families:
//!   * `list`   — list repository tags (lightweight + annotated);
//!   * `view`   — show one tag (commit SHA, kind, tagger, message, target commit);
//!   * `create` — create a lightweight or annotated tag at a branch/tag/SHA;
//!   * `delete` — delete a tag (asks for explicit confirmation).

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::actions::confirm_action;
use crate::cli::github::{effective_repo, open_session, with_runtime, IssueCommonArgs, Session};
use crate::github::tags::{TagCreateOptions, TagListJson, TagService};

/// Shared GitHub connection flags for every `tag` subcommand.
#[derive(Debug, Args, Clone)]
pub struct TagCommonArgs {
    /// Target GitHub repository as `owner/repo` (overrides the global `--repo`
    /// and the git remote).
    #[arg(long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
    /// Override the GitHub API base URL (for GitHub Enterprise / tests).
    #[arg(long, value_name = "URL", env = "GITHUB_API_URL")]
    pub api_url: Option<String>,
    /// Disable ANSI colors in text output.
    #[arg(long)]
    pub no_color: bool,
    #[command(flatten)]
    pub common: crate::cli::CommonArgs,
}

impl TagCommonArgs {
    /// Apply the global `rtools git --repo` when no subcommand-level `--repo`
    /// was given.
    pub fn set_global_repo(&mut self, global_repo: Option<&str>) {
        self.repo = effective_repo(self.repo.as_ref(), global_repo);
    }

    /// Open a session for a subcommand that also accepts the `--json`
    /// shorthand (converted to `--format json`).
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

/// `rtools git tag` subcommands.
#[derive(Debug, Subcommand)]
pub enum TagCmd {
    /// List repository tags (newest first as returned by GitHub).
    List(TagListArgs),
    /// Show a single tag: commit SHA, kind, tagger, message and target commit.
    View(TagNameArgs),
    /// Create a lightweight or annotated tag at a branch, tag or commit SHA.
    Create(TagCreateArgs),
    /// Delete a tag (asks for explicit confirmation).
    Delete(TagDeleteArgs),
}

/// `tag list` arguments.
#[derive(Debug, Args)]
pub struct TagListArgs {
    /// Maximum number of tags to return (0 = all).
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: TagCommonArgs,
}

/// `tag view` arguments.
#[derive(Debug, Args)]
pub struct TagNameArgs {
    /// Tag name (e.g. `v2.5.0`).
    pub name: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: TagCommonArgs,
}

/// `tag create` arguments.
#[derive(Debug, Args)]
pub struct TagCreateArgs {
    /// Tag name (e.g. `v2.5.0`).
    pub name: String,
    /// Branch, tag or commit SHA the tag should point to (default: `main`).
    #[arg(long = "ref", value_name = "TARGET", default_value = "main")]
    pub target: String,
    /// Annotated tag message. When given, an annotated tag object is created
    /// and the ref points to it; without it a lightweight tag is created.
    #[arg(long, value_name = "MESSAGE")]
    pub message: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: TagCommonArgs,
}

/// `tag delete` arguments.
#[derive(Debug, Args)]
pub struct TagDeleteArgs {
    /// Tag name to delete (e.g. `v2.5.0`).
    pub name: String,
    /// Skip the interactive confirmation prompt (still explicit).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: TagCommonArgs,
}

/// Run a `tag` subcommand on a Tokio runtime.
pub fn run(cmd: TagCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            TagCmd::List(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                list_cmd(a).await
            }
            TagCmd::View(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                view_cmd(a).await
            }
            TagCmd::Create(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                create_cmd(a).await
            }
            TagCmd::Delete(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                delete_cmd(a).await
            }
        }
    })
}

async fn list_cmd(args: TagListArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = TagService::new(session.client.clone());
    let items = match service.list(&session.repo, args.limit).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = TagListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.tag_list(&payload);
    session.emit(&payload, &text)
}

async fn view_cmd(args: TagNameArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = TagService::new(session.client.clone());
    let detail = match service.view(&session.repo, &args.name).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.tag_detail(&detail);
    session.emit(&detail, &text)
}

async fn create_cmd(args: TagCreateArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = TagService::new(session.client.clone());
    let options = TagCreateOptions {
        name: args.name,
        target: args.target,
        message: args.message,
    };
    let payload = match service.create(&session.repo, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.tag_action(&payload);
    session.emit(&payload, &text)
}

async fn delete_cmd(args: TagDeleteArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = TagService::new(session.client.clone());
    // Resolve first so the confirmation shows the real tag and we never prompt
    // for a tag that does not exist.
    let detail = match service.view(&session.repo, &args.name).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let summary = format!(
        "About to delete {} tag {} ({}) in {}.\n",
        detail.tag.kind,
        detail.tag.name,
        detail
            .tag
            .commit_sha
            .get(..12)
            .unwrap_or(&detail.tag.commit_sha),
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("delete tag {}", detail.tag.name),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let payload = match service.delete(&session.repo, &args.name).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.tag_action(&payload);
    session.emit(&payload, &text)
}
