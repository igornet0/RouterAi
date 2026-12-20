//! Git Branch Management: real Git branch operations behind `rtools git branch
//! create|checkout|rename|delete|track|publish`.

#![allow(rustdoc::private_intra_doc_links)]
//!
//! This subsystem is deliberately kept apart from the Branch Policy Management
//! modules (`config`, `manifest`, `discovery`, `comparison`, `safety`,
//! `synchronization`, `validation`, `multi_config`, `auto`, `legacy`, `merge`):
//! branch management never reads, writes or deletes `.github/branch.toml` or
//! `.rtools/branch.toml` and never touches the file composition of a branch.
//! It only reuses the shared infrastructure: [`RepoHandle`] (backend selection
//! and workspace confinement), [`GitError`], `run_git` for SHA-256 repositories
//! and read-only helpers such as `is_safe_branch_name` and
//! `BranchSafety::dirty_state`.
//!
//! Every operation validates its preconditions centrally before touching any
//! ref or the working tree; mutating commands never run a destructive Git
//! step implicitly (`--force` is always explicit, checkout never discards
//! working-tree changes, publish never forces or overwrites a diverged
//! remote branch).
//!
//! Local vs remote:
//! * `create`, `checkout` (local branch or explicit remote-tracking branch),
//!   `rename`, `track` and local `delete` work on the local repository only
//!   (no network).
//! * `delete --remote <REMOTE>` and `publish` contact the remote through the
//!   system `git` CLI (no shell interpolation: every argument is passed
//!   separately to `Command`).

mod checkout;
mod create;
mod delete;
mod publish;
mod rename;
mod track;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::branch::manifest::is_safe_branch_name;
use crate::git::branch::safety::BranchSafety;
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

/// A commit object id as a hex string. Both SHA-1 (40 hex chars) and SHA-256
/// (64 hex chars) repositories are supported: the id is validated as a full
/// hex object id rather than parsed into `git2::Oid`, which is SHA-1 only.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CommitOid(String);

impl CommitOid {
    /// Parse a full hex object id (40 or 64 hex chars, either case).
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        if (t.len() == 40 || t.len() == 64) && t.bytes().all(|b| b.is_ascii_hexdigit()) {
            Some(Self(t.to_ascii_lowercase()))
        } else {
            None
        }
    }

    /// The hex object id.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Parse a `git2::Oid` (SHA-1 backend only) into a commit id.
    pub(super) fn from_git2(oid: git2::Oid) -> Self {
        Self(oid.to_string())
    }

    /// The libgit2 object id (SHA-1 backend only).
    pub(super) fn to_git2(&self) -> Result<git2::Oid, GitError> {
        git2::Oid::from_str(&self.0).map_err(GitError::Git)
    }
}

impl fmt::Display for CommitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub use checkout::{checkout, CheckoutOptions, CheckoutReport};
pub use create::{create, CreateOptions, CreateReport};
pub use delete::{check_delete, delete, DeleteOptions, DeleteReport};
pub use publish::{publish, PublishOptions, PublishReport};
pub use rename::{rename, RenameOptions, RenameReport};
pub use track::{track, TrackOptions, TrackReport};

/// Report of every Git Branch Management operation. Serialized as JSON with a
/// stable top-level shape: `success`, `operation`, then the operation-specific
/// fields flattened next to them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagementReport {
    pub success: bool,
    pub operation: String,
    #[serde(flatten)]
    pub result: ManagementResult,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ManagementResult {
    Create(CreateReport),
    Checkout(CheckoutReport),
    Rename(RenameReport),
    Delete(DeleteReport),
    Track(TrackReport),
    Publish(PublishReport),
}

impl ManagementReport {
    pub(super) fn new(operation: &str, result: ManagementResult) -> Self {
        Self {
            success: true,
            operation: operation.to_string(),
            result,
        }
    }
}

/// Structured error payload printed on stdout when `--format json` is used
/// and an operation fails. The same message is also printed on stderr (as
/// `error: <message>`) unless `--quiet` is given.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagementError {
    pub success: bool,
    pub operation: String,
    pub error: ManagementErrorDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagementErrorDetail {
    /// Stable machine-readable kind: `invalid_arguments`, `not_a_repository`,
    /// `outside_workspace`, `invalid_branch_name`, `branch_exists`,
    /// `branch_not_found`, `detached_head`, `unborn_head`, `dirty_worktree`,
    /// `operation_in_progress`, `remote_not_found`, `remote_branch_not_found`,
    /// `remote_diverged`, `branch_not_merged`, `protected_branch`,
    /// `confirmation_required`, `authentication`, `push_rejected`, `git`,
    /// `io`, `runtime`.
    pub kind: String,
    pub message: String,
}

impl ManagementError {
    pub fn from_git(operation: &str, err: &GitError) -> Self {
        let message = err.to_string();
        Self::from_message(operation, &message)
    }

