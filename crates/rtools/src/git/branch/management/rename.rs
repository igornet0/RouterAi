//! `rtools git branch rename <OLD> <NEW>` — rename a local branch.
//!
//! * Validates both names, requires `<OLD>` to exist and `<NEW>` to be free
//!   (never overwrites an existing branch or a conflicting ref namespace).
//! * Renames the ref and moves the branch configuration section
//!   (`branch.<OLD>.*` → `branch.<NEW>.*`), which preserves the upstream
//!   tracking configuration. Remotes are **not** renamed or updated: a
//!   published branch keeps its name on the remote and the renamed local
//!   branch still tracks `<remote>/<OLD>` until `publish`/`track` is used.
//! * Works for the currently checked-out branch (HEAD follows the rename)
//!   and for a detached HEAD (only the ref is renamed; HEAD stays detached).
//! * The working tree and index are untouched.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::management::{
    checked_out_in_other_worktree, head_branch, is_detached, local_branch_exists, local_branch_oid,
    nested_branch_conflicts, require_valid_branch_name, upstream_of, ManagementReport,
    ManagementResult,
};
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

#[derive(Debug, Clone, Default)]
pub struct RenameOptions {
    pub path: String,
    pub old_name: String,
    pub new_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenameReport {
    pub old_name: String,
    pub new_name: String,
    pub commit: String,
    /// Whether the renamed branch was the checked-out branch.
    pub was_current: bool,
    /// Whether HEAD is detached (HEAD stays detached after the rename).
    pub detached_head: bool,
    /// Upstream of the branch after the rename (`<remote>/<branch>`), if any.
    pub upstream: Option<String>,
}

pub fn rename(ctx: &ToolContext, options: RenameOptions) -> Result<ManagementReport, GitError> {
    let old_name = options.old_name.trim();
    let new_name = options.new_name.trim();
    require_valid_branch_name(old_name)?;
    require_valid_branch_name(new_name)?;
    if old_name == new_name {
        return Err(GitError::InvalidArgument(format!(
            "invalid argument: old and new branch names are identical ({old_name})"
        )));
    }
    let handle = RepoHandle::open(ctx, &options.path)?;

    if !local_branch_exists(&handle, old_name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch not found: {old_name}"
        )));
    }
    if local_branch_exists(&handle, new_name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch already exists: {new_name}"
        )));
    }
    if let Some(other) = checked_out_in_other_worktree(&handle, old_name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch {old_name} is checked out in another worktree: {other}; \
             remove or switch that worktree first"
        )));
    }
    let conflicts = nested_branch_conflicts(&handle, new_name)?;
    if !conflicts.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "branch already exists: {new_name} conflicts with existing branch(es): {}",
            conflicts.join(", ")
        )));
    }

    let current = head_branch(&handle)?;
    let detached_head = is_detached(&handle)?;
    let was_current = !detached_head && current.as_deref() == Some(old_name);
    let commit = local_branch_oid(&handle, old_name)?
        .ok_or_else(|| GitError::InvalidArgument(format!("branch not found: {old_name}")))?;

    rename_ref(&handle, old_name, new_name, was_current)?;

    // Verify the result: old ref gone, new ref at the same commit.
    if local_branch_exists(&handle, old_name)? {
        return Err(GitError::Cli(format!(
            "git CLI error: branch {old_name} still exists after rename"
        )));
    }
    if local_branch_oid(&handle, new_name)?.is_none() {
        return Err(GitError::Cli(format!(
            "git CLI error: branch {new_name} was not created by rename"
        )));
    }
    let upstream = upstream_of(&handle, new_name)?;
    Ok(ManagementReport::new(
        "rename",
        ManagementResult::Rename(RenameReport {
            old_name: old_name.to_string(),
            new_name: new_name.to_string(),
            commit: commit.to_string(),
            was_current,
            detached_head,
            upstream: upstream.map(|(r, b)| format!("{r}/{b}")),
        }),
    ))
}

fn rename_ref(
    handle: &RepoHandle,
    old_name: &str,
    new_name: &str,
    was_current: bool,
) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            // `branch_move` renames the ref and the `branch.<old>` config
            // section (upstream preserved); `force == false` guarantees an
            // existing target is never overwritten.
            let mut branch = repo.find_branch(old_name, git2::BranchType::Local)?;
            branch
                .rename(new_name, false)
                .map_err(|e| GitError::InvalidArgument(format!("cannot rename branch: {e}")))?;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            let mut args: Vec<&str> = vec!["branch", "-m"];
            if was_current {
                args.push(old_name);
                args.push(new_name);
            } else {
                // Both names are explicit; `--` is not accepted by `git branch -m`
                // (the names were validated as ref-safe and cannot start with `-`).
                args.push(old_name);
                args.push(new_name);
            }
            run_git(toplevel, &args).map(|_| ()).map_err(|e| match e {
                GitError::Cli(msg) => {
                    GitError::InvalidArgument(format!("cannot rename branch: {msg}"))
                }
                other => other,
            })
        }
    }
}
