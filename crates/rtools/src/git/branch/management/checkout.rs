//! `rtools git branch checkout <NAME>` — switch the working tree to a branch.
//!
//! * `<NAME>` is a local branch (`dev`) or an explicit remote-tracking spec
//!   (`origin/dev`). A remote spec requires the local remote-tracking ref
//!   `refs/remotes/<remote>/<branch>` (i.e. the remote was fetched) and checks
//!   out a local branch of the same name that tracks it. If a local branch
//!   with that name already exists it is switched to instead (tracking is
//!   left untouched) only when it points at the same commit as the
//!   remote-tracking ref; otherwise the operation is refused so no history is
//!   silently replaced.
//! * The working tree must be clean and no merge/rebase/cherry-pick/revert may
//!   be in progress: uncommitted changes are never stashed, discarded or
//!   overwritten (no forced checkout).
//! * The branch must not be checked out in another linked worktree.
//! * A detached HEAD or an unborn HEAD can be switched away from normally.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::management::{
    checked_out_in_other_worktree, ensure_clean_worktree, ensure_no_operation_in_progress,
    head_branch, head_commit_exists, is_ancestor, is_detached, local_branch_exists,
    local_branch_oid, parse_oid, parse_remote_branch, require_valid_branch_name, upstream_of,
    CommitOid, ManagementReport, ManagementResult,
};
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

#[derive(Debug, Clone, Default)]
pub struct CheckoutOptions {
    pub path: String,
    /// Local branch name or `<remote>/<branch>`.
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutReport {
    pub branch: String,
    /// Remote whose tracking branch was checked out, if any.
    pub remote: Option<String>,
    /// Upstream configured for the branch after the switch (`<remote>/<branch>`).
    pub upstream: Option<String>,
    pub commit: String,
    /// Branch that was checked out before the switch (`None` for detached HEAD).
    pub previous_branch: Option<String>,
    /// Whether HEAD was detached before the switch.
    pub previous_detached_head: bool,
    /// Whether a new local branch was created from a remote-tracking branch.
    pub created_local_branch: bool,
}

pub fn checkout(ctx: &ToolContext, options: CheckoutOptions) -> Result<ManagementReport, GitError> {
    let spec = options.name.trim();
    let handle = RepoHandle::open(ctx, &options.path)?;

    // Decide what the spec names: an explicit `<remote>/<branch>` spec is
    // recognised when the first component names a configured remote (or the
    // local remote-tracking ref exists); otherwise it is a local branch.
    let (target_local, remote_source) = resolve_target(&handle, spec)?;

    // Preconditions that apply to every checkout.
    ensure_no_operation_in_progress(&handle)?;
    ensure_clean_worktree(&handle)?;

    let previous_branch = head_branch(&handle)?;
    let previous_detached_head = is_detached(&handle)?;

    if let Some(remote) = &remote_source {
        // Remote-tracking checkout (`origin/dev`).
        let remote_name = &remote.remote;
        let remote_branch = &remote.branch;
        let remote_oid = &remote.oid;
        if local_branch_exists(&handle, &target_local)? {
            let local_oid = local_branch_oid(&handle, &target_local)?.ok_or_else(|| {
                GitError::InvalidArgument(format!("branch not found: {target_local}"))
            })?;
            if is_ancestor(&handle, remote_oid, &local_oid)? {
                // Local branch already contains the remote-tracking commit
                // (equal or ahead): a plain switch is safe and keeps history.
                switch_existing(&handle, &target_local, &local_oid, &previous_branch)?;
            } else {
                return Err(GitError::InvalidArgument(format!(
                    "branch already exists: local branch {target_local} differs from {}/{}; \
                     switch to it by name or delete/rename it first",
                    remote_name, remote_branch
                )));
            }
            let upstream = upstream_of(&handle, &target_local)?;
            let commit = local_branch_oid(&handle, &target_local)?.ok_or_else(|| {
                GitError::InvalidArgument(format!("branch not found: {target_local}"))
            })?;
            return Ok(ManagementReport::new(
                "checkout",
                ManagementResult::Checkout(CheckoutReport {
                    branch: target_local,
                    remote: Some(format!("{remote_name}/{remote_branch}")),
                    upstream: upstream.map(|(r, b)| format!("{r}/{b}")),
                    commit: commit.to_string(),
                    previous_branch,
                    previous_detached_head,
                    created_local_branch: false,
                }),
            ));
        }
        // Create a local branch at the remote-tracking commit with the
        // upstream configured, then switch to it. Validate the ref name can be
        // stored before creating anything.
        let conflicts =
            crate::git::branch::management::nested_branch_conflicts(&handle, &target_local)?;
        if !conflicts.is_empty() {
            return Err(GitError::InvalidArgument(format!(
                "branch already exists: {target_local} conflicts with existing branch(es): {}",
                conflicts.join(", ")
            )));
        }
        create_tracking_branch(
            &handle,
            &target_local,
            remote_name,
            remote_branch,
            remote_oid,
        )?;
        if let Err(e) = switch_existing(&handle, &target_local, remote_oid, &previous_branch) {
            let _ = force_delete_local_ref(&handle, &target_local);
            return Err(e);
        }
        let upstream = upstream_of(&handle, &target_local)?;
        return Ok(ManagementReport::new(
            "checkout",
            ManagementResult::Checkout(CheckoutReport {
                branch: target_local,
                remote: Some(format!("{remote_name}/{remote_branch}")),
                upstream: upstream.map(|(r, b)| format!("{r}/{b}")),
                commit: remote_oid.to_string(),
                previous_branch,
                previous_detached_head,
                created_local_branch: true,
            }),
        ));
    }

    // Local branch checkout.
    let oid = local_branch_oid(&handle, &target_local)?.ok_or_else(|| {
        if handle_unborn(&handle).unwrap_or(false) {
            GitError::InvalidArgument(format!(
                "unborn head: branch {target_local} has no commits yet"
            ))
        } else {
            GitError::InvalidArgument(format!("branch not found: {target_local}"))
        }
    })?;
    if let Some(other) = checked_out_in_other_worktree(&handle, &target_local)? {
        return Err(GitError::InvalidArgument(format!(
            "branch {target_local} is already checked out in another worktree: {other}"
        )));
    }
    if previous_branch.as_deref() == Some(target_local.as_str()) && !previous_detached_head {
        return Err(GitError::InvalidArgument(format!(
            "branch {target_local} is already checked out"
        )));
    }
    switch_existing(&handle, &target_local, &oid, &previous_branch)?;
    let upstream = upstream_of(&handle, &target_local)?;
    Ok(ManagementReport::new(
        "checkout",
        ManagementResult::Checkout(CheckoutReport {
            branch: target_local,
            remote: None,
            upstream: upstream.map(|(r, b)| format!("{r}/{b}")),
            commit: oid.to_string(),
            previous_branch,
            previous_detached_head,
            created_local_branch: false,
        }),
    ))
}

/// A resolved `<remote>/<branch>` checkout spec.
struct RemoteSource {
    remote: String,
    branch: String,
    oid: CommitOid,
}

/// Resolve the checkout spec into the local branch to end up on and, for a
/// remote spec, the remote source to check out from.
fn resolve_target(
    handle: &RepoHandle,
    spec: &str,
) -> Result<(String, Option<RemoteSource>), GitError> {
    // A local branch always wins when it exists exactly under the given name.
    if local_branch_exists(handle, spec)? {
        return Ok((spec.to_string(), None));
    }
    // An explicit `<remote>/<branch>` spec.
    let remotes = crate::git::branch::management::remote_names(handle)?;
    if let Some((first, _rest)) = spec.split_once('/') {
        if remotes.iter().any(|r| r == first) {
            let (remote, branch) = parse_remote_branch(spec)?;
            crate::git::branch::management::require_remote(handle, &remote)?;
            let oid = remote_tracking_oid(handle, &remote, &branch)?.ok_or_else(|| {
                GitError::InvalidArgument(format!(
                    "remote branch not found: {remote}/{branch} (run `git fetch {remote}` first)"
                ))
            })?;
            return Ok((
                branch.clone(),
                Some(RemoteSource {
                    remote,
                    branch,
                    oid,
                }),
            ));
        }
    }
    require_valid_branch_name(spec)?;
    Err(GitError::InvalidArgument(format!(
        "branch not found: {spec}"
    )))
}

fn handle_unborn(handle: &RepoHandle) -> Result<bool, GitError> {
    Ok(!head_commit_exists(handle)? && !is_detached(handle)?)
}

fn remote_tracking_oid(
    handle: &RepoHandle,
    remote: &str,
    branch: &str,
) -> Result<Option<CommitOid>, GitError> {
    let full = format!("refs/remotes/{remote}/{branch}");
    match &handle.backend {
        Backend::Libgit2(repo) => match repo.find_reference(&full) {
            Ok(r) => Ok(r.target().map(CommitOid::from_git2)),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => match run_git(toplevel, &["rev-parse", "--verify", &full]) {
            Ok(out) => Ok(parse_oid(&String::from_utf8_lossy(&out))),
            Err(GitError::Cli(_)) => Ok(None),
            Err(e) => Err(e),
        },
    }
}

fn create_tracking_branch(
    handle: &RepoHandle,
    local: &str,
    remote: &str,
    remote_branch: &str,
    oid: &CommitOid,
) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let commit = repo.find_commit(oid.to_git2()?)?;
            let mut branch = repo.branch(local, &commit, false)?;
            branch.set_upstream(Some(&format!("{remote}/{remote_branch}")))?;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            run_git(
                toplevel,
                &[
                    "branch",
                    "--track",
                    local,
                    &format!("refs/remotes/{remote}/{remote_branch}"),
                ],
            )?;
            Ok(())
        }
    }
}

