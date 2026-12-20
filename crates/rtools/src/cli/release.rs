//! `rtools git release ...` — GitHub Releases management CLI.
//!
//! This module only parses arguments and routes them: every network call goes
//! through [`crate::github::releases::ReleaseService`] (which uses the shared
//! [`crate::github::GitHubClient`]) and output is rendered by
//! `OutputFormatter`.
//!
//! Families:
//!   * releases: `list`, `latest`, `view`, `create`, `edit`, `delete`;
//!   * assets:   `assets`, `upload`, `download`, `asset delete`;
//!   * notes:    `notes generate` (deterministic changelog);
//!   * checks:   `validate` (read-only readiness report; never publishes).

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Subcommand};

use crate::cli::actions::confirm_action;
use crate::cli::github::{
    effective_repo, open_session, read_text_file, with_runtime, IssueCommonArgs, Session,
};
use crate::cli::parse_size;
use crate::github::releases::{
    parse_make_latest, ChangelogOptions, ProgressFn, ReleaseAssetUploadOptions,
    ReleaseCreateOptions, ReleaseDownloadOptions, ReleaseEditOptions, ReleaseListJson,
    ReleaseListOptions, ReleaseService, ReleaseValidateOptions,
};

/// Shared GitHub connection flags for every `release` subcommand.
#[derive(Debug, Args, Clone)]
pub struct ReleaseCommonArgs {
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

impl ReleaseCommonArgs {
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

/// `rtools git release` subcommands.
#[derive(Debug, Subcommand)]
pub enum ReleaseCmd {
    /// List releases in the repository (newest first).
    List(ReleaseListArgs),
    /// Show the latest published release.
    Latest(ReleaseLatestArgs),
    /// Show a single release by tag, including its assets.
    View(ReleaseTagArgs),
    /// Create a release for a tag (the tag is created at `--target` when missing).
    Create(ReleaseCreateArgs),
    /// Edit a release: title, notes, draft/prerelease state, tag, target or "latest".
    Edit(ReleaseEditArgs),
    /// Delete a release (the git tag is kept; asks for explicit confirmation).
    Delete(ReleaseDeleteArgs),
    /// List the assets attached to a release.
    Assets(ReleaseAssetsArgs),
    /// Upload a file as a release asset (streamed, verified after upload).
    Upload(ReleaseUploadArgs),
    /// Download release assets into a directory (verified size and digest).
    Download(ReleaseDownloadArgs),
    /// Manage a single release asset: `delete`.
    #[command(subcommand)]
    Asset(AssetCmd),
    /// Generate release notes / changelog from merged PRs and commits.
    #[command(subcommand)]
    Notes(NotesCmd),
    /// Validate that a release is ready (read-only; never publishes).
    Validate(ReleaseValidateArgs),
}

/// `release list` arguments.
#[derive(Debug, Args)]
pub struct ReleaseListArgs {
    /// Only draft releases.
    #[arg(long)]
    pub draft: bool,
    /// Only pre-releases.
    #[arg(long)]
    pub prerelease: bool,
    /// Only published (non-draft, non-prerelease) releases.
    #[arg(long)]
    pub published: bool,
    /// Maximum number of releases to return (0 = all).
    #[arg(long, default_value_t = 30)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release latest` arguments.
#[derive(Debug, Args)]
pub struct ReleaseLatestArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release view` / `release assets` arguments.
#[derive(Debug, Args)]
pub struct ReleaseTagArgs {
    /// Release tag name (e.g. `v2.5.0`).
    pub tag: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release create` arguments.
#[derive(Debug, Args)]
pub struct ReleaseCreateArgs {
    /// Release tag name (e.g. `v2.5.0`). The tag is created at `--target` when it does not exist.
    #[arg(long, value_name = "TAG")]
    pub tag: String,
    /// Release title (defaults to the tag name).
    #[arg(long)]
    pub title: Option<String>,
    /// Release notes body (Markdown).
    #[arg(long)]
    pub notes: Option<String>,
    /// Read the release notes body from a file.
    #[arg(long, value_name = "FILE")]
    pub notes_file: Option<PathBuf>,
    /// Create the release as a draft (not published).
    #[arg(long)]
    pub draft: bool,
    /// Mark the release as a pre-release.
    #[arg(long)]
    pub prerelease: bool,
    /// Branch or commit the tag is created from when the tag does not exist yet (default: `main`).
    #[arg(long, value_name = "TARGET")]
    pub target: Option<String>,
    /// Ask GitHub to generate release notes (cannot be combined with --notes/--notes-file).
    #[arg(long)]
    pub generate_notes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release edit` arguments.
#[derive(Debug, Args)]
pub struct ReleaseEditArgs {
    /// Release tag name identifying the release to edit.
    pub tag: String,
    /// New release title.
    #[arg(long)]
    pub title: Option<String>,
    /// New release notes body (Markdown).
    #[arg(long)]
    pub notes: Option<String>,
    /// Read the new release notes body from a file.
    #[arg(long, value_name = "FILE")]
    pub notes_file: Option<PathBuf>,
    /// Draft state: `--draft=false` publishes a draft, `--draft=true` turns a release into a draft.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub draft: Option<bool>,
    /// Pre-release state: `--prerelease=true|false`.
    #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
    pub prerelease: Option<bool>,
    /// Rename the release's tag (`--tag-name`).
    #[arg(long = "tag-name", value_name = "TAG")]
    pub tag_name: Option<String>,
    /// Branch or commit the tag targets.
    #[arg(long, value_name = "TARGET")]
    pub target: Option<String>,
    /// Mark this release as latest: `true` | `false` | `legacy`.
    #[arg(long, value_name = "MODE")]
    pub make_latest: Option<String>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release delete` arguments.
#[derive(Debug, Args)]
pub struct ReleaseDeleteArgs {
    /// Release tag name to delete.
    pub tag: String,
    /// Skip the interactive confirmation prompt (still explicit).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release assets` arguments.
#[derive(Debug, Args)]
pub struct ReleaseAssetsArgs {
    /// Release tag name (e.g. `v2.5.0`).
    pub tag: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release upload` arguments.
#[derive(Debug, Args)]
pub struct ReleaseUploadArgs {
    /// Release tag name (e.g. `v2.5.0`).
    pub tag: String,
    /// Local file to upload (streamed from disk).
    pub file: PathBuf,
    /// Override the asset name on GitHub (defaults to the file name).
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Override the detected MIME type (e.g. `application/octet-stream`).
    #[arg(long, value_name = "MIME")]
    pub content_type: Option<String>,
    /// Replace an existing asset with the same name (otherwise a conflict error).
    #[arg(long)]
    pub clobber: bool,
    /// Maximum accepted file size (bytes, or with K/M/G suffix; default: 2 GiB).
    #[arg(long, value_name = "SIZE", value_parser = parse_upload_max_bytes)]
    pub max_bytes: Option<u64>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

fn parse_upload_max_bytes(s: &str) -> Result<u64, String> {
    parse_size(s)
}

/// `release download` arguments.
#[derive(Debug, Args)]
pub struct ReleaseDownloadArgs {
    /// Release tag name (e.g. `v2.5.0`).
    pub tag: String,
    /// Directory to write files into (default: current directory).
    #[arg(long, value_name = "DIR")]
    pub output: Option<PathBuf>,
    /// Download only the asset with this name.
    #[arg(long, value_name = "NAME")]
    pub asset: Option<String>,
    /// Overwrite existing files instead of skipping them.
    #[arg(long)]
    pub clobber: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release asset` subcommands.
#[derive(Debug, Subcommand)]
pub enum AssetCmd {
    /// Delete one asset of a release by name (asks for explicit confirmation).
    Delete(ReleaseAssetDeleteArgs),
}

/// `release asset delete` arguments.
#[derive(Debug, Args)]
pub struct ReleaseAssetDeleteArgs {
    /// Release tag name (e.g. `v2.5.0`).
    pub tag: String,
    /// Asset name to delete.
    pub name: String,
    /// Skip the interactive confirmation prompt (still explicit).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release notes` subcommands.
#[derive(Debug, Subcommand)]
pub enum NotesCmd {
    /// Generate a changelog between two refs (merged PRs, issues, authors, commits).
    Generate(ReleaseNotesGenerateArgs),
}

/// `release notes generate` arguments.
#[derive(Debug, Args)]
pub struct ReleaseNotesGenerateArgs {
    /// Start ref (exclusive), e.g. `v2.4.0`.
    #[arg(long, value_name = "REF")]
    pub from: String,
    /// End ref (inclusive), e.g. `v2.5.0`.
    #[arg(long, value_name = "REF")]
    pub to: String,
    /// Title used in the `# <title> <to>` heading (defaults to the repository name).
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,
    /// Write the rendered Markdown changelog to this file as well.
    #[arg(long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// `release validate` arguments.
#[derive(Debug, Args)]
pub struct ReleaseValidateArgs {
    /// Release tag name to validate (e.g. `v2.5.0`).
    pub tag: String,
    /// Asset name the release is expected to have (repeatable).
    #[arg(long = "expect-asset", value_name = "NAME")]
    pub expect_asset: Vec<String>,
    /// Require at least one CI check to exist for the tag commit.
    #[arg(long)]
    pub require_ci: bool,
    /// Require a successful CI verdict (no pending or failed checks).
    #[arg(long)]
    pub require_checks: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ReleaseCommonArgs,
}

/// Run a `release` subcommand on a Tokio runtime.
pub fn run(cmd: ReleaseCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            ReleaseCmd::List(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                list_cmd(a).await
            }
            ReleaseCmd::Latest(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                latest_cmd(a).await
            }
            ReleaseCmd::View(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                view_cmd(a).await
            }
            ReleaseCmd::Create(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                create_cmd(a).await
            }
            ReleaseCmd::Edit(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                edit_cmd(a).await
            }
            ReleaseCmd::Delete(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                delete_cmd(a).await
            }
            ReleaseCmd::Assets(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                assets_cmd(a).await
            }
            ReleaseCmd::Upload(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                upload_cmd(a).await
            }
            ReleaseCmd::Download(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                download_cmd(a).await
            }
            ReleaseCmd::Asset(AssetCmd::Delete(mut a)) => {
                a.github.set_global_repo(global_repo.as_deref());
                asset_delete_cmd(a).await
            }
            ReleaseCmd::Notes(NotesCmd::Generate(mut a)) => {
                a.github.set_global_repo(global_repo.as_deref());
                notes_generate_cmd(a).await
            }
            ReleaseCmd::Validate(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                validate_cmd(a).await
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Releases
// ---------------------------------------------------------------------------

async fn list_cmd(args: ReleaseListArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let options = ReleaseListOptions {
        limit: args.limit,
        page: args.page,
        draft: args.draft,
        prerelease: args.prerelease,
        published: args.published,
    };
    let items = match service.list(&session.repo, &options).await {
        Ok(i) => i,
        Err(e) => return session.fail(&e),
    };
    let payload = ReleaseListJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.release_list(&payload);
    session.emit(&payload, &text)
}

async fn latest_cmd(args: ReleaseLatestArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let release = match service.latest(&session.repo).await {
        Ok(r) => r,
        Err(e) => return session.fail(&e),
    };
    let payload = crate::github::releases::ReleaseViewJson {
        repository: session.repo.full_name(),
        release,
    };
    let text = session.formatter.release_detail(&payload);
    session.emit(&payload, &text)
}

async fn view_cmd(args: ReleaseTagArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let payload = match service.view(&session.repo, &args.tag).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_detail(&payload);
    session.emit(&payload, &text)
}

async fn create_cmd(args: ReleaseCreateArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let body = match read_body_source(&session, args.notes.as_deref(), args.notes_file.as_deref()) {
        Ok(b) => b,
        Err(code) => return code,
    };
    let options = ReleaseCreateOptions {
        tag_name: args.tag,
        target: args.target,
        title: args.title,
        body,
        draft: args.draft,
        prerelease: args.prerelease,
        generate_notes: args.generate_notes,
    };
    let service = ReleaseService::new(session.client.clone());
    let payload = match service.create(&session.repo, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_result(&payload);
    session.emit(&payload, &text)
}

async fn edit_cmd(args: ReleaseEditArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let body = match read_body_source(&session, args.notes.as_deref(), args.notes_file.as_deref()) {
        Ok(b) => b,
        Err(code) => return code,
    };
    let make_latest = match args.make_latest.as_deref() {
        Some(v) => match parse_make_latest(v) {
            Ok(v) => Some(v),
            Err(e) => return session.fail(&e),
        },
        None => None,
    };
    let options = ReleaseEditOptions {
        tag_name: args.tag_name,
        target: args.target,
        title: args.title,
        body,
        draft: args.draft,
        prerelease: args.prerelease,
        make_latest,
        generate_notes: false,
    };
    if options.is_empty() {
        return session.fail(&crate::github::GitHubError::Validation {
            status: 0,
            message: "nothing to edit: pass at least one of --title, --notes/--notes-file, --draft, --prerelease, --tag, --target, --make-latest"
                .into(),
        });
    }
    let service = ReleaseService::new(session.client.clone());
    let payload = match service.edit(&session.repo, &args.tag, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_result(&payload);
    session.emit(&payload, &text)
}

async fn delete_cmd(args: ReleaseDeleteArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    // Resolve first so the confirmation names the real release and a missing
    // release is a 404 before any prompt.
    let detail = match service.view(&session.repo, &args.tag).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let r = &detail.release;
    let summary = format!(
        "About to delete {} release {} (id {}, {} asset(s)) in {}. The git tag is kept.\n",
        r.state,
        r.tag_name,
        r.id,
        r.assets_count,
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("delete release {}", r.tag_name),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let payload = match service.delete(&session.repo, &args.tag).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_deleted(&payload);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------

async fn assets_cmd(args: ReleaseAssetsArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let payload = match service.list_assets(&session.repo, &args.tag).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_assets(&payload);
    session.emit(&payload, &text)
}

async fn upload_cmd(args: ReleaseUploadArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let progress: Option<Arc<ProgressFn>> = if session.json {
        None
    } else {
        Some(Arc::new(|done: u64, total: u64| {
            let pct = if total > 0 {
                done as f64 * 100.0 / total as f64
            } else {
                0.0
            };
            eprint!(
                "\rUploading: {} / {} ({:.0}%)",
                crate::github::releases::format_bytes(done),
                crate::github::releases::format_bytes(total),
                pct
            );
        }))
    };
    // SEC-11: the uploaded file must be inside the session workspace.
    let file = match session.resolve_input(&args.file) {
        Ok(resolved) => resolved,
        Err(msg) => {
            if !session.quiet {
                eprintln!("error: {msg}");
            }
            return ExitCode::from(2);
        }
    };
    let options = ReleaseAssetUploadOptions {
        file,
        name: args.name,
        content_type: args.content_type,
        clobber: args.clobber,
        max_bytes: args.max_bytes,
        progress,
    };
    let payload = match service
        .upload_asset(&session.repo, &args.tag, &options)
        .await
    {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    if !session.json {
        eprintln!();
    }
    let text = session.formatter.release_upload(&payload);
    session.emit(&payload, &text)
}

async fn download_cmd(args: ReleaseDownloadArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let progress: Option<Arc<ProgressFn>> = if session.json {
        None
    } else {
        Some(Arc::new(|done: u64, total: u64| {
            let pct = if total > 0 {
                done as f64 * 100.0 / total as f64
            } else {
                0.0
            };
            eprint!(
                "\rDownloading: {} / {} ({:.0}%)",
                crate::github::releases::format_bytes(done),
                crate::github::releases::format_bytes(total),
                pct
            );
        }))
    };
    // SEC-11: the download directory is resolved and created inside the
    // session workspace; absolute paths, `..` and symlink escapes are refused.
    let output = match args.output.as_deref() {
        Some(dir) => match session.resolve_output_dir(dir) {
            Ok(resolved) => Some(resolved),
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                // Exit-code contract: rejected arguments/paths -> 2
                // (matches `upload <FILE>` and `--notes-file` above).
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let options = ReleaseDownloadOptions {
        output,
        asset: args.asset,
        clobber: args.clobber,
        max_bytes: None,
        progress,
    };
    let payload = match service
        .download_assets(&session.repo, &args.tag, &options)
        .await
    {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    if !session.json {
        eprintln!();
    }
    let text = session.formatter.release_download(&payload);
    session.emit(&payload, &text)
}

async fn asset_delete_cmd(args: ReleaseAssetDeleteArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    // Resolve first so we only prompt for an asset that exists.
    let assets = match service.list_assets(&session.repo, &args.tag).await {
        Ok(a) => a,
        Err(e) => return session.fail(&e),
    };
    if !assets.items.iter().any(|a| a.name == args.name) {
        let available: Vec<&str> = assets.items.iter().map(|a| a.name.as_str()).collect();
        return session.fail(&crate::github::GitHubError::NotFound {
            status: 404,
            message: format!(
                "asset {:?} not found in release {} (available: {})",
                args.name,
                assets.tag_name,
                if available.is_empty() {
                    "none".to_string()
                } else {
                    available.join(", ")
                }
            ),
        });
    }
    let summary = format!(
        "About to delete asset {} from release {} in {}.\n",
        args.name,
        assets.tag_name,
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("delete asset {}", args.name),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let payload = match service
        .delete_asset(&session.repo, &args.tag, &args.name)
        .await
    {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_asset_deleted(&payload);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// Notes / changelog
// ---------------------------------------------------------------------------

async fn notes_generate_cmd(args: ReleaseNotesGenerateArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let title = args.title.unwrap_or_else(|| session.repo.name.clone());
    let options = ChangelogOptions {
        from: args.from,
        to: args.to,
        title,
    };
    let payload = match service.generate_notes(&session.repo, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    if let Some(path) = &args.output {
        // SEC-11: the changelog output stays inside the workspace.
        let resolved = match session.resolve_output_file(path) {
            Ok(resolved) => resolved,
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                return ExitCode::from(1);
            }
        };
        if let Err(e) = std::fs::write(&resolved, &payload.markdown) {
            if !session.quiet {
                eprintln!("error: cannot write {}: {e}", path.display());
            }
            return ExitCode::from(1);
        }
    }
    if session.json {
        session.emit(&payload, "")
    } else {
        // The markdown changelog is the human output.
        print!("{}", payload.markdown);
        if !payload.markdown.ends_with('\n') {
            println!();
        }
        ExitCode::SUCCESS
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

async fn validate_cmd(args: ReleaseValidateArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ReleaseService::new(session.client.clone());
    let options = ReleaseValidateOptions {
        expect_assets: args.expect_asset,
        require_ci: args.require_ci,
        require_checks: args.require_checks,
    };
    let payload = match service.validate(&session.repo, &args.tag, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.release_validation(&payload);
    let code = session.emit(&payload, &text);
    if code != ExitCode::SUCCESS {
        return code;
    }
    // `Result: NOT READY` is a failed validation (exit 2), `READY` is 0.
    if payload.ready {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Read `--notes` / `--notes-file` into the release body. Both together is a
/// validation error.
fn read_body_source(
    session: &Session,
    notes: Option<&str>,
    notes_file: Option<&std::path::Path>,
) -> Result<Option<String>, ExitCode> {
    if notes.is_some() && notes_file.is_some() {
        return Err(session.fail(&crate::github::GitHubError::Validation {
            status: 0,
            message: "--notes and --notes-file cannot be combined".into(),
        }));
    }
    if let Some(text) = notes {
        return Ok(Some(text.to_string()));
    }
    if let Some(path) = notes_file {
        match read_text_file(session, path) {
            Ok(text) => return Ok(Some(text)),
            Err(msg) => {
                return Err(session.fail(&crate::github::GitHubError::Validation {
                    status: 0,
                    message: msg,
                }))
            }
        }
    }
    Ok(None)
}
