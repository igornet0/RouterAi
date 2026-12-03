//! `git.blame` — per-line authorship.

use git2::Repository;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::GitError;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitBlameOptions {
    pub path: String,
    pub start_line: Option<u64>,
    pub end_line: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitBlameLine {
    pub line: u64,
    pub content: String,
    pub hash: String,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitBlameReport {
    pub lines: Vec<GitBlameLine>,
}

pub fn git_blame(ctx: &ToolContext, options: GitBlameOptions) -> Result<GitBlameReport, GitError> {
    if options.path.is_empty() {
        return Err(GitError::InvalidArgument("path is required".into()));
    }
    match super::backend::open_backend(ctx, &options.path, super::backend::Expect::File)? {
        super::backend::Backend::Libgit2(repo) => blame_libgit2(ctx, &repo, &options),
        super::backend::Backend::Cli { toplevel } => {
            super::cli_backend::blame_cli(ctx, &toplevel, &options)
        }
    }
}

fn blame_libgit2(
    ctx: &ToolContext,
    repo: &Repository,
    options: &GitBlameOptions,
) -> Result<GitBlameReport, GitError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| GitError::NotARepository("bare repository".into()))?;
    let canon_wd = std::fs::canonicalize(workdir)?;
    let rel = root
        .strip_prefix(&canon_wd)
        .map_err(|_| GitError::InvalidArgument("path outside repository".into()))?
        .to_string_lossy()
        .replace('\\', "/");

    let content = std::fs::read_to_string(&root)?;
    let file_lines: Vec<&str> = content.lines().collect();
    let total = file_lines.len() as u64;
    let start = options.start_line.unwrap_or(1).max(1);
    let end = options.end_line.unwrap_or(total).min(total);
    if start > end {
        return Ok(GitBlameReport { lines: Vec::new() });
    }

    let blame = repo.blame_file(std::path::Path::new(&rel), None)?;
    let mut lines = Vec::new();
    for hunk in blame.iter() {
        let hs = hunk.final_start_line() as u64;
        let he = hs + hunk.lines_in_hunk() as u64 - 1;
        if he < start || hs > end {
            continue;
        }
        let (author, email, timestamp) = match hunk.final_signature() {
            Some(sig) => (
                sig.name().unwrap_or("").to_string(),
                sig.email().unwrap_or("").to_string(),
                sig.when().seconds(),
            ),
            None => (String::new(), String::new(), 0),
        };
        let hash = hunk.final_commit_id().to_string();
        let lo = hs.max(start);
        let hi = he.min(end);
        for n in lo..=hi {
            let idx = (n - 1) as usize;
            lines.push(GitBlameLine {
                line: n,
                content: file_lines.get(idx).copied().unwrap_or("").to_string(),
                hash: hash.clone(),
                author: author.clone(),
                email: email.clone(),
                timestamp,
            });
        }
    }
    Ok(GitBlameReport { lines })
}

pub fn format_text(report: &GitBlameReport) -> String {
    let mut out = String::new();
    for l in &report.lines {
        let short = &l.hash[..l.hash.len().min(8)];
        out.push_str(&format!(
            "{:>6} {short} {:<20} {}\n",
            l.line, l.author, l.content
        ));
    }
    out
}

pub fn format_json(report: &GitBlameReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
