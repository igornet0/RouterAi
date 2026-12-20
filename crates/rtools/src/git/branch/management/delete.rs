//! `rtools git branch delete <NAME>` — delete a local or remote branch.
//!
//! * The currently checked-out branch is never deleted.
//! * By default only a fully merged branch is deleted: `<NAME>` must be an
//!   ancestor of the current `HEAD` commit. `--force` is required to delete an
//!   unmerged branch (a separate, explicit decision).
//! * `--remote <REMOTE>` deletes the branch on the remote with
//!   `git push <remote> --delete refs/heads/<name>` (the local branch is left
//!   untouched, its remote-tracking ref is removed). Without `--remote`,
//!   even though `branch.<name>.remote` may be configured, only the local
//!   branch is deleted.
//! * Confirmation: interactive TTY runs prompt (type `yes`); non-TTY runs
//!   require `--yes` (otherwise nothing is changed and the command fails with
//!   `confirmation required`). `--force` asks for a second, separate
//!   confirmation.
//! * Deleting a branch never touches `.github/branch.toml`,
//!   `.rtools/branch.toml` or the files of any other branch.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::management::{
    checked_out_in_other_worktree, head_branch, head_commit_exists, is_ancestor, is_detached,
    local_branch_exists, local_branch_oid, parse_oid, remote_branch_oid, require_remote,
    require_valid_branch_name, run_git_net, upstream_of, CommitOid, ManagementReport,
    ManagementResult,
};
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

#[derive(Debug, Clone, Default)]
pub struct DeleteOptions {
    pub path: String,
    pub name: String,
    /// Delete the branch on the given remote instead of locally.
    pub remote: Option<String>,
    /// Allow deleting a local branch that is not fully merged into HEAD.
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteReport {
    pub branch: String,
    /// `local` or `remote`.
    pub scope: String,
    /// Remote name when `scope == "remote"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// Commit the deleted branch pointed to.
    pub commit: String,
    /// Whether the local branch was fully merged into HEAD (`None` for a
    /// remote deletion, where the merge check is not applicable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged: Option<bool>,
    /// Whether `--force` was used.
    pub force: bool,
    /// Upstream configured for the branch, if any (local scope only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
}

/// Read-only precondition check: returns the report describing what would be
/// deleted, or an error. The CLI uses it to print the summary before asking
/// for confirmation so nothing is refused after the prompt.
pub fn check_delete(
    ctx: &ToolContext,
    options: &DeleteOptions,
) -> Result<ManagementReport, GitError> {
    let name = options.name.trim();
    require_valid_branch_name(name)?;
    let handle = RepoHandle::open(ctx, &options.path)?;

    if let Some(remote) = options.remote.as_deref() {
        require_remote(&handle, remote)?;
        let remote_oid = remote_branch_oid(&handle.toplevel, remote, name)?.ok_or_else(|| {
            GitError::InvalidArgument(format!("remote branch not found: {remote}/{name}"))
        })?;
        return Ok(ManagementReport::new(
            "delete",
            ManagementResult::Delete(DeleteReport {
                branch: name.to_string(),
                scope: "remote".to_string(),
                remote: Some(remote.to_string()),
                commit: remote_oid.to_string(),
                merged: None,
                force: options.force,
                upstream: None,
            }),
        ));
    }

    // Local deletion preconditions.
    if !local_branch_exists(&handle, name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch not found: {name}"
        )));
    }
    let current = head_branch(&handle)?;
    let detached = is_detached(&handle)?;
    if !detached && current.as_deref() == Some(name) {
        return Err(GitError::InvalidArgument(format!(
            "current branch: cannot delete the currently checked-out branch {name}; switch to another branch first"
        )));
    }
    if let Some(other) = checked_out_in_other_worktree(&handle, name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch {name} is checked out in another worktree: {other}; \
             remove or switch that worktree first"
        )));
    }
    let branch_oid = local_branch_oid(&handle, name)?
        .ok_or_else(|| GitError::InvalidArgument(format!("branch not found: {name}")))?;
    let merged = match head_oid(&handle)? {
        Some(head_oid) => is_ancestor(&handle, &branch_oid, &head_oid)?,
        None => false,
    };
    if !merged && !options.force {
        return Err(GitError::InvalidArgument(format!(
            "branch is not fully merged: {name}; merge it or pass --force to delete it anyway"
        )));
    }
    let upstream = upstream_of(&handle, name)?;
    Ok(ManagementReport::new(
        "delete",
        ManagementResult::Delete(DeleteReport {
            branch: name.to_string(),
            scope: "local".to_string(),
            remote: None,
            commit: branch_oid.to_string(),
            merged: Some(merged),
            force: options.force,
            upstream: upstream.map(|(r, b)| format!("{r}/{b}")),
        }),
    ))
}

/// Perform the deletion after preconditions were validated (and, in the CLI,
/// confirmed).
pub fn delete(ctx: &ToolContext, options: DeleteOptions) -> Result<ManagementReport, GitError> {
    let report = check_delete(ctx, &options)?;
    let handle = RepoHandle::open(ctx, &options.path)?;
    let ManagementResult::Delete(d) = &report.result else {
        return Err(GitError::Cli(
            "internal error: unexpected delete report".into(),
        ));
    };
    if let Some(remote) = options.remote.as_deref() {
        let refspec = format!("refs/heads/{}", d.branch);
        // Never `--force`: the push only asks the remote to delete this one ref.
        run_git_net(&handle.toplevel, &["push", remote, "--delete", &refspec])?;
        // Remove the stale local remote-tracking ref, if present.
        let _ = remove_remote_tracking(&handle, remote, &d.branch);
    } else {
        delete_local_ref(&handle, &d.branch)?;
    }
    Ok(report)
}

fn head_oid(handle: &RepoHandle) -> Result<Option<CommitOid>, GitError> {
    if !head_commit_exists(handle)? {
        return Ok(None);
    }
    match &handle.backend {
        Backend::Libgit2(repo) => Ok(Some(CommitOid::from_git2(
            repo.head()?.peel_to_commit()?.id(),
        ))),
        Backend::Cli { toplevel } => {
            let out = run_git(toplevel, &["rev-parse", "--verify", "HEAD"])?;
            Ok(parse_oid(&String::from_utf8_lossy(&out)))
        }
    }
}

/// Delete the local ref. The merge check against HEAD already happened in
/// `check_delete` (libgit2's `Branch::delete` and `git branch -d` apply their
/// own upstream-based check that would wrongly refuse a branch that is merged
/// into HEAD but tracks an unrelated remote), so the ref is deleted directly.
fn delete_local_ref(handle: &RepoHandle, name: &str) -> Result<(), GitError> {
    let full = format!("refs/heads/{name}");
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let mut r = repo.find_reference(&full)?;
            r.delete()?;
            Ok(())
        }
        Backend::Cli { toplevel } => run_git(toplevel, &["update-ref", "-d", &full])
            .map(|_| ())
            .map_err(|e| match e {
                GitError::Cli(msg) => GitError::Cli(format!("git CLI error: {msg}")),
                other => other,
            }),
    }
}

fn remove_remote_tracking(handle: &RepoHandle, remote: &str, branch: &str) -> Result<(), GitError> {
    let full = format!("refs/remotes/{remote}/{branch}");
    match &handle.backend {
        Backend::Libgit2(repo) => {
            if let Ok(mut r) = repo.find_reference(&full) {
                let _ = r.delete();
            }
            Ok(())
        }
        Backend::Cli { toplevel } => run_git(toplevel, &["update-ref", "-d", &full]).map(|_| ()),
    }
}