    /// Map a `GitError` to the stable error kind. Uses the raw error so that
    /// refusals raised by the management checks (which all use
    /// `GitError::InvalidArgument` with structured prefixes) keep their own
    /// kind instead of collapsing into `invalid_arguments`.
    pub fn from_error(operation: &str, err: &GitError) -> Self {
        let message = err.to_string();
        let kind = match err {
            GitError::InvalidArgument(raw) | GitError::Cli(raw) => classify_message(raw),
            GitError::NotFound(_) => "not_found",
            GitError::NotARepository(_) => "not_a_repository",
            GitError::NotADirectory(_) => "not_a_repository",
            GitError::OutsideWorkspace(_) | GitError::PermissionDenied(_) => "outside_workspace",
            GitError::Tool(crate::registry::ToolError::PermissionDenied(_)) => "outside_workspace",
            GitError::Tool(crate::registry::ToolError::InvalidArguments(raw)) => {
                classify_message(raw)
            }
            GitError::Tool(crate::registry::ToolError::NotFound(_)) => "not_found",
            GitError::Io(_) => "io",
            GitError::Regex(_) | GitError::NotAFile(_) => "invalid_arguments",
            GitError::Git(_)
            | GitError::Json(_)
            | GitError::Tool(_)
            | GitError::RepositoryOpen { .. }
            | GitError::UnsupportedObjectFormat { .. } => "git",
        };
        Self {
            success: false,
            operation: operation.to_string(),
            error: ManagementErrorDetail {
                kind: kind.to_string(),
                message,
            },
        }
    }

    fn from_message(operation: &str, message: &str) -> Self {
        Self {
            success: false,
            operation: operation.to_string(),
            error: ManagementErrorDetail {
                kind: classify_message(message).to_string(),
                message: message.to_string(),
            },
        }
    }
}

/// Classify a free-form error message into a stable error kind. Messages raised
/// by this module use a small set of prefixes/markers (see the check helpers
/// below); remote/CLI failures are classified by well-known phrases.
fn classify_message(msg: &str) -> &'static str {
    let lower = msg.to_ascii_lowercase();
    // Prefixes used by `GitError::InvalidArgument` produced here.
    if lower.starts_with("invalid branch name") {
        return "invalid_branch_name";
    }
    if lower.starts_with("branch already exists") {
        return "branch_exists";
    }
    if lower.starts_with("branch not found") || lower.starts_with("remote branch not found") {
        return "branch_not_found";
    }
    if lower.starts_with("branch already tracks") {
        return "upstream_exists";
    }
    if lower.starts_with("current branch") {
        return "current_branch";
    }
    if lower.starts_with("detached head") {
        return "detached_head";
    }
    if lower.starts_with("unborn head") || lower.contains("no commits yet") {
        return "unborn_head";
    }
    if lower.starts_with("working tree is not clean") || lower.starts_with("dirty working tree") {
        return "dirty_worktree";
    }
    if lower.starts_with("operation in progress")
        || lower.contains("merge or rebase is in progress")
        || lower.contains("unfinished merge")
    {
        return "operation_in_progress";
    }
    if lower.starts_with("remote not found") {
        return "remote_not_found";
    }
    if lower.starts_with("remote branch diverged") {
        return "remote_diverged";
    }
    if lower.starts_with("branch is not fully merged") || lower.contains("not fully merged") {
        return "branch_not_merged";
    }
    if lower.starts_with("protected branch") || lower.contains("refusing to delete protected") {
        return "protected_branch";
    }
    if lower.starts_with("confirmation required") {
        return "confirmation_required";
    }
    if lower.starts_with("authentication failed") || lower.contains("authentication failed") {
        return "authentication";
    }
    if lower.starts_with("push rejected")
        || lower.contains("non-fast-forward")
        || lower.contains("failed to push some refs")
    {
        return "push_rejected";
    }
    if lower.starts_with("git cli error") || lower.starts_with("git error") {
        return "git";
    }
    "runtime"
}

// ---------------------------------------------------------------------------
// Shared checks and helpers
// ---------------------------------------------------------------------------

pub(super) fn require_valid_branch_name(name: &str) -> Result<(), GitError> {
    if !is_safe_branch_name(name) || is_bad_git_ref_tail(name) {
        return Err(GitError::InvalidArgument(format!(
            "invalid branch name: {name:?}"
        )));
    }
    Ok(())
}

/// Additional Git refname rules not covered by `is_safe_branch_name`: no
/// trailing `/`, no `//`, no `.lock` suffix, no component starting with `.`,
/// no trailing `.` and no `@`. (These are the rules of `git check-ref-format`
/// that matter for branch names.)
fn is_bad_git_ref_tail(name: &str) -> bool {
    if name.ends_with('/') || name.ends_with('.') || name.ends_with(".lock") || name == "@" {
        return true;
    }
    if name.contains("//")
        || name.contains('*')
        || name.contains('?')
        || name.contains('[')
        || name.contains('\\')
        || name.contains('^')
        || name.contains(':')
    {
        return true;
    }
    if name
        .split('/')
        .any(|c| c.is_empty() || c.starts_with('.') || c.ends_with(".lock"))
    {
        return true;
    }
    // Control characters and DEL are rejected by Git as well.
    name.chars().any(|c| c.is_control())
}