fn force_delete_local_ref(handle: &RepoHandle, name: &str) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let mut branch = repo.find_branch(name, git2::BranchType::Local)?;
            branch.delete()?;
            Ok(())
        }
        Backend::Cli { toplevel } => run_git(toplevel, &["branch", "-D", "--", name]).map(|_| ()),
    }
}

/// Check out an existing local branch. For libgit2 the tree update uses safe
/// checkout (never overwrites unrelated local files even though the tree was
/// verified clean — this is defence in depth) and `HEAD` is repointed only
/// after the working tree was updated. The CLI backend uses `git checkout`
/// without `--force`, which likewise refuses to discard local changes.
fn switch_existing(
    handle: &RepoHandle,
    name: &str,
    oid: &CommitOid,
    _previous_branch: &Option<String>,
) -> Result<(), GitError> {
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let commit = repo.find_commit(oid.to_git2()?)?;
            let mut opts = git2::build::CheckoutBuilder::new();
            opts.safe().recreate_missing(true).remove_untracked(false);
            repo.checkout_tree(commit.as_object(), Some(&mut opts))
                .map_err(|e| {
                    GitError::InvalidArgument(format!(
                        "checkout of branch {name} would conflict with the working tree: {e}"
                    ))
                })?;
            repo.set_head(&format!("refs/heads/{name}"))?;
            Ok(())
        }
        Backend::Cli { toplevel } => run_git(toplevel, &["checkout", "--quiet", name, "--"])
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
            }),
    }
}
