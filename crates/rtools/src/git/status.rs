//! `git.status` — working-tree status.

use git2::Repository;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::GitError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitStatusOptions {
    pub path: String,
}

impl Default for GitStatusOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitStatusEntry {
    pub path: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitStatusReport {
    pub branch: Option<String>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub clean: bool,
    pub staged: Vec<GitStatusEntry>,
    pub unstaged: Vec<GitStatusEntry>,
    pub untracked: Vec<GitStatusEntry>,
}

pub(crate) fn ensure_repo_in_workspace(
    ctx: &ToolContext,
    repo: &Repository,
) -> Result<(), GitError> {
    let Some(wd) = repo.workdir() else {
        return Err(GitError::NotARepository("bare repository".into()));
    };
    let canon = std::fs::canonicalize(wd)?;
    if !canon.starts_with(ctx.workspace()) {
        return Err(GitError::OutsideWorkspace(
            wd.to_string_lossy().into_owned(),
        ));
    }
    Ok(())
}

pub fn git_status(
    ctx: &ToolContext,
    options: GitStatusOptions,
) -> Result<GitStatusReport, GitError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(GitError::NotADirectory(options.path.clone()));
    }
    let repo = Repository::discover(&root)
        .map_err(|_| GitError::NotARepository(options.path.clone()))?;
    ensure_repo_in_workspace(ctx, &repo)?;

    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true)
        .include_ignored(false)
        .renames_head_to_index(true);

    let statuses = repo.statuses(Some(&mut opts))?;
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    for entry in statuses.iter() {
        let path = entry.path().unwrap_or("").to_string();
        let s = entry.status();
        if s.contains(git2::Status::WT_NEW) {
            untracked.push(GitStatusEntry {
                path: path.clone(),
                status: "added".to_string(),
            });
            continue;
        }
        if s.contains(git2::Status::INDEX_NEW) {
            staged.push(GitStatusEntry {
                path: path.clone(),
                status: "added".to_string(),
            });
        }
        if s.contains(git2::Status::INDEX_MODIFIED) {
            staged.push(GitStatusEntry {
                path: path.clone(),
                status: "modified".to_string(),
            });
        }
        if s.contains(git2::Status::INDEX_DELETED) {
            staged.push(GitStatusEntry {
                path: path.clone(),
                status: "deleted".to_string(),
            });
        }
        if s.contains(git2::Status::INDEX_RENAMED) {
            staged.push(GitStatusEntry {
                path: path.clone(),
                status: "renamed".to_string(),
            });
        }
        if s.contains(git2::Status::WT_MODIFIED) {
            unstaged.push(GitStatusEntry {
                path: path.clone(),
                status: "modified".to_string(),
            });
        }
        if s.contains(git2::Status::WT_DELETED) {
            unstaged.push(GitStatusEntry {
                path: path.clone(),
                status: "deleted".to_string(),
            });
        }
        if s.contains(git2::Status::WT_RENAMED) {
            unstaged.push(GitStatusEntry {
                path: path.clone(),
                status: "renamed".to_string(),
            });
        }
    }

    let head = repo.head().ok();
    let branch = head
        .as_ref()
        .and_then(|h| h.shorthand().ok().map(|s| s.to_string()));
    let (ahead, behind) = match &head {
        Some(h) if h.is_branch() => {
            let name = h.shorthand().unwrap_or("HEAD");
            let local = repo.find_branch(name, git2::BranchType::Local).ok();
            match local.and_then(|b| b.upstream().ok()) {
                Some(up) => {
                    let l = h.target();
                    let r = up.get().target();
                    match (l, r) {
                        (Some(l), Some(r)) => match repo.graph_ahead_behind(l, r) {
                            Ok((a, b)) => (Some(a), Some(b)),
                            Err(_) => (None, None),
                        },
                        _ => (None, None),
                    }
                }
                None => (None, None),
            }
        }
        _ => (None, None),
    };

    let clean = staged.is_empty() && unstaged.is_empty() && untracked.is_empty();
    Ok(GitStatusReport {
        branch,
        ahead,
        behind,
        clean,
        staged,
        unstaged,
        untracked,
    })
}

pub fn format_text(report: &GitStatusReport) -> String {
    let mut out = String::new();
    if let Some(b) = &report.branch {
        out.push_str(&format!("branch: {b}\n"));
    }
    if let Some(a) = report.ahead {
        out.push_str(&format!("ahead: {a}\n"));
    }
    if let Some(b) = report.behind {
        out.push_str(&format!("behind: {b}\n"));
    }
    out.push_str(&format!("clean: {}\n", report.clean));
    for e in &report.staged {
        out.push_str(&format!("staged    {} {}\n", e.status, e.path));
    }
    for e in &report.unstaged {
        out.push_str(&format!("unstaged  {} {}\n", e.status, e.path));
    }
    for e in &report.untracked {
        out.push_str(&format!("untracked {} {}\n", e.status, e.path));
    }
    out
}

pub fn format_json(report: &GitStatusReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