/// Remote names are used as Git CLI arguments and as config section names;
/// restrict them like branch names but without `/`.
pub(super) fn require_valid_remote_name(remote: &str) -> Result<(), GitError> {
    let ok = !remote.is_empty()
        && !remote.starts_with('-')
        && !remote.starts_with('.')
        && !remote.contains("..")
        && !remote.contains("@{")
        && !remote.chars().any(|c| c.is_whitespace() || c.is_control())
        && remote
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(GitError::InvalidArgument(format!(
            "remote not found: invalid remote name {remote:?}"
        )));
    }
    Ok(())
}

/// The currently checked-out branch (`None` for detached HEAD or an unborn
/// branch).
pub(super) fn head_branch(handle: &RepoHandle) -> Result<Option<String>, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let head = match repo.head() {
                Ok(h) => h,
                Err(e) if e.code() == git2::ErrorCode::UnbornBranch => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            if !head.is_branch() {
                return Ok(None);
            }
            Ok(head.shorthand().ok().map(|s| s.to_string()))
        }
        Backend::Cli { toplevel } => {
            match run_git(toplevel, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
                Ok(out) => {
                    let s = String::from_utf8_lossy(&out).trim().to_string();
                    Ok(if s.is_empty() { None } else { Some(s) })
                }
                Err(_) => Ok(None),
            }
        }
    }
}

/// Whether HEAD exists as a real commit (the repository has at least one
/// commit on the current branch). An unborn `main` has no commit yet.
pub(super) fn head_commit_exists(handle: &RepoHandle) -> Result<bool, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => match repo.head() {
            Ok(_) => Ok(true),
            Err(e) if e.code() == git2::ErrorCode::UnbornBranch => Ok(false),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => {
            match run_git(toplevel, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
                Ok(out) => Ok(!String::from_utf8_lossy(&out).trim().is_empty()),
                Err(_) => Ok(false),
            }
        }
    }
}

/// Detached HEAD state: HEAD exists but is not on any branch.
pub(super) fn is_detached(handle: &RepoHandle) -> Result<bool, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            if repo.is_empty()? {
                return Ok(false);
            }
            match repo.head() {
                Ok(h) => Ok(!h.is_branch()),
                Err(e) if e.code() == git2::ErrorCode::UnbornBranch => Ok(false),
                Err(e) => Err(e.into()),
            }
        }
        Backend::Cli { toplevel } => {
            let out = run_git(toplevel, &["symbolic-ref", "--quiet", "HEAD"]);
            match out {
                Ok(_) => Ok(false),
                Err(_) => Ok(head_commit_exists(handle)?),
            }
        }
    }
}

pub(super) fn local_branch_exists(handle: &RepoHandle, branch: &str) -> Result<bool, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => match repo.find_branch(branch, git2::BranchType::Local) {
            Ok(_) => Ok(true),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => {
            let full = format!("refs/heads/{branch}");
            match run_git(toplevel, &["show-ref", "--verify", "--quiet", &full]) {
                Ok(_) => Ok(true),
                Err(GitError::Cli(_)) => Ok(false),
                Err(e) => Err(e),
            }
        }
    }
}

/// Resolve a local branch to its commit id, or `None` when it does not exist.
pub(super) fn local_branch_oid(
    handle: &RepoHandle,
    branch: &str,
) -> Result<Option<CommitOid>, GitError> {
    let full = format!("refs/heads/{branch}");
    match &handle.backend {
        Backend::Libgit2(repo) => match repo.find_reference(&full) {
            Ok(r) => Ok(r.target().map(CommitOid::from_git2)),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => match run_git(toplevel, &["rev-parse", "--verify", &full]) {
            Ok(out) => Ok(parse_oid(String::from_utf8_lossy(&out).trim())),
            Err(GitError::Cli(_)) => Ok(None),
            Err(e) => Err(e),
        },
    }
}

/// Refuse operations that switch or rewrite the working tree while the
/// repository is in the middle of a merge, rebase, cherry-pick, revert or
/// bisect.
pub(super) fn ensure_no_operation_in_progress(handle: &RepoHandle) -> Result<(), GitError> {
    let state = match &handle.backend {
        Backend::Libgit2(repo) => match repo.state() {
            git2::RepositoryState::Clean => None,
            git2::RepositoryState::Merge => Some("merge"),
            git2::RepositoryState::Rebase
            | git2::RepositoryState::RebaseInteractive
            | git2::RepositoryState::RebaseMerge => Some("rebase"),
            git2::RepositoryState::CherryPick | git2::RepositoryState::CherryPickSequence => {
                Some("cherry-pick")
            }
            git2::RepositoryState::Revert | git2::RepositoryState::RevertSequence => Some("revert"),
            git2::RepositoryState::Bisect => Some("bisect"),
            git2::RepositoryState::ApplyMailbox | git2::RepositoryState::ApplyMailboxOrRebase => {
                Some("apply/rebase")
            }
        },
        Backend::Cli { toplevel } => cli_operation_in_progress(toplevel),
    };
    if let Some(what) = state {
        return Err(GitError::InvalidArgument(format!(
            "operation in progress: a {what} is unfinished; finish or abort it before changing branches"
        )));
    }
    Ok(())
}

fn cli_operation_in_progress(toplevel: &Path) -> Option<&'static str> {
    let gitdir = run_git(toplevel, &["rev-parse", "--git-dir"])
        .ok()
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p = PathBuf::from(&s);
            if p.is_absolute() {
                p
            } else {
                toplevel.join(p)
            }
        })?;
    let checks: [(&str, &str); 5] = [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ];
    for (file, what) in checks {
        if gitdir.join(file).exists() {
            return Some(what);
        }
    }
    None
}

