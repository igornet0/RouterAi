//! Local branch management (`rtools git branch ...`) — Branch Manifest /
//! Branch Policy.
//!
//! This module is completely local: it works only with the git repository on
//! disk (libgit2 or the system `git` CLI for SHA-256 repositories) and never
//! uses the GitHub API. It manages the composition of files in local branches
//! according to `.rtools/branch.toml` policies.
//!
//! * `config` — parse/validate/compile `.rtools/branch.toml` policies.
//! * `manifest` — actual file composition of a branch from its git tree.
//! * `discovery` — local branch listing and policy view.
//! * `comparison` — policy/tree diff and synchronization plan.
//! * `safety` — path confinement, dirty-tree checks, backups and restore.
//! * `synchronization` — Git-aware apply of a plan and rollback.
//! * `validation` — policy and repository validation.
//! * `report` — human-readable and JSON rendering.
//! * `multi_config` — `.github/branch.toml` (multi-branch policies), legacy
//!   priority/conflicts and `import-legacy` helpers.
//! * `auto` — Branch Policy Auto Discovery: local analysis of branch trees
//!   and history, classification of files/directories, generation of the
//!   configuration, `config discover|generate|import-legacy|check|show`.
//! * `merge` — `rtools git merge <source> <target>` with target policy
//!   validation and post-merge reconciliation.
//! * `management` — real Git branch operations (`create`, `checkout`,
//!   `rename`, `delete`, `track`, `publish`): independent of the policy
//!   configuration and never touching `.github/branch.toml` /
//!   `.rtools/branch.toml`.

pub mod auto;
pub mod comparison;
pub mod config;
pub mod discovery;
pub mod legacy;
pub mod management;
pub mod manifest;
pub mod merge;
pub mod multi_config;
pub mod report;
pub mod safety;
pub mod synchronization;
pub mod validation;

pub use legacy::{
    format_json, format_text, git_branch, GitBranchEntry, GitBranchOptions, GitBranchReport,
};

use std::path::{Path, PathBuf};

use crate::context::ToolContext;
use crate::git::backend::{open_backend, Backend, Expect};
use crate::git::error::GitError;
use crate::git::status::ensure_repo_in_workspace;

/// Opened repository for branch management: the backend plus the canonical
/// work-tree root (the directory that contains `.git`).
pub struct RepoHandle {
    pub(crate) backend: Backend,
    pub toplevel: PathBuf,
}

impl RepoHandle {
    pub fn open(ctx: &ToolContext, path: &str) -> Result<Self, GitError> {
        let path = if path.is_empty() { "." } else { path };
        match open_backend(ctx, path, Expect::Dir)? {
            Backend::Libgit2(repo) => {
                ensure_repo_in_workspace(ctx, &repo)?;
                let toplevel = std::fs::canonicalize(
                    repo.workdir()
                        .ok_or_else(|| GitError::NotARepository("bare repository".into()))?,
                )?;
                if !toplevel.starts_with(ctx.workspace()) {
                    return Err(GitError::OutsideWorkspace(
                        toplevel.to_string_lossy().into_owned(),
                    ));
                }
                Ok(Self {
                    backend: Backend::Libgit2(repo),
                    toplevel,
                })
            }
            Backend::Cli { toplevel } => Ok(Self {
                backend: Backend::Cli {
                    toplevel: toplevel.clone(),
                },
                toplevel,
            }),
        }
    }

    pub fn toplevel(&self) -> &Path {
        &self.toplevel
    }

    /// Whether this handle was opened through the system `git` CLI backend
    /// (SHA-256 repositories) rather than libgit2.
    pub fn is_cli_backend(&self) -> bool {
        matches!(self.backend, Backend::Cli { .. })
    }
}

/// Template for a fresh `.rtools/branch.toml`.
pub fn default_config_template(branch: &str) -> String {
    format!(
        "[branch]\nname = \"{branch}\"\npolicy = \"managed\"\n\n[paths]\ninclude = [\n    \"src/**\",\n    \"tests/**\",\n    \"Cargo.toml\",\n    \"Cargo.lock\",\n    \"README.md\",\n    \".rtools/**\",\n]\nexclude = [\n    \"target/**\",\n    \".env\",\n    \"*.log\",\n]\n"
    )
}
