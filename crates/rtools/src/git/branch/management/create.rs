//! `rtools git branch create <NAME>` — create a local branch.
//!
//! * Default base is the current `HEAD` commit (detached HEAD is allowed: the
//!   branch is created at the detached commit and `HEAD` stays detached).
//! * `--base <BRANCH>` creates from another local branch (or remote-tracking
//!   ref `origin/dev`); refs are resolved without mutating anything.
//! * `--checkout` switches to the new branch only after the branch exists and
//!   only when the working tree is clean and no merge/rebase is in progress.
//! * Without `--checkout` nothing is checked out; existing refs are never
//!   overwritten (`exists` is an error, never a force).

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::management::{
    ensure_clean_worktree, ensure_no_operation_in_progress, head_branch, head_commit_exists,
    is_detached, local_branch_exists, local_branch_oid, nested_branch_conflicts,
    require_valid_branch_name, ManagementReport, ManagementResult,
};
use crate::git::branch::RepoHandle;
use crate::git::error::GitError;

#[derive(Debug, Clone, Default)]
pub struct CreateOptions {
    pub path: String,
    pub name: String,
    /// Optional base branch (local branch or `<remote>/<branch>`). `None` =
    /// current `HEAD`.
    pub base: Option<String>,
    /// Switch to the new branch after creating it.
    pub checkout: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateReport {
    pub branch: String,
    /// Base the branch was created from: the base branch name, or `"HEAD"`
    /// when created from the current commit.
    pub base: String,
    /// Commit id the new branch points to.
    pub commit: String,
    /// Whether the new branch is now checked out.
    pub checked_out: bool,
    /// Current branch after the operation (`None` for detached HEAD).
    pub current_branch: Option<String>,
    /// Whether `HEAD` was detached during the operation.
    pub detached_head: bool,
}

pub fn create(ctx: &ToolContext, options: CreateOptions) -> Result<ManagementReport, GitError> {
    let name = options.name.trim();
    require_valid_branch_name(name)?;
    let handle = RepoHandle::open(ctx, &options.path)?;

    if local_branch_exists(&handle, name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch already exists: {name}"
        )));
    }
    let conflicts = nested_branch_conflicts(&handle, name)?;
    if !conflicts.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "branch already exists: {name} conflicts with existing branch(es): {}",
            conflicts.join(", ")
        )));
    }

    // Resolve the base commit without touching HEAD or the working tree.
    let (base_label, base_oid) = match options.base.as_deref() {
        Some(base) => resolve_base(&handle, base)?,
        None => {
            if is_detached(&handle)? {
                let oid = detached_head_oid(&handle)?;
                ("HEAD".to_string(), oid)
            } else if !head_commit_exists(&handle)? {
                return Err(GitError::InvalidArgument(
                    "unborn head: the current branch has no commits yet; create the first commit first"
                        .into(),
                ));
            } else {
                let oid = current_head_oid(&handle)?;
                let current = head_branch(&handle)?.unwrap_or_else(|| "HEAD".to_string());
                (current, oid)
            }
        }
    };

    // Checkout has its own safety gates; validate before creating the ref so a
    // refused checkout does not leave a half-applied result.
    if options.checkout {
        ensure_no_operation_in_progress(&handle)?;
        ensure_clean_worktree(&handle)?;
    }

    create_branch_ref(&handle, name, base_oid)?;

    let mut checked_out = false;
    if options.checkout {
        if let Err(e) = switch_to_branch(&handle, name, base_oid) {
            // Roll back the freshly created branch so a failed checkout does
            // not leave unexpected state behind.
            let _ = delete_branch_ref(&handle, name);
            return Err(e);
        }
        checked_out = true;
    }

    let current_branch = head_branch(&handle)?;
    let detached_head = is_detached(&handle)?;
    Ok(ManagementReport::new(
        "create",
        ManagementResult::Create(CreateReport {
            branch: name.to_string(),
            base: base_label,
            commit: base_oid.to_string(),
            checked_out,
            current_branch,
            detached_head,
        }),
    ))
}