/// Refuse operations that would discard or conflict with uncommitted changes.
/// The state is reported in full so the user knows exactly what blocks the
/// operation; nothing is stashed or checked out.
pub(super) fn ensure_clean_worktree(handle: &RepoHandle) -> Result<(), GitError> {
    let state = BranchSafety::dirty_state(&handle.backend, &handle.toplevel)?;
    if state.is_clean() {
        return Ok(());
    }
    let mut parts = Vec::new();
    if !state.staged.is_empty() {
        parts.push(format!("{} staged", state.staged.len()));
    }
    if !state.unstaged.is_empty() {
        parts.push(format!("{} unstaged", state.unstaged.len()));
    }
    if !state.untracked.is_empty() {
        parts.push(format!("{} untracked", state.untracked.len()));
    }
    if !parts.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "working tree is not clean: {}; commit, discard or stash the changes first",
            parts.join(", ")
        )));
    }
    // Only conflicts remain (counted separately by DirtyState).
    if !state.conflicts.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "working tree is not clean: {} unresolved conflict(s); resolve them first",
            state.conflicts.len()
        )));
    }
    Ok(())
}

/// Remotes configured in the repository, in configuration order.
pub(super) fn remote_names(handle: &RepoHandle) -> Result<Vec<String>, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let names = repo.remotes()?;
            Ok(names
                .iter()
                .enumerate()
                .filter_map(|(i, _)| names.get(i).ok().flatten().map(|s| s.to_string()))
                .collect())
        }
        Backend::Cli { toplevel } => {
            let out = run_git(toplevel, &["remote"])?;
            Ok(String::from_utf8_lossy(&out)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect())
        }
    }
}

pub(super) fn require_remote(handle: &RepoHandle, remote: &str) -> Result<(), GitError> {
    require_valid_remote_name(remote)?;
    let remotes = remote_names(handle)?;
    if !remotes.iter().any(|r| r == remote) {
        let available = if remotes.is_empty() {
            "none configured".to_string()
        } else {
            remotes.join(", ")
        };
        return Err(GitError::InvalidArgument(format!(
            "remote not found: {remote} (available: {available})"
        )));
    }
    Ok(())
}

/// Whether a remote-tracking ref (`refs/remotes/<remote>/<branch>`) exists
/// locally (updated by a previous fetch/push).
pub(super) fn remote_tracking_exists(
    handle: &RepoHandle,
    remote: &str,
    branch: &str,
) -> Result<bool, GitError> {
    let full = format!("refs/remotes/{remote}/{branch}");
    match &handle.backend {
        Backend::Libgit2(repo) => match repo.find_reference(&full) {
            Ok(_) => Ok(true),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => {
            match run_git(toplevel, &["show-ref", "--verify", "--quiet", &full]) {
                Ok(_) => Ok(true),
                Err(GitError::Cli(_)) => Ok(false),
                Err(e) => Err(e),
            }
        }
    }
}

/// Upstream of a local branch (`branch.<name>.remote` and
/// `branch.<name>.merge`) as `(remote, remote_branch)`, or `None` when no
/// upstream is configured. A `.` remote means the branch tracks a local
/// branch, which is reported as-is (the local branch name).
pub(super) fn upstream_of(
    handle: &RepoHandle,
    branch: &str,
) -> Result<Option<(String, String)>, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let cfg = repo.config()?;
            let remote = cfg.get_string(&format!("branch.{branch}.remote")).ok();
            let merge = cfg.get_string(&format!("branch.{branch}.merge")).ok();
            Ok(match (remote, merge) {
                (Some(r), Some(m)) => {
                    let name = m.strip_prefix("refs/heads/").unwrap_or(&m).to_string();
                    Some((r, name))
                }
                _ => None,
            })
        }
        Backend::Cli { toplevel } => {
            let cfg = |key: &str| -> Option<String> {
                run_git(toplevel, &["config", "--get", key])
                    .ok()
                    .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            let remote = cfg(&format!("branch.{branch}.remote"));
            let merge = cfg(&format!("branch.{branch}.merge"));
            Ok(match (remote, merge) {
                (Some(r), Some(m)) => {
                    let name = m.strip_prefix("refs/heads/").unwrap_or(&m).to_string();
                    Some((r, name))
                }
                _ => None,
            })
        }
    }
}

