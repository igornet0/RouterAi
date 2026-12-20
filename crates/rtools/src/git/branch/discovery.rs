//! Local branch discovery: lists branches, their manifests, current marker
//! and which branches are governed by a managed policy.

use git2::{BranchType, Repository};
use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

use super::config::{BranchConfig, BranchPolicy, BRANCH_CONFIG_PATH};
use super::manifest::{load_effective_manifest, load_manifest, BranchManifest};

/// Summary row for `rtools git branch list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchInfo {
    pub name: String,
    pub current: bool,
    pub is_remote: bool,
    pub commit: Option<String>,
    /// `managed`, `unmanaged`, or `none` when the branch has no config.
    pub policy: String,
    /// `[branch].name` from the policy, if any.
    pub policy_name: Option<String>,
    pub files: usize,
    /// `true` if the branch has a valid `.rtools/branch.toml`.
    pub has_config: bool,
    pub config_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchListReport {
    pub current: Option<String>,
    pub branches: Vec<BranchInfo>,
}

/// Discover all local (and optionally remote) branches of the repository.
pub(crate) fn list_branches(
    backend: &Backend,
    include_remote: bool,
) -> Result<BranchListReport, GitError> {
    match backend {
        Backend::Libgit2(repo) => list_libgit2(repo, include_remote),
        Backend::Cli { toplevel } => list_cli(toplevel, include_remote),
    }
}

/// List branches using the effective manifest of the checked-out branch
/// (committed tree overlaid with the index, never untracked files) so a
/// freshly staged policy edit is reflected immediately.
pub(crate) fn list_branches_effective(
    backend: &Backend,
    toplevel: &std::path::Path,
    include_remote: bool,
) -> Result<BranchListReport, GitError> {
    let mut report = list_branches(backend, include_remote)?;
    let Some(current) = report.current.clone() else {
        return Ok(report);
    };
    for b in &mut report.branches {
        if !b.is_remote && b.name == current {
            let manifest = load_effective_manifest(backend, toplevel, &current)?;
            *b = branch_info(&current, true, &manifest);
        }
    }
    Ok(report)
}

fn manifest_for_branch(
    backend: &Backend,
    toplevel: &std::path::Path,
    branch: &str,
) -> Result<BranchManifest, GitError> {
    load_effective_manifest(backend, toplevel, branch)
}

/// Open the repository that contains `workdir` (a fresh handle for the same
/// repository so callers that already hold a `git2::Repository` can pass a
/// `Backend` around).
pub(crate) fn backend_for_workdir(workdir: &std::path::Path) -> Result<Backend, GitError> {
    match Repository::discover(workdir) {
        Ok(repo) => Ok(Backend::Libgit2(repo)),
        Err(_) => Ok(Backend::Cli {
            toplevel: std::fs::canonicalize(workdir)?,
        }),
    }
}

fn list_libgit2(repo: &Repository, include_remote: bool) -> Result<BranchListReport, GitError> {
    // Own a second handle to the same repository for manifest reads.
    let backend = match repo.workdir() {
        Some(wd) => backend_for_workdir(wd)?,
        None => return Err(GitError::NotARepository("bare repository".into())),
    };
    let current = repo
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(|s| s.to_string()));

    let mut names: Vec<(String, bool)> = Vec::new();
    for r in repo.branches(Some(BranchType::Local))? {
        let Ok((branch, _)) = r else { continue };
        let Some(name) = branch.name().ok().flatten().map(|s| s.to_string()) else {
            continue;
        };
        names.push((name, false));
    }
    if include_remote {
        for r in repo.branches(Some(BranchType::Remote))? {
            let Ok((branch, _)) = r else { continue };
            let Some(name) = branch.name().ok().flatten().map(|s| s.to_string()) else {
                continue;
            };
            names.push((name, true));
        }
    }
    names.sort();

    let mut branches = Vec::with_capacity(names.len());
    for (name, is_remote) in names {
        if is_remote {
            branches.push(BranchInfo {
                name,
                current: false,
                is_remote: true,
                commit: None,
                policy: "none".into(),
                policy_name: None,
                files: 0,
                has_config: false,
                config_error: None,
            });
            continue;
        }
        let manifest = load_manifest(&backend, &name)?;
        branches.push(branch_info(
            &name,
            current.as_deref() == Some(&name),
            &manifest,
        ));
    }
    Ok(BranchListReport { current, branches })
}

