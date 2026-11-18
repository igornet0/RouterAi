//! `git.log` — commit history.

use git2::Repository;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::GitError;
use super::status::ensure_repo_in_workspace;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitLogOptions {
    pub path: String,
    pub limit: u64,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub author: Option<String>,
    pub message_pattern: Option<String>,
}

impl Default for GitLogOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            limit: 50,
            since: None,
            until: None,
            author: None,
            message_pattern: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitLogCommit {
    pub hash: String,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
    pub message: String,
    pub parents: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitLogReport {
    pub commits: Vec<GitLogCommit>,
    pub count: u64,
}

pub fn git_log(ctx: &ToolContext, options: GitLogOptions) -> Result<GitLogReport, GitError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(GitError::NotADirectory(options.path.clone()));
    }
    let repo = Repository::discover(&root)
        .map_err(|_| GitError::NotARepository(options.path.clone()))?;
    ensure_repo_in_workspace(ctx, &repo)?;

    let pattern: Option<Regex> = match options.message_pattern.as_deref() {
        Some(p) if !p.is_empty() => Some(Regex::new(p)?),
        _ => None,
    };
    let author_needle = options.author.as_ref().map(|s| s.to_lowercase());

    let mut walk = repo.revwalk()?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
    if walk.push_head().is_err() {
        return Ok(GitLogReport {
            commits: Vec::new(),
            count: 0,
        });
    }

    let limit = options.limit;
    let mut commits = Vec::new();
    for oid in walk {
        if limit > 0 && commits.len() as u64 >= limit {
            break;
        }
        let oid = match oid {
            Ok(o) => o,
            Err(_) => continue,
        };
        let commit = match repo.find_commit(oid) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let sig = commit.author();
        let author_name = sig.name().unwrap_or("").to_string();
        let author_email = sig.email().unwrap_or("").to_string();
        let timestamp = sig.when().seconds();
        if let Some(since) = options.since {
            if timestamp < since {
                continue;
            }
        }
        if let Some(until) = options.until {
            if timestamp > until {
                continue;
            }
        }
        if let Some(needle) = &author_needle {
            if !author_name.to_lowercase().contains(needle)
                && !author_email.to_lowercase().contains(needle)
            {
                continue;
            }
        }
        let message = commit.message().unwrap_or("").to_string();
        if let Some(re) = &pattern {
            if !re.is_match(&message) {
                continue;
            }
        }
        let parents: Vec<String> = commit.parent_ids().map(|id| id.to_string()).collect();
        commits.push(GitLogCommit {
            hash: oid.to_string(),
            author: author_name,
            email: author_email,
            timestamp,
            message,
            parents,
        });
    }
    let count = commits.len() as u64;
    Ok(GitLogReport { commits, count })
}

pub fn format_text(report: &GitLogReport) -> String {
    let mut out = String::new();
    for c in &report.commits {
        let short = &c.hash[..c.hash.len().min(8)];
        let first_line = c.message.lines().next().unwrap_or("");
        out.push_str(&format!("{short} {} {first_line}\n", c.author));
    }
    out
}

pub fn format_json(report: &GitLogReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