/// `true` when `ancestor` is an ancestor of (or equal to) `descendant`.
pub(super) fn is_ancestor(
    handle: &RepoHandle,
    ancestor: &CommitOid,
    descendant: &CommitOid,
) -> Result<bool, GitError> {
    if ancestor == descendant {
        return Ok(true);
    }
    match &handle.backend {
        Backend::Libgit2(repo) => {
            Ok(repo.graph_descendant_of(descendant.to_git2()?, ancestor.to_git2()?)?)
        }
        Backend::Cli { toplevel } => {
            let out = Command::new("git")
                .arg("-C")
                .arg(toplevel)
                .args([
                    "merge-base",
                    "--is-ancestor",
                    ancestor.as_str(),
                    descendant.as_str(),
                ])
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::null())
                .output()?;
            Ok(out.status.success())
        }
    }
}

/// Run the system `git` CLI in `toplevel` with arguments passed separately
/// (no shell). Returns stdout on success; on failure returns an error whose
/// message contains the collected stderr (and is classified into an error kind
/// by [`ManagementError::from_error`]).
pub(super) fn run_git_net(toplevel: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(toplevel)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "true")
        .env("SSH_ASKPASS", "true")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            GitError::Cli(format!(
                "git CLI error: failed to execute `git {}`: {e}",
                args.first().copied().unwrap_or("")
            ))
        })?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = match (stderr.is_empty(), stdout.is_empty()) {
        (false, _) => stderr,
        (true, false) => stdout,
        (true, true) => format!("exit status {}", out.status),
    };
    let lower = detail.to_ascii_lowercase();
    if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("permission denied (publickey)")
        || lower.contains("terminal prompts disabled")
        || lower.contains("access denied")
    {
        return Err(GitError::Cli(format!("authentication failed: {detail}")));
    }
    if lower.contains("non-fast-forward")
        || lower.contains("failed to push some refs")
        || lower.contains("[rejected]")
        || lower.contains("fetch first")
    {
        return Err(GitError::Cli(format!("push rejected: {detail}")));
    }
    Err(GitError::Cli(format!("git CLI error: {detail}")))
}

/// Query the remote for its refs (network; read-only) and return the commit
/// id of `refs/heads/<branch>` on the remote, or `None` when the remote does
/// not have that branch. Uses `git ls-remote --heads <remote> <branch>` with
/// the system Git CLI so authentication/fetch configuration behaves exactly
/// like a normal `git push`/`git fetch`.
pub(super) fn remote_branch_oid(
    toplevel: &Path,
    remote: &str,
    branch: &str,
) -> Result<Option<CommitOid>, GitError> {
    let refs = format!("refs/heads/{branch}");
    let out = run_git_net(toplevel, &["ls-remote", "--heads", remote, &refs])?;
    let text = String::from_utf8_lossy(&out);
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(oid), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name == refs {
            if let Some(parsed) = CommitOid::parse(oid) {
                return Ok(Some(parsed));
            }
        }
    }
    Ok(None)
}

/// Parse a full hex commit id (SHA-1 or SHA-256) from Git CLI output.
pub(super) fn parse_oid(s: &str) -> Option<CommitOid> {
    CommitOid::parse(s)
}

/// Parse `<remote>/<branch>` for operations that take an explicit remote spec
/// (`track`, `checkout`): the remote is the first path component and the
/// branch may contain slashes (`origin/feature/x` → `("origin", "feature/x")`).
/// Both parts are validated.
pub(super) fn parse_remote_branch(spec: &str) -> Result<(String, String), GitError> {
    let spec = spec.trim();
    let (remote, branch) = match spec.split_once('/') {
        Some((r, b)) if !r.is_empty() && !b.is_empty() => (r, b),
        _ => {
            return Err(GitError::InvalidArgument(format!(
                "invalid argument: expected <remote>/<branch>, got {spec:?}"
            )));
        }
    };
    require_valid_remote_name(remote)?;
    require_valid_branch_name(branch)?;
    Ok((remote.to_string(), branch.to_string()))
}

/// A linked worktree (other than the current one) that has `branch` checked
/// out, if any. Git refuses to delete or rename a branch that is checked out
/// in another worktree; report it clearly instead of a raw Git error.
pub(super) fn checked_out_in_other_worktree(
    handle: &RepoHandle,
    branch: &str,
) -> Result<Option<String>, GitError> {
    let current =
        std::fs::canonicalize(&handle.toplevel).unwrap_or_else(|_| handle.toplevel.clone());
    let full = format!("refs/heads/{branch}");
    // Each linked worktree has a `.git` file pointing at `<commondir>/worktrees/<name>`,
    // whose `HEAD` file holds the checked-out ref.
    let worktrees_dir = match &handle.backend {
        Backend::Libgit2(repo) => repo.commondir().join("worktrees"),
        Backend::Cli { toplevel } => {
            let common = run_git(toplevel, &["rev-parse", "--git-common-dir"])?;
            let s = String::from_utf8_lossy(&common).trim().to_string();
            let p = PathBuf::from(&s);
            let base = if p.is_absolute() { p } else { toplevel.join(p) };
            base.join("worktrees")
        }
    };
    let Ok(entries) = std::fs::read_dir(&worktrees_dir) else {
        return Ok(None);
    };
    for entry in entries.flatten() {
        let gitdir = entry.path();
        let head = match std::fs::read_to_string(gitdir.join("HEAD")) {
            Ok(h) => h,
            Err(_) => continue,
        };
        if head.trim() != format!("ref: {full}") {
            continue;
        }
        let gitdir_file = gitdir.join("gitdir");
        let wt_path = std::fs::read_to_string(&gitdir_file)
            .ok()
            .map(|s| {
                let p = PathBuf::from(s.trim());
                // `<wt>/.git` → `<wt>`
                let gitdir = if p.is_absolute() { p } else { gitdir.join(p) };
                gitdir.parent().map(Path::to_path_buf).unwrap_or(gitdir)
            })
            .unwrap_or_else(|| gitdir.clone());
        let canon = std::fs::canonicalize(&wt_path).unwrap_or(wt_path);
        if canon != current {
            return Ok(Some(canon.display().to_string()));
        }
    }
    Ok(None)
}

