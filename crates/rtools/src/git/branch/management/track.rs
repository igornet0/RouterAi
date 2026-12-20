//! `rtools git branch track <REMOTE>/<BRANCH>` — configure the upstream of a
//! local branch.
//!
//! * `<REMOTE>/<BRANCH>` names a configured remote and a branch of that
//!   remote; the local remote-tracking ref `refs/remotes/<remote>/<branch>`
//!   must exist (the remote was fetched) — the command does not merge,
//!   rebase, fetch or change the working tree or history.
//! * `--local <LOCAL>` selects the local branch to configure; the default is
//!   the currently checked-out branch (an unborn branch can be configured too,
//!   detached HEAD is refused).
//! * If the local branch already has an upstream and it differs from the
//!   requested one, `--force` is required (never silently overwrite tracking
//!   configuration).
//! * The result is verified by reading the upstream back.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::management::{
    head_branch, is_detached, local_branch_exists, parse_remote_branch, remote_tracking_exists,
    require_remote, upstream_of, ManagementReport, ManagementResult,
};
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

#[derive(Debug, Clone, Default)]
pub struct TrackOptions {
    pub path: String,
    /// `<remote>/<branch>` to track.
    pub upstream: String,
    /// Local branch to configure; defaults to the current branch.
    pub local: Option<String>,
    /// Replace an existing, different upstream.
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackReport {
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
    /// Upstream after the operation (`<remote>/<branch>`).
    pub upstream: String,
    /// Previous upstream, if any.
    pub previous_upstream: Option<String>,
    pub changed: bool,
}

pub fn track(ctx: &ToolContext, options: TrackOptions) -> Result<ManagementReport, GitError> {
    let (remote, remote_branch) = parse_remote_branch(&options.upstream)?;
    let handle = RepoHandle::open(ctx, &options.path)?;
    require_remote(&handle, &remote)?;

    let local = match options.local.as_deref() {
        Some(l) => l.trim().to_string(),
        None => {
            if is_detached(&handle)? {
                return Err(GitError::InvalidArgument(
                    "detached head: pass --local <branch> to configure tracking for a local branch"
                        .into(),
                ));
            }
            head_branch(&handle)?.ok_or_else(|| {
                GitError::InvalidArgument(
                    "unborn head: create the first commit or pass --local <branch>".into(),
                )
            })?
        }
    };
    crate::git::branch::management::require_valid_branch_name(&local)?;
    if !local_branch_exists(&handle, &local)? {
        // An unborn branch (HEAD points at it but it has no commit yet) still
        // has a ref-less name; allow configuring it only when it is HEAD.
        let unborn_current = !is_detached(&handle)?
            && !crate::git::branch::management::head_commit_exists(&handle)?
            && head_branch(&handle)?.as_deref() == Some(local.as_str());
        if !unborn_current {
            return Err(GitError::InvalidArgument(format!(
                "branch not found: {local}"
            )));
        }
    }
    if !remote_tracking_exists(&handle, &remote, &remote_branch)? {
        return Err(GitError::InvalidArgument(format!(
            "remote branch not found: {remote}/{remote_branch} (run `git fetch {remote}` first)"
        )));
    }

    let requested = (remote.clone(), remote_branch.clone());
    let previous = upstream_of(&handle, &local)?;
    if let Some(prev) = &previous {
        if prev == &requested {
            // Already tracking the requested branch: idempotent no-op.
            return Ok(ManagementReport::new(
                "track",
                ManagementResult::Track(TrackReport {
                    branch: local,
                    remote: remote.clone(),
                    remote_branch: remote_branch.clone(),
                    upstream: format!("{remote}/{remote_branch}"),
                    previous_upstream: Some(format!("{}/{}", prev.0, prev.1)),
                    changed: false,
                }),
            ));
        }
        if !options.force {
            return Err(GitError::InvalidArgument(format!(
                "branch {local} already tracks {}/{}; pass --force to change its upstream to {remote}/{remote_branch}",
                prev.0, prev.1
            )));
        }
    }

    set_upstream(&handle, &local, &remote, &remote_branch)?;

    // Verify the configured upstream by reading it back.
    let after = upstream_of(&handle, &local)?;
    match after {
        Some((r, b)) if r == remote && b == remote_branch => {}
        other => {
            return Err(GitError::Cli(format!(
                "git CLI error: failed to verify upstream of {local}: expected {remote}/{remote_branch}, got {other:?}"
            )));
        }
    }
    Ok(ManagementReport::new(
        "track",
        ManagementResult::Track(TrackReport {
            branch: local,
            upstream: format!("{remote}/{remote_branch}"),
            remote,
            remote_branch,
            previous_upstream: previous.map(|(r, b)| format!("{r}/{b}")),
            changed: true,
        }),
    ))
}

fn set_upstream(
    handle: &RepoHandle,
    local: &str,
    remote: &str,
    remote_branch: &str,
) -> Result<(), GitError> {
    let upstream_ref = format!("{remote}/{remote_branch}");
    match &handle.backend {
        Backend::Libgit2(repo) => {
            let mut branch = match repo.find_branch(local, git2::BranchType::Local) {
                Ok(b) => b,
                Err(e) if e.code() == git2::ErrorCode::NotFound => {
                    // Unborn HEAD branch: no ref yet, create it only if HEAD is
                    // unborn (validated above). Configuration alone is enough:
                    // git stores branch.<name>.remote/merge without the ref.
                    let mut cfg = repo.config()?;
                    cfg.set_str(&format!("branch.{local}.remote"), remote)?;
                    cfg.set_str(
                        &format!("branch.{local}.merge"),
                        &format!("refs/heads/{remote_branch}"),
                    )?;
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            };
            branch
                .set_upstream(Some(&upstream_ref))
                .map_err(|e| GitError::InvalidArgument(format!("cannot set upstream: {e}")))?;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            let spec = format!("--set-upstream-to={upstream_ref}");
            run_git(toplevel, &["branch", &spec, local])
                .map(|_| ())
                .map_err(|e| match e {
                    GitError::Cli(msg) => {
                        GitError::InvalidArgument(format!("cannot set upstream: {msg}"))
                    }
                    other => other,
                })
        }
    }
}
