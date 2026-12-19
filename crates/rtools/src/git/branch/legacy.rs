//! `git.branch` — list branches with current marker.

use git2::{BranchType, Repository};
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;

use crate::git::error::GitError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitBranchOptions {
    pub path: String,
    pub name: Option<String>,
}

impl Default for GitBranchOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            name: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitBranchEntry {
    pub name: String,
    pub current: bool,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub is_remote: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitBranchReport {
    pub current: Option<String>,
    pub branches: Vec<GitBranchEntry>,
}

pub fn git_branch(
    ctx: &ToolContext,
    options: GitBranchOptions,
) -> Result<GitBranchReport, GitError> {
    match crate::git::backend::open_backend(ctx, &options.path, crate::git::backend::Expect::Dir)? {
        crate::git::backend::Backend::Libgit2(repo) => branch_libgit2(&repo, &options),
        crate::git::backend::Backend::Cli { toplevel } => {
            crate::git::cli_backend::branch_cli(&toplevel, &options)
        }
    }
}

fn branch_libgit2(
    repo: &Repository,
    options: &GitBranchOptions,
) -> Result<GitBranchReport, GitError> {
    let current = repo
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().ok().map(|s| s.to_string()));

    let filter = options.name.as_deref().filter(|s| !s.is_empty());
    let mut branches = Vec::new();

    for r in repo.branches(Some(BranchType::Local))? {
        let Ok((branch, _)) = r else { continue };
        let Some(name) = branch.name().ok().flatten().map(|s| s.to_string()) else {
            continue;
        };
        if let Some(f) = filter {
            if name != f {
                continue;
            }
        }
        let is_current = current.as_deref() == Some(name.as_str());
        let (ahead, behind) = match branch.upstream() {
            Ok(up) => {
                let l = branch.get().target();
                let r = up.get().target();
                match (l, r) {
                    (Some(l), Some(r)) => match repo.graph_ahead_behind(l, r) {
                        Ok((a, b)) => (Some(a), Some(b)),
                        Err(_) => (None, None),
                    },
                    _ => (None, None),
                }
            }
            Err(_) => (None, None),
        };
        branches.push(GitBranchEntry {
            name,
            current: is_current,
            ahead,
            behind,
            is_remote: false,
        });
    }

    for r in repo.branches(Some(BranchType::Remote))? {
        let Ok((branch, _)) = r else { continue };
        let Some(name) = branch.name().ok().flatten().map(|s| s.to_string()) else {
            continue;
        };
        if let Some(f) = filter {
            if name != f {
                continue;
            }
        }
        branches.push(GitBranchEntry {
            name,
            current: false,
            ahead: None,
            behind: None,
            is_remote: true,
        });
    }

    Ok(GitBranchReport { current, branches })
}

pub fn format_text(report: &GitBranchReport) -> String {
    let mut out = String::new();
    for b in &report.branches {
        let marker = if b.current { "*" } else { " " };
        let remote = if b.is_remote { " remote" } else { "" };
        let ahead = b.ahead.map(|a| format!(" +{a}")).unwrap_or_default();
        let behind = b.behind.map(|x| format!(" -{x}")).unwrap_or_default();
        out.push_str(&format!("{marker} {}{remote}{ahead}{behind}\n", b.name));
    }
    out
}

pub fn format_json(report: &GitBranchReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