/// Existing local branches that conflict with `name` as a directory/namespace
/// (`foo` vs `foo/bar`). Git cannot store both `refs/heads/foo` and
/// `refs/heads/foo/bar` as files/directories; report the conflicts clearly.
pub(super) fn nested_branch_conflicts(
    handle: &RepoHandle,
    name: &str,
) -> Result<Vec<String>, GitError> {
    let all = local_branch_names(handle)?;
    let dir_prefix = format!("{name}/");
    let mut nested: Vec<String> = all
        .into_iter()
        .filter(|b| b != name && (b.starts_with(&dir_prefix) || name.starts_with(&format!("{b}/"))))
        .collect();
    nested.sort();
    Ok(nested)
}

/// All local branch short names.
pub(super) fn local_branch_names(handle: &RepoHandle) -> Result<Vec<String>, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let mut names = Vec::new();
            for b in repo.branches(Some(git2::BranchType::Local))? {
                let (branch, _) = b?;
                if let Some(n) = branch.name()? {
                    names.push(n.to_string());
                }
            }
            names.sort();
            Ok(names)
        }
        Backend::Cli { toplevel } => {
            let out = run_git(
                toplevel,
                &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
            )?;
            let mut names: Vec<String> = String::from_utf8_lossy(&out)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            names.sort();
            Ok(names)
        }
    }
}

