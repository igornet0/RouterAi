//! `git.commit` — create a commit (mutating, requires `Permission::GitWrite`).

use git2::Repository;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::GitError;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitCommitOptions {
    pub path: String,
    pub message: String,
    pub files: Vec<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCommitReport {
    pub hash: Option<String>,
    pub message: String,
    pub files_committed: Vec<String>,
    pub timestamp: i64,
    pub dry_run: bool,
}

pub fn git_commit(
    ctx: &ToolContext,
    options: GitCommitOptions,
) -> Result<GitCommitReport, GitError> {
    let trimmed = options.message.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidArgument("message is required".into()));
    }
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    match super::backend::open_backend(ctx, &path, super::backend::Expect::Dir)? {
        super::backend::Backend::Libgit2(repo) => commit_libgit2(ctx, &repo, &options),
        super::backend::Backend::Cli { toplevel } => {
            super::cli_backend::commit_cli(ctx, &toplevel, &options)
        }
    }
}

fn commit_libgit2(
    ctx: &ToolContext,
    repo: &Repository,
    options: &GitCommitOptions,
) -> Result<GitCommitReport, GitError> {
    let trimmed = options.message.trim();
    let sig = repo.signature().map_err(|e| {
        GitError::InvalidArgument(format!("git user.name/user.email not configured: {e}"))
    })?;

    let mut index = repo.index()?;
    let canon_wd = std::fs::canonicalize(
        repo.workdir()
            .ok_or_else(|| GitError::NotARepository("bare repository".into()))?,
    )?;

    if !options.files.is_empty() {
        for file in &options.files {
            let abs = WorkspaceSecurity::resolve_existing(ctx, file)?;
            let rel = abs
                .strip_prefix(&canon_wd)
                .map_err(|_| GitError::InvalidArgument(format!("file outside repository: {file}")))?
                .to_string_lossy()
                .replace('\\', "/");
            if index.get_path(std::path::Path::new(&rel), 0).is_none() {
                return Err(GitError::InvalidArgument(format!(
                    "file not staged: {file}"
                )));
            }
        }
    }

    let files_committed: Vec<String> = if options.files.is_empty() {
        let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        let diff = repo.diff_tree_to_index(head_tree.as_ref(), Some(&index), None)?;
        let mut acc: Vec<String> = Vec::new();
        diff.foreach(
            &mut |delta, _progress| {
                if let Some(p) = delta.new_file().path().or_else(|| delta.old_file().path()) {
                    acc.push(p.to_string_lossy().replace('\\', "/"));
                }
                true
            },
            None,
            None,
            None,
        )?;
        acc
    } else {
        options.files.clone()
    };

    let timestamp = sig.when().seconds();

    if options.dry_run {
        return Ok(GitCommitReport {
            hash: None,
            message: trimmed.to_string(),
            files_committed,
            timestamp,
            dry_run: true,
        });
    }

    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let parents: Vec<git2::Commit> = match repo.head() {
        Ok(h) => vec![h.peel_to_commit()?],
        Err(_) => vec![],
    };
    let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
    let oid = repo.commit(Some("HEAD"), &sig, &sig, trimmed, &tree, &parent_refs)?;

    Ok(GitCommitReport {
        hash: Some(oid.to_string()),
        message: trimmed.to_string(),
        files_committed,
        timestamp,
        dry_run: false,
    })
}

pub fn format_text(report: &GitCommitReport) -> String {
    if report.dry_run {
        format!(
            "(dry-run) would commit {} file(s): {}\n",
            report.files_committed.len(),
            report.message
        )
    } else {
        let hash = report.hash.as_deref().unwrap_or("");
        let short = if hash.len() > 8 { &hash[..8] } else { hash };
        format!("{short} {}\n", report.message)
    }
}

pub fn format_json(report: &GitCommitReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
