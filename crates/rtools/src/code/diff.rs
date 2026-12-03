//! `code.diff` — unified diff between two text files via `similar`.
//!
//! P2 MVP: file-based only. Git-based (`base`/`head` as revisions) is P5.

use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::CodeError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CodeDiffOptions {
    pub path: String,
    pub base: Option<String>,
    pub head: Option<String>,
    pub unified_context: u64,
    pub max_bytes: u64,
}

impl Default for CodeDiffOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            base: None,
            head: None,
            unified_context: 3,
            max_bytes: 2 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffStatus {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffFileEntry {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    pub status: DiffStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeDiffReport {
    pub patch: String,
    pub truncated: bool,
    pub files: Vec<DiffFileEntry>,
}

pub fn code_diff(ctx: &ToolContext, options: CodeDiffOptions) -> Result<CodeDiffReport, CodeError> {
    let base_path = options.base.clone().or_else(|| {
        if options.head.is_some() {
            Some(options.path.clone())
        } else {
            None
        }
    });
    let head_path = options.head.clone().or_else(|| {
        if options.base.is_some() {
            Some(options.path.clone())
        } else {
            None
        }
    });

    let (Some(base_p), Some(head_p)) = (base_path, head_path) else {
        return Err(CodeError::InvalidArgument(
            "code.diff requires (base and head) or (path plus one of base/head)".into(),
        ));
    };

    let base_abs = WorkspaceSecurity::resolve_existing(ctx, &base_p)?;
    let head_abs = WorkspaceSecurity::resolve_existing(ctx, &head_p)?;

    let base_content = std::fs::read_to_string(&base_abs).map_err(|e| map_read_err(&base_p, e))?;
    let head_content = std::fs::read_to_string(&head_abs).map_err(|e| map_read_err(&head_p, e))?;

    if base_content == head_content {
        return Ok(CodeDiffReport {
            patch: String::new(),
            truncated: false,
            files: Vec::new(),
        });
    }

    let status = if base_content.is_empty() {
        DiffStatus::Added
    } else if head_content.is_empty() {
        DiffStatus::Deleted
    } else {
        DiffStatus::Modified
    };

    let diff = TextDiff::from_lines(&base_content, &head_content);
    let mut additions = 0u64;
    let mut deletions = 0u64;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => additions += 1,
            ChangeTag::Delete => deletions += 1,
            ChangeTag::Equal => {}
        }
    }

    let full_patch = diff
        .unified_diff()
        .context_radius(options.unified_context as usize)
        .to_string();

    let (patch, truncated) = if options.max_bytes > 0 && full_patch.len() as u64 > options.max_bytes
    {
        (
            truncate_at_boundary(&full_patch, options.max_bytes as usize),
            true,
        )
    } else {
        (full_patch, false)
    };

    Ok(CodeDiffReport {
        patch,
        truncated,
        files: vec![DiffFileEntry {
            path: head_p,
            additions,
            deletions,
            status,
        }],
    })
}

pub fn format_text(report: &CodeDiffReport) -> String {
    let mut out = report.patch.clone();
    if report.truncated {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("(truncated)\n");
    }
    out
}

pub fn format_json(report: &CodeDiffReport, pretty: bool) -> Result<String, CodeError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}

fn map_read_err(rel: &str, e: std::io::Error) -> CodeError {
    match e.kind() {
        std::io::ErrorKind::NotFound => CodeError::NotFound(rel.to_string()),
        std::io::ErrorKind::PermissionDenied => CodeError::PermissionDenied(rel.to_string()),
        _ => CodeError::Io(e),
    }
}

fn truncate_at_boundary(s: &str, max: usize) -> String {
    let mut end = max.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}
