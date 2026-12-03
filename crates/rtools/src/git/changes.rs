//! `git.changes` — aggregated working-tree change report for AI commit-message generation.
//!
//! Combines `git.status` and `git.diff` into a single snapshot:
//! branch info, per-file change entries (staged & unstaged), plus unified
//! patches (index vs HEAD and workdir vs index) with byte-budget truncation.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;

use super::diff::{git_diff, GitDiffOptions};
use super::error::GitError;
use super::status::{git_status, GitStatusOptions};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitChangesOptions {
    /// Repository path (defaults to `.`).
    pub path: String,
    /// Byte budget for each patch (staged and unstaged independently).
    pub max_bytes: u64,
    /// If true, skip patch bodies and only return the file list.
    pub summary_only: bool,
}

impl Default for GitChangesOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            max_bytes: 2 * 1024 * 1024,
            summary_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitChangeFile {
    /// Repository-relative path.
    pub path: String,
    /// `A` added, `M` modified, `D` deleted, `R` renamed, `?` other.
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    /// `true` when the entry is part of the index (staged).
    pub staged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitChangesReport {
    pub branch: Option<String>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    /// True when there are no staged, unstaged or untracked entries.
    pub clean: bool,
    /// All changed files (staged + unstaged, plus untracked as `?`).
    pub files: Vec<GitChangeFile>,
    /// Paths that are staged (index != HEAD).
    pub staged_paths: Vec<String>,
    /// Paths modified but not staged.
    pub unstaged_paths: Vec<String>,
    /// Paths not tracked by git.
    pub untracked_paths: Vec<String>,
    /// Unified diff of index vs HEAD (what `git commit` would include).
    pub staged_patch: String,
    /// Unified diff of workdir vs index (unstaged changes).
    pub unstaged_patch: String,
    /// True if either patch was truncated by `max_bytes`.
    pub truncated: bool,
}

pub fn git_changes(
    ctx: &ToolContext,
    options: GitChangesOptions,
) -> Result<GitChangesReport, GitError> {
    let status = git_status(
        ctx,
        GitStatusOptions {
            path: options.path.clone(),
        },
    )?;

    let mut files: Vec<GitChangeFile> = Vec::new();
    let mut staged_paths: Vec<String> = Vec::new();
    let mut unstaged_paths: Vec<String> = Vec::new();
    let mut untracked_paths: Vec<String> = Vec::new();

    for e in &status.staged {
        staged_paths.push(e.path.clone());
    }
    for e in &status.unstaged {
        unstaged_paths.push(e.path.clone());
    }
    for e in &status.untracked {
        untracked_paths.push(e.path.clone());
    }

    // Seed the file list from the status report so it is complete even
    // when `summary_only=true` skips diff computation. Additions/deletions
    // are filled in below from the diff reports when available.
    for e in &status.staged {
        files.push(GitChangeFile {
            path: e.path.clone(),
            status: short_status(&e.status),
            additions: 0,
            deletions: 0,
            staged: true,
        });
    }
    for e in &status.unstaged {
        if files.iter().any(|x| x.path == e.path && x.staged) {
            continue;
        }
        files.push(GitChangeFile {
            path: e.path.clone(),
            status: short_status(&e.status),
            additions: 0,
            deletions: 0,
            staged: false,
        });
    }
    for p in &untracked_paths {
        if files.iter().any(|x| &x.path == p) {
            continue;
        }
        files.push(GitChangeFile {
            path: p.clone(),
            status: "A".to_string(),
            additions: 0,
            deletions: 0,
            staged: false,
        });
    }

    let mut truncated = false;

    // Staged patch (index vs HEAD).
    let staged_report = if options.summary_only {
        None
    } else {
        Some(git_diff(
            ctx,
            GitDiffOptions {
                path: options.path.clone(),
                staged: true,
                max_bytes: options.max_bytes,
                ..GitDiffOptions::default()
            },
        )?)
    };

    // Unstaged patch (workdir vs index).
    let unstaged_report = if options.summary_only {
        None
    } else {
        Some(git_diff(
            ctx,
            GitDiffOptions {
                path: options.path.clone(),
                staged: false,
                max_bytes: options.max_bytes,
                ..GitDiffOptions::default()
            },
        )?)
    };

    if let Some(r) = &staged_report {
        truncated |= r.truncated;
        for f in &r.files {
            if let Some(slot) = files.iter_mut().find(|x| x.path == f.path && x.staged) {
                slot.status = f.status.clone();
                slot.additions = f.additions;
                slot.deletions = f.deletions;
            }
        }
    }
    if let Some(r) = &unstaged_report {
        truncated |= r.truncated;
        for f in &r.files {
            // Skip files already reported as staged to avoid duplicates in
            // the unified list; the patches still show both views.
            if files.iter().any(|x| x.path == f.path && x.staged) {
                continue;
            }
            if let Some(slot) = files.iter_mut().find(|x| x.path == f.path && !x.staged) {
                slot.status = f.status.clone();
                slot.additions = f.additions;
                slot.deletions = f.deletions;
            }
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(GitChangesReport {
        branch: status.branch,
        ahead: status.ahead,
        behind: status.behind,
        clean: status.clean,
        files,
        staged_paths,
        unstaged_paths,
        untracked_paths,
        staged_patch: staged_report.map(|r| r.patch).unwrap_or_default(),
        unstaged_patch: unstaged_report.map(|r| r.patch).unwrap_or_default(),
        truncated,
    })
}

fn short_status(s: &str) -> String {
    match s {
        "added" => "A".to_string(),
        "modified" => "M".to_string(),
        "deleted" => "D".to_string(),
        "renamed" => "R".to_string(),
        other if other.is_empty() => "?".to_string(),
        other if other.len() == 1 => other.to_ascii_uppercase(),
        _ => "?".to_string(),
    }
}

pub fn format_text(report: &GitChangesReport) -> String {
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
    out.push_str(&format!("files: {}\n", report.files.len()));
    for f in &report.files {
        let stage = if f.staged { "staged" } else { "workdir" };
        out.push_str(&format!(
            "  {stage:<8} {} {} +{} -{}\n",
            f.status, f.path, f.additions, f.deletions
        ));
    }
    if !report.staged_patch.is_empty() {
        out.push_str("\n--- staged patch ---\n");
        out.push_str(&report.staged_patch);
        if !report.staged_patch.ends_with('\n') {
            out.push('\n');
        }
    }
    if !report.unstaged_patch.is_empty() {
        out.push_str("\n--- unstaged patch ---\n");
        out.push_str(&report.unstaged_patch);
        if !report.unstaged_patch.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub fn format_json(report: &GitChangesReport, pretty: bool) -> Result<String, GitError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
