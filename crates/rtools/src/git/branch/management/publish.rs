//! `rtools git branch publish <NAME>` — push a local branch to a remote.
//!
//! * The local branch must exist; the remote defaults to `origin` and must
//!   be configured (`--remote <REMOTE>` selects another one).
//! * The remote is contacted with `git ls-remote` to check reachability,
//!   authentication and whether the branch already exists there.
//! * An existing remote branch is only fast-forwarded: the remote commit must
//!   be an ancestor of the local commit. If the local branch is behind the
//!   remote branch or the histories diverged, the push is refused (nothing is
//!   pushed, no merge/rebase is run) and the user is told to `git pull`
//!   (fast-forward or merge) or use Git directly.
//! * `git push` is always run without `--force`/`--force-with-lease`; the
//!   remote branch is never overwritten without explicit permission, and this
//!   command has no option to force-push.
//! * `-u` (set upstream) is passed by default and configures
//!   `branch.<name>.remote`/`.merge`; `--no-set-upstream` omits it and leaves
//!   the upstream as configured. The report always includes the effective
//!   upstream.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::branch::management::{
    is_ancestor, local_branch_exists, local_branch_oid, remote_branch_oid, require_remote,
    require_valid_branch_name, run_git_net, upstream_of, CommitOid, ManagementReport,
    ManagementResult,
};
use crate::git::branch::RepoHandle;
use crate::git::error::GitError;

#[derive(Debug, Clone, Default)]
pub struct PublishOptions {
    pub path: String,
    pub name: String,
    /// Remote to push to (default `origin`).
    pub remote: String,
    /// Pass `-u` to configure the upstream (normal `git push -u origin
    /// <branch>`), so the branch tracks the published remote branch after the
    /// push. Disabled by `--no-set-upstream`.
    pub set_upstream: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishReport {
    pub branch: String,
    pub remote: String,
    /// Upstream configured after the push (`<remote>/<branch>`), if any.
    pub upstream: Option<String>,
    pub commit: String,
    /// Remote commit before the push, if the remote branch already existed.
    pub previous_remote_commit: Option<String>,
    /// Whether the remote branch already existed before the push.
    pub remote_branch_existed: bool,
    /// Whether a push was performed (always `true` on success).
    pub pushed: bool,
    /// Whether the push updated an existing remote branch (fast-forward).
    pub updated_existing: bool,
}

pub fn publish(ctx: &ToolContext, options: PublishOptions) -> Result<ManagementReport, GitError> {
    let name = options.name.trim();
    require_valid_branch_name(name)?;
    let remote = options.remote.trim();
    let handle = RepoHandle::open(ctx, &options.path)?;

    if !local_branch_exists(&handle, name)? {
        return Err(GitError::InvalidArgument(format!(
            "branch not found: {name}"
        )));
    }
    require_remote(&handle, remote)?;
    let local_oid = local_branch_oid(&handle, name)?
        .ok_or_else(|| GitError::InvalidArgument(format!("branch not found: {name}")))?;

    // Query the remote (network, read-only): checks reachability/auth and
    // whether the branch already exists there.
    let remote_oid = remote_branch_oid(&handle.toplevel, remote, name)?;
    if let Some(remote_oid) = &remote_oid {
        if *remote_oid != local_oid {
            // A remote commit that was never fetched is not in the local
            // object database, so ancestry cannot be computed: it is
            // necessarily not reachable from the local branch, i.e. the local
            // branch is missing remote history (behind or diverged).
            let detail = if !handle_has_commit(&handle, remote_oid)? {
                Some(
                    "the remote branch contains commits that are not in the local repository (fetch it first)",
                )
            } else if is_ancestor(&handle, remote_oid, &local_oid)? {
                // Existing remote tip is an ancestor of the local tip: a
                // plain fast-forward push is safe.
                None
            } else if is_ancestor(&handle, &local_oid, remote_oid)? {
                Some("the local branch is behind the remote branch")
            } else {
                Some("the local and remote branches have diverged")
            };
            if let Some(detail) = detail {
                return Err(GitError::InvalidArgument(format!(
                    "remote branch diverged: {remote}/{name} ({detail}); \
                     fast-forward/merge the remote branch locally before publishing (nothing was pushed)"
                )));
            }
        }
    }

    let refspec = format!("refs/heads/{name}:refs/heads/{name}");
    // Global git options must precede the subcommand: `-c` goes before `push`.
    // `--force` is never passed (plain push only); `push.followTags=false`
    // keeps unrelated tags from being pushed.
    let mut full: Vec<&str> = vec!["-c", "push.followTags=false", "push"];
    if options.set_upstream {
        full.push("-u");
    }
    full.push(remote);
    full.push(&refspec);
    // The explicit `<src>:<dst>` refspec guarantees only this branch is pushed;
    // the remote is then re-read to verify it points at the validated commit.
    run_git_net(&handle.toplevel, &full)?;

    // Verify the remote now points at the pushed commit.
    let after_oid = remote_branch_oid(&handle.toplevel, remote, name)?;
    if after_oid.as_ref() != Some(&local_oid) {
        return Err(GitError::Cli(format!(
            "git CLI error: remote {remote}/{name} did not update to {local_oid} after push (got {after_oid:?})"
        )));
    }

    let upstream = upstream_of(&handle, name)?;
    Ok(ManagementReport::new(
        "publish",
        ManagementResult::Publish(PublishReport {
            branch: name.to_string(),
            remote: remote.to_string(),
            upstream: upstream.map(|(r, b)| format!("{r}/{b}")),
            commit: local_oid.to_string(),
            previous_remote_commit: remote_oid.as_ref().map(|o| o.to_string()),
            remote_branch_existed: remote_oid.is_some(),
            pushed: true,
            updated_existing: remote_oid.is_some(),
        }),
    ))
}

/// Whether the local object database contains `oid` (always true for
/// libgit2 commits; false for a remote commit that was never fetched).
fn handle_has_commit(handle: &RepoHandle, oid: &CommitOid) -> Result<bool, GitError> {
    match &handle.backend {
        crate::git::backend::Backend::Libgit2(repo) => Ok(repo.find_commit(oid.to_git2()?).is_ok()),
        crate::git::backend::Backend::Cli { toplevel } => {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(toplevel)
                .args(["cat-file", "-e", &format!("{oid}^{{commit}}")])
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(std::process::Stdio::null())
                .output()?;
            Ok(out.status.success())
        }
    }
}