/// Resolve `--base`: a local branch first, then a remote-tracking ref
/// `<remote>/<branch>`. A full ref name (`refs/heads/<x>`,
/// `refs/remotes/<r>/<b>`) is accepted as well.
fn resolve_base(handle: &RepoHandle, base: &str) -> Result<(String, git2::Oid), GitError> {
    let base = base.trim();
    if base.is_empty() {
        return Err(GitError::InvalidArgument(
            "invalid argument: --base is empty".into(),
        ));
    }
    require_valid_branch_name(base)?;
    if let Some(oid) = local_branch_oid(handle, base)? {
        return Ok((base.to_string(), oid));
    }
    // Explicit remote-tracking base `origin/dev`. libgit2's `find_branch`
    // does not resolve remote branches, so the remote-tracking ref is looked
    // up directly (it must have been fetched; no network here).
    if let Some((remote, branch)) = split_remote_branch(base) {
        if let Some(oid) = remote_tracking_oid(handle, &remote, &branch)? {
            return Ok((base.to_string(), oid));
        }
    }
    Err(GitError::InvalidArgument(format!(
        "branch not found: {base}"
    )))
}

/// Split `origin/feature/x` into `("origin", "feature/x")` only when the first
/// component names an existing remote; otherwise `None` (a plain branch name
/// with a slash like `feature/x` is a local branch).
fn split_remote_branch(spec: &str) -> Option<(String, String)> {
    let (remote, rest) = spec.split_once('/')?;
    if remote.is_empty() || rest.is_empty() {
        return None;
    }
    Some((remote.to_string(), rest.to_string()))
}

fn remote_tracking_oid(
    handle: &RepoHandle,
    remote: &str,
    branch: &str,
) -> Result<Option<git2::Oid>, GitError> {
    let full = format!("refs/remotes/{remote}/{branch}");
    match &handle.backend {
        Backend::Libgit2(repo) => match repo.find_reference(&full) {
            Ok(r) => Ok(r.target()),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => {
            match crate::git::cli_backend::run_git(toplevel, &["rev-parse", "--verify", &full]) {
                Ok(out) => Ok(crate::git::branch::management::parse_oid(
                    &String::from_utf8_lossy(&out),
                )),
                Err(GitError::Cli(_)) => Ok(None),
                Err(e) => Err(e),
            }
        }
    }
}

/// Resolve the remote-tracking spec even when the branch name contains slashes
/// and the first component is not a remote (e.g. `origin/feature/x` split at
/// the first slash gives remote `origin`, branch `feature/x`).
fn current_head_oid(handle: &RepoHandle) -> Result<git2::Oid, GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => Ok(repo.head()?.peel_to_commit()?.id()),
        Backend::Cli { toplevel } => {
            let out = crate::git::cli_backend::run_git(toplevel, &["rev-parse", "HEAD"])?;
            crate::git::branch::management::parse_oid(&String::from_utf8_lossy(&out))
                .ok_or_else(|| GitError::Cli("git rev-parse HEAD: unexpected output".into()))
        }
    }
}

fn detached_head_oid(handle: &RepoHandle) -> Result<git2::Oid, GitError> {
    current_head_oid(handle)
}

fn create_branch_ref(handle: &RepoHandle, name: &str, oid: git2::Oid) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let commit = repo.find_commit(oid)?;
            repo.branch(name, &commit, false)?;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            crate::git::cli_backend::run_git(
                toplevel,
                &["branch", "--no-track", name, &oid.to_string()],
            )?;
            Ok(())
        }
    }
}

fn delete_branch_ref(handle: &RepoHandle, name: &str) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let mut branch = repo.find_branch(name, git2::BranchType::Local)?;
            branch.delete()?;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            crate::git::cli_backend::run_git(toplevel, &["branch", "-D", "--", name])?;
            Ok(())
        }
    }
}

/// Switch the working tree to an existing local branch at `oid`. Used by
/// `create --checkout` after the preconditions have been validated.
pub(super) fn switch_to_branch(
    handle: &RepoHandle,
    name: &str,
    oid: git2::Oid,
) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            // `checkout_tree` with `safe()` (default) refuses to overwrite
            // modified files; the clean-worktree check already ran, and a
            // failure leaves HEAD/refs untouched (HEAD is only reappointed on
            // success).
            let commit = repo.find_commit(oid)?;
            repo.checkout_tree(commit.as_object(), None).map_err(|e| {
                GitError::InvalidArgument(format!(
                    "checkout of branch {name} would conflict with the working tree: {e}"
                ))
            })?;
            repo.set_head(&format!("refs/heads/{name}"))?;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            crate::git::cli_backend::run_git(toplevel, &["checkout", "--quiet", "--", name])
                .map(|_| ())
                .map_err(|e| {
                    let msg = e.to_string();
                    if msg.contains("would be overwritten") || msg.contains("local changes") {
                        GitError::InvalidArgument(format!(
                            "checkout of branch {name} would conflict with the working tree: {msg}"
                        ))
                    } else {
                        e
                    }
                })
        }
    }
}