/// Human-readable rendering of a management report for `--format text`.
pub fn management_text(report: &ManagementReport) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    match &report.result {
        ManagementResult::Create(r) => {
            let _ = writeln!(out, "Created branch {}", r.branch);
            let _ = writeln!(out, "  Base: {}", r.base);
            let _ = writeln!(out, "  Commit: {}", r.commit);
            let _ = writeln!(
                out,
                "  Checked out: {}",
                if r.checked_out { "yes" } else { "no" }
            );
            if let Some(current) = &r.current_branch {
                let _ = writeln!(out, "  Current branch: {current}");
            } else if r.detached_head {
                let _ = writeln!(out, "  Current branch: (detached HEAD)");
            }
        }
        ManagementResult::Checkout(r) => {
            let _ = writeln!(out, "Switched to branch {}", r.branch);
            if let Some(remote) = &r.remote {
                let _ = writeln!(
                    out,
                    "  Tracking: {remote} ({})",
                    if r.created_local_branch {
                        "created local branch"
                    } else {
                        "existing local branch"
                    }
                );
            }
            if let Some(upstream) = &r.upstream {
                let _ = writeln!(out, "  Upstream: {upstream}");
            }
            let _ = writeln!(out, "  Commit: {}", r.commit);
            if let Some(prev) = &r.previous_branch {
                let _ = writeln!(out, "  Previous branch: {prev}");
            } else if r.previous_detached_head {
                let _ = writeln!(out, "  Previous branch: (detached HEAD)");
            }
        }
        ManagementResult::Rename(r) => {
            let _ = writeln!(out, "Renamed branch {} -> {}", r.old_name, r.new_name);
            let _ = writeln!(out, "  Commit: {}", r.commit);
            if r.was_current {
                let _ = writeln!(out, "  Checked out: yes (HEAD follows the rename)");
            }
            if r.detached_head {
                let _ = writeln!(out, "  HEAD: detached (unchanged)");
            }
            if let Some(upstream) = &r.upstream {
                let _ = writeln!(out, "  Upstream: {upstream} (unchanged)");
            }
        }
        ManagementResult::Delete(r) => match &r.remote {
            Some(remote) => {
                let _ = writeln!(
                    out,
                    "Will delete remote branch {}/{} on remote {remote}",
                    remote, r.branch
                );
                let _ = writeln!(out, "  Commit: {}", r.commit);
            }
            None => {
                let _ = writeln!(out, "Will delete local branch {}", r.branch);
                let _ = writeln!(out, "  Commit: {}", r.commit);
                let _ = writeln!(
                    out,
                    "  Merged into HEAD: {}",
                    if r.merged == Some(true) {
                        "yes"
                    } else {
                        "no (--force)"
                    }
                );
            }
        },
        ManagementResult::Track(r) => {
            let _ = writeln!(out, "Branch {} tracks {}", r.branch, r.upstream);
            if let Some(prev) = &r.previous_upstream {
                if r.changed {
                    let _ = writeln!(out, "  Previous upstream: {prev}");
                }
            }
            if !r.changed {
                let _ = writeln!(out, "  Upstream already configured (unchanged)");
            }
        }
        ManagementResult::Publish(r) => {
            let kind = if r.updated_existing {
                "fast-forwarded existing remote branch"
            } else {
                "new remote branch"
            };
            let _ = writeln!(
                out,
                "Published branch {} to {} ({kind})",
                r.branch, r.remote
            );
            let _ = writeln!(out, "  Commit: {}", r.commit);
            if let Some(upstream) = &r.upstream {
                let _ = writeln!(out, "  Upstream: {upstream}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_name_validation_accepts_regular_names() {
        for name in [
            "main",
            "feature/x",
            "feature/x-1",
            "release/v1.2.3",
            "user_name",
            "a.b",
            "UPPER",
            "123",
        ] {
            assert!(
                require_valid_branch_name(name).is_ok(),
                "{name} should be valid"
            );
        }
    }

    #[test]
    fn branch_name_validation_rejects_invalid_names() {
        for name in [
            "",
            " ",
            "-leading",
            "trail.lock",
            "bad..name",
            "bad name",
            "x.lock",
            "a//b",
            "trail/",
            "/lead",
            "a~b",
            "a^b",
            "a:b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "@{x}",
            "@",
            ".hidden",
            "dir/.hidden",
            "dir/.lock",
            "end.",
            "a/..",
            "a\tb",
            "a\nb",
        ] {
            let err = require_valid_branch_name(name).expect_err(name);
            assert!(
                matches!(&err, GitError::InvalidArgument(msg) if msg.starts_with("invalid branch name")),
                "{name:?} → {err}"
            );
        }
    }

    #[test]
    fn remote_name_validation() {
        for name in ["origin", "upstream", "my-remote_1", "a.b"] {
            assert!(
                require_valid_remote_name(name).is_ok(),
                "{name} should be valid"
            );
        }
        for name in [
            "", "-x", ".hidden", "a..b", "a b", "a/b", "a@{b}", "a:b", "a\nb",
        ] {
            let err = require_valid_remote_name(name).expect_err(name);
            assert!(
                matches!(&err, GitError::InvalidArgument(msg) if msg.starts_with("remote not found")),
                "{name:?} → {err}"
            );
        }
    }

    #[test]
    fn parse_remote_branch_splits_on_first_slash() {
        assert_eq!(
            parse_remote_branch("origin/dev").unwrap(),
            ("origin".to_string(), "dev".to_string())
        );
        assert_eq!(
            parse_remote_branch("origin/feature/x").unwrap(),
            ("origin".to_string(), "feature/x".to_string())
        );
        assert_eq!(
            parse_remote_branch(" up/main ").unwrap(),
            ("up".to_string(), "main".to_string())
        );
    }

    #[test]
    fn parse_remote_branch_rejects_malformed_specs() {
        for spec in [
            "",
            "origin",
            "/main",
            "origin/",
            "origin//x",
            "-bad/main",
            "origin/..bad",
            "origin/bad name",
            "origin/@",
            "ori gin/main",
        ] {
            let err = parse_remote_branch(spec).expect_err(spec);
            assert!(
                matches!(err, GitError::InvalidArgument(_)),
                "{spec:?} must be an invalid argument, got {err}"
            );
        }
    }

    #[test]
    fn classify_message_maps_documented_prefixes() {
        let cases = [
            ("invalid branch name: \"x\"", "invalid_branch_name"),
            ("branch already exists: dev", "branch_exists"),
            ("branch not found: dev", "branch_not_found"),
            ("remote branch not found: origin/dev", "branch_not_found"),
            ("branch already tracks origin/main", "upstream_exists"),
            ("current branch: cannot delete main", "current_branch"),
            (
                "detached head: cannot determine the current branch",
                "detached_head",
            ),
            ("unborn head: no commits yet", "unborn_head"),
            ("working tree is not clean: dirty", "dirty_worktree"),
            ("dirty working tree: modified", "dirty_worktree"),
            ("operation in progress: merge", "operation_in_progress"),
            ("remote not found: upstream", "remote_not_found"),
            (
                "remote branch diverged: origin/dev (behind)",
                "remote_diverged",
            ),
            ("branch is not fully merged: dev", "branch_not_merged"),
            ("protected branch: main", "protected_branch"),
            ("confirmation required: pass --yes", "confirmation_required"),
            ("authentication failed: permission denied", "authentication"),
            ("push rejected: non-fast-forward", "push_rejected"),
            ("git CLI error: something broke", "git"),
            ("some other message", "runtime"),
        ];
        for (msg, kind) in cases {
            assert_eq!(classify_message(msg), kind, "message {msg:?}");
        }
    }

    #[test]
    fn management_error_from_error_preserves_kind_and_serializes() {
        let e = GitError::InvalidArgument("branch already exists: dev".into());
        let payload = ManagementError::from_error("create", &e);
        assert!(!payload.success);
        assert_eq!(payload.operation, "create");
        assert_eq!(payload.error.kind, "branch_exists");
        assert!(payload.error.message.contains("branch already exists: dev"));
        let v = serde_json::to_value(&payload).unwrap();
        assert_eq!(v["success"], false);
        assert_eq!(v["operation"], "create");
        assert_eq!(v["error"]["kind"], "branch_exists");
        assert!(v["error"]["message"].is_string());

        let not_repo =
            ManagementError::from_error("checkout", &GitError::NotARepository(".".into()));
        assert_eq!(not_repo.error.kind, "not_a_repository");

        let outside =
            ManagementError::from_error("checkout", &GitError::OutsideWorkspace("x".into()));
        assert_eq!(outside.error.kind, "outside_workspace");

        let tool_outside = ManagementError::from_error(
            "checkout",
            &GitError::Tool(crate::registry::ToolError::PermissionDenied(
                "path outside workspace".into(),
            )),
        );
        assert_eq!(tool_outside.error.kind, "outside_workspace");

        let io =
            ManagementError::from_error("create", &GitError::Io(std::io::Error::other("boom")));
        assert_eq!(io.error.kind, "io");

        let cli = ManagementError::from_error(
            "publish",
            &GitError::Cli("authentication failed: no token".into()),
        );
        assert_eq!(cli.error.kind, "authentication");
    }

    #[test]
    fn management_report_serializes_untagged_operation_fields() {
        use crate::git::branch::management::create::CreateReport;
        let report = ManagementReport::new(
            "create",
            ManagementResult::Create(CreateReport {
                branch: "feature".into(),
                base: "main".into(),
                commit: "0123456789012345678901234567890123456789".into(),
                checked_out: false,
                current_branch: Some("main".into()),
                detached_head: false,
            }),
        );
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["success"], true);
        assert_eq!(v["operation"], "create");
        assert_eq!(v["branch"], "feature");
        assert_eq!(v["base"], "main");
        assert_eq!(v["checked_out"], false);
        assert!(v.get("result").is_none(), "operation fields are flattened");
        // Round-trips through the typed enum as well.
        let parsed: ManagementReport = serde_json::from_value(v).unwrap();
        assert_eq!(parsed.operation, "create");
    }

    #[test]
    fn management_text_for_each_operation_mentions_the_branch() {
        use crate::git::branch::management::{
            checkout::CheckoutReport, delete::DeleteReport, publish::PublishReport,
            rename::RenameReport, track::TrackReport,
        };
        let cases: Vec<(ManagementReport, &[&str])> = vec![
            (
                ManagementReport::new(
                    "checkout",
                    ManagementResult::Checkout(CheckoutReport {
                        branch: "dev".into(),
                        remote: None,
                        upstream: None,
                        commit: "abc".into(),
                        previous_branch: Some("main".into()),
                        previous_detached_head: false,
                        created_local_branch: false,
                    }),
                ),
                &["Switched to branch dev", "Previous branch: main"],
            ),
            (
                ManagementReport::new(
                    "rename",
                    ManagementResult::Rename(RenameReport {
                        old_name: "old".into(),
                        new_name: "new".into(),
                        commit: "abc".into(),
                        was_current: true,
                        detached_head: false,
                        upstream: Some("origin/old".into()),
                    }),
                ),
                &[
                    "Renamed branch old -> new",
                    "HEAD follows",
                    "Upstream: origin/old",
                ],
            ),
            (
                ManagementReport::new(
                    "delete",
                    ManagementResult::Delete(DeleteReport {
                        branch: "old".into(),
                        scope: "local".into(),
                        remote: None,
                        commit: "abc".into(),
                        merged: Some(true),
                        force: false,
                        upstream: None,
                    }),
                ),
                &["Will delete local branch old", "Merged into HEAD: yes"],
            ),
            (
                ManagementReport::new(
                    "track",
                    ManagementResult::Track(TrackReport {
                        branch: "dev".into(),
                        remote: "origin".into(),
                        remote_branch: "dev".into(),
                        upstream: "origin/dev".into(),
                        previous_upstream: None,
                        changed: true,
                    }),
                ),
                &["Branch dev tracks origin/dev"],
            ),
            (
                ManagementReport::new(
                    "publish",
                    ManagementResult::Publish(PublishReport {
                        branch: "dev".into(),
                        remote: "origin".into(),
                        upstream: Some("origin/dev".into()),
                        commit: "abc".into(),
                        previous_remote_commit: None,
                        remote_branch_existed: false,
                        pushed: true,
                        updated_existing: false,
                    }),
                ),
                &[
                    "Published branch dev to origin",
                    "new remote branch",
                    "Upstream: origin/dev",
                ],
            ),
        ];
        for (report, needles) in cases {
            let text = management_text(&report);
            for needle in needles {
                assert!(text.contains(needle), "`{needle}` missing in:\n{text}");
            }
        }
    }
}