fn list_cli(
    toplevel: &std::path::Path,
    include_remote: bool,
) -> Result<BranchListReport, GitError> {
    let current = {
        let out = run_git(toplevel, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_default();
        let s = String::from_utf8_lossy(&out).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    };
    let refs = if include_remote {
        vec!["refs/heads", "refs/remotes"]
    } else {
        vec!["refs/heads"]
    };
    let mut names: Vec<(String, bool)> = Vec::new();
    for ns in refs {
        let out = run_git(toplevel, &["for-each-ref", "--format=%(refname)", ns])?;
        for line in String::from_utf8_lossy(&out).lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if ns == "refs/heads" {
                if let Some(n) = line.strip_prefix("refs/heads/") {
                    names.push((n.to_string(), false));
                }
            } else if let Some(n) = line.strip_prefix("refs/remotes/") {
                names.push((n.to_string(), true));
            }
        }
    }
    names.sort();

    let backend = Backend::Cli {
        toplevel: toplevel.to_path_buf(),
    };
    let mut branches = Vec::with_capacity(names.len());
    for (name, is_remote) in names {
        if is_remote {
            branches.push(BranchInfo {
                name,
                current: false,
                is_remote: true,
                commit: None,
                policy: "none".into(),
                policy_name: None,
                files: 0,
                has_config: false,
                config_error: None,
            });
            continue;
        }
        let manifest = manifest_for_branch(&backend, toplevel, &name)?;
        branches.push(branch_info(
            &name,
            current.as_deref() == Some(&name),
            &manifest,
        ));
    }
    Ok(BranchListReport { current, branches })
}

fn branch_info(name: &str, current: bool, manifest: &BranchManifest) -> BranchInfo {
    let policy = match &manifest.config {
        Some(cfg) => cfg.branch.policy.as_str().to_string(),
        None => "none".to_string(),
    };
    BranchInfo {
        name: name.to_string(),
        current,
        is_remote: false,
        commit: manifest.commit.clone(),
        policy,
        policy_name: manifest.config.as_ref().map(|c| c.branch.name.clone()),
        files: manifest.files.len(),
        has_config: manifest.config.is_some(),
        config_error: manifest.config_error.clone(),
    }
}

/// What `view` returns for a branch: its manifest summary and policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchViewReport {
    pub branch: String,
    pub commit: Option<String>,
    pub policy: String,
    pub policy_name: Option<String>,
    pub config_path: String,
    pub config: Option<BranchConfig>,
    pub config_error: Option<String>,
    pub files: Vec<String>,
    pub allowed: Vec<String>,
    pub disallowed: Vec<String>,
}

/// View a single branch's policy and composition.
pub(crate) fn view_branch(backend: &Backend, branch: &str) -> Result<BranchViewReport, GitError> {
    let toplevel = match backend {
        Backend::Libgit2(repo) => repo.workdir().map(|w| w.to_path_buf()),
        Backend::Cli { toplevel } => Some(toplevel.clone()),
    };
    let manifest = match toplevel {
        Some(top) => manifest_for_branch(backend, &top, branch)?,
        None => load_manifest(backend, branch)?,
    };
    let files = manifest.paths();
    let mut allowed = Vec::new();
    let mut disallowed = Vec::new();
    let matcher = manifest.config.as_ref().and_then(|c| c.compile().ok());
    for f in &files {
        match &matcher {
            Some(m) if m.admits(f) => allowed.push(f.clone()),
            Some(_) => disallowed.push(f.clone()),
            None => {
                if manifest.config.is_some() {
                    // Invalid config: cannot classify; treat everything as disallowed
                    // only when the policy claims managed.
                    if manifest.policy() == Some(BranchPolicy::Managed) {
                        disallowed.push(f.clone());
                    } else {
                        allowed.push(f.clone());
                    }
                } else {
                    allowed.push(f.clone());
                }
            }
        }
    }
    Ok(BranchViewReport {
        branch: branch.to_string(),
        commit: manifest.commit.clone(),
        policy: manifest
            .config
            .as_ref()
            .map(|c| c.branch.policy.as_str().to_string())
            .unwrap_or_else(|| "none".to_string()),
        policy_name: manifest.config.as_ref().map(|c| c.branch.name.clone()),
        config_path: BRANCH_CONFIG_PATH.to_string(),
        config: manifest.config,
        config_error: manifest.config_error,
        files: files.into_iter().collect(),
        allowed,
        disallowed,
    })
}
