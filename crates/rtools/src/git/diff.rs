//! `git.diff` — unified diff against HEAD or the index.

use git2::{DiffFormat, Patch, Repository};
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;

use super::error::GitError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitDiffOptions {
    pub path: String,
    pub staged: bool,
    pub base: Option<String>,
    pub head: Option<String>,
    pub file: Option<String>,
    pub max_bytes: u64,
}

impl Default for GitDiffOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            staged: false,
            base: None,
            head: None,
            file: None,
            max_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitDiffFile {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitDiffReport {
    pub patch: String,
    pub truncated: bool,
    pub files: Vec<GitDiffFile>,
}

pub fn git_diff(ctx: &ToolContext, options: GitDiffOptions) -> Result<GitDiffReport, GitError> {
    match super::backend::open_backend(ctx, &options.path, super::backend::Expect::Dir)? {
        super::backend::Backend::Libgit2(repo) => diff_libgit2(&repo, &options),
        super::backend::Backend::Cli { toplevel } => {
            super::cli_backend::diff_cli(&toplevel, &options)
        }
    }
}

fn diff_libgit2(repo: &Repository, options: &GitDiffOptions) -> Result<GitDiffReport, GitError> {
    let mut diff_opts = git2::DiffOptions::new();
    if let Some(file) = &options.file {
        diff_opts.pathspec(file);
    }

    let diff = if let Some(base) = &options.base {
        let base_obj = repo
            .revparse_single(base)
            .map_err(|_| GitError::InvalidArgument(format!("bad base ref: {base}")))?;
        let base_tree = base_obj
            .peel_to_tree()
            .map_err(|_| GitError::InvalidArgument(format!("base is not a tree: {base}")))?;
        if let Some(head_ref) = &options.head {
            let head_obj = repo
                .revparse_single(head_ref)
                .map_err(|_| GitError::InvalidArgument(format!("bad head ref: {head_ref}")))?;
            let head_tree = head_obj.peel_to_tree().map_err(|_| {
                GitError::InvalidArgument(format!("head is not a tree: {head_ref}"))
            })?;
            repo.diff_tree_to_tree(Some(&base_tree), Some(&head_tree), Some(&mut diff_opts))?
        } else {
            repo.diff_tree_to_workdir_with_index(Some(&base_tree), Some(&mut diff_opts))?
        }
    } else if options.staged {
        let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut diff_opts))?
    } else {
        let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut diff_opts))?
    };

    finalize(&diff, options.max_bytes)
}

fn finalize(diff: &git2::Diff<'_>, max_bytes: u64) -> Result<GitDiffReport, GitError> {
    let mut files = Vec::with_capacity(diff.deltas().len());
    for i in 0..diff.deltas().len() {
        let Some(delta) = diff.get_delta(i) else {
            continue;
        };
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let status = match delta.status() {
            git2::Delta::Added => "A",
            git2::Delta::Deleted => "D",
            git2::Delta::Modified => "M",
            git2::Delta::Renamed => "R",
            git2::Delta::Copied => "C",
            _ => "?",
        }
        .to_string();
        let (additions, deletions) = Patch::from_diff(diff, i)
            .ok()
            .flatten()
            .and_then(|p| {
                p.line_stats()
                    .ok()
                    .map(|(_ctx, add, del)| (add as u32, del as u32))
            })
            .unwrap_or((0, 0));
        files.push(GitDiffFile {
            path,
            additions,
            deletions,
            status,
        });
    }

    // BUG-07: `git2::DiffLine::origin()` uses `F` for file headers and `H`
    // for hunk headers (and a space for context), which are libgit2-internal
    // markers. A real unified diff only prefixes added/removed/context lines
    // with `+`/`-`/` ` and emits headers verbatim; otherwise `git apply` and
    // `patch` reject the output (`Fdiff --git ...`, `H@@ ...`).
    let mut patch = String::new();
    diff.print(DiffFormat::Patch, |_d, _h, line| {
        let origin = line.origin();
        if matches!(origin, '+' | '-' | ' ') {
            patch.push(origin);
        }
        if let Ok(content) = std::str::from_utf8(line.content()) {
            patch.push_str(content);
        }
        true
    })?;

    let truncated = patch.len() as u64 > max_bytes;
    if truncated {
        // Truncate on a char boundary so the string stays valid UTF-8.
        let mut end = max_bytes as usize;
        while end > 0 && !patch.is_char_boundary(end) {
            end -= 1;
        }
        patch.truncate(end);
    }

    Ok(GitDiffReport {
        patch,
        truncated,
        files,
    })
}

pub fn format_text(report: &GitDiffReport) -> String {
    report.patch.clone()
}

pub fn format_json(report: &GitDiffReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
