//! `fs.patch` — targeted text edits (replace | line_range | insert | delete).

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::FsError;
use super::write::atomic_write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PatchMode {
    #[default]
    Replace,
    LineRange,
    Insert,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum InsertPosition {
    #[default]
    Before,
    After,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FsPatchOptions {
    pub path: String,
    pub mode: PatchMode,
    // replace
    pub old_string: Option<String>,
    pub new_string: Option<String>,
    pub replace_all: bool,
    // line_range / delete
    pub start_line: Option<u64>,
    pub end_line: Option<u64>,
    pub new_content: Option<String>,
    // insert
    pub anchor: Option<String>,
    pub line: Option<u64>,
    pub position: InsertPosition,
    // sanity
    pub expected_content: Option<String>,
}

impl Default for FsPatchOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            mode: PatchMode::Replace,
            old_string: None,
            new_string: None,
            replace_all: false,
            start_line: None,
            end_line: None,
            new_content: None,
            anchor: None,
            line: None,
            position: InsertPosition::Before,
            expected_content: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsPatchReport {
    pub path: String,
    pub mode: PatchMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacements: Option<u64>,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub changed_lines: u64,
}

pub fn patch_file(ctx: &ToolContext, options: FsPatchOptions) -> Result<FsPatchReport, FsError> {
    if options.path.is_empty() {
        return Err(FsError::InvalidArgument("path is required".into()));
    }
    let resolved = WorkspaceSecurity::resolve_existing_write(ctx, &options.path)?;
    let rel = rel_path(ctx, &resolved);
    if !resolved.is_file() {
        return Err(FsError::NotAFile(rel));
    }

    let before = std::fs::read_to_string(&resolved)?;
    let bytes_before = before.len() as u64;

    if let Some(expected) = &options.expected_content {
        if &before != expected {
            return Err(FsError::InvalidArgument(
                "expected_content does not match file contents".into(),
            ));
        }
    }

    let (after, replacements, changed_lines) = match options.mode {
        PatchMode::Replace => patch_replace(&before, &options, &rel)?,
        PatchMode::LineRange => patch_line_range(&before, &options, &rel)?,
        PatchMode::Insert => patch_insert(&before, &options, &rel)?,
        PatchMode::Delete => patch_delete(&before, &options, &rel)?,
    };

    atomic_write(&resolved, after.as_bytes())?;

    Ok(FsPatchReport {
        path: rel,
        mode: options.mode,
        replacements,
        bytes_before,
        bytes_after: after.len() as u64,
        changed_lines,
    })
}

fn patch_replace(
    before: &str,
    options: &FsPatchOptions,
    rel: &str,
) -> Result<(String, Option<u64>, u64), FsError> {
    let old = options.old_string.as_deref().ok_or_else(|| {
        FsError::InvalidArgument("old_string is required for replace mode".into())
    })?;
    let new = options.new_string.as_deref().ok_or_else(|| {
        FsError::InvalidArgument("new_string is required for replace mode".into())
    })?;
    if old.is_empty() {
        return Err(FsError::InvalidArgument(
            "old_string must be non-empty".into(),
        ));
    }
    let count = before.matches(old).count() as u64;
    if count == 0 {
        return Err(FsError::InvalidArgument(format!(
            "old_string not found in {rel}"
        )));
    }
    if count > 1 && !options.replace_all {
        return Err(FsError::InvalidArgument(format!(
            "old_string matches {count} times in {rel}; set replace_all=true to replace all"
        )));
    }
    let after = if options.replace_all {
        before.replace(old, new)
    } else {
        before.replacen(old, new, 1)
    };
    let changed = after.lines().count() as i64 - before.lines().count() as i64;
    Ok((after, Some(count), changed.unsigned_abs()))
}

/// Detect the dominant line ending of a text file. Empty files and files
/// without any newline default to LF.
fn detect_eol(before: &str) -> &'static str {
    let crlf = before.matches("\r\n").count();
    if crlf == 0 {
        return "\n";
    }
    let lf = before.matches('\n').count();
    if crlf * 2 >= lf {
        "\r\n"
    } else {
        "\n"
    }
}

/// Split text into lines without their terminators (`\n` or `\r\n`), matching
/// `str::lines()` semantics for the trailing newline.
fn split_lines(text: &str) -> Vec<&str> {
    text.lines().collect()
}

/// Join `lines` with `eol`, preserving whether the original text ended with a
/// newline. An empty result stays empty (deleting every line yields "").
fn join_lines(lines: &[String], eol: &str, trailing_newline: bool) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join(eol);
    if trailing_newline {
        out.push_str(eol);
    }
    out
}

/// Split inserted/replacement content into lines (any `\n` / `\r\n` input),
/// so joining with the target file's EOL yields a consistent file.
fn split_new_content(new: &str) -> Vec<String> {
    new.lines().map(|l| l.to_string()).collect()
}

fn patch_line_range(
    before: &str,
    options: &FsPatchOptions,
    rel: &str,
) -> Result<(String, Option<u64>, u64), FsError> {
    let start = options.start_line.ok_or_else(|| {
        FsError::InvalidArgument("start_line is required for line_range mode".into())
    })?;
    let end = options.end_line.ok_or_else(|| {
        FsError::InvalidArgument("end_line is required for line_range mode".into())
    })?;
    let new = options.new_content.as_deref().ok_or_else(|| {
        FsError::InvalidArgument("new_content is required for line_range mode".into())
    })?;
    if start == 0 || end < start {
        return Err(FsError::InvalidArgument("invalid line range".into()));
    }
    let lines = split_lines(before);
    let total = lines.len() as u64;
    if start > total {
        return Err(FsError::InvalidArgument(format!(
            "start_line {start} > total {total} in {rel}"
        )));
    }
    let end = end.min(total);
    let eol = detect_eol(before);
    let mut result: Vec<String> = Vec::new();
    result.extend(lines[..(start - 1) as usize].iter().map(|s| s.to_string()));
    result.extend(split_new_content(new));
    result.extend(lines[end as usize..].iter().map(|s| s.to_string()));
    let after = join_lines(&result, eol, before.ends_with('\n'));
    Ok((after, None, end - start + 1))
}

fn patch_insert(
    before: &str,
    options: &FsPatchOptions,
    rel: &str,
) -> Result<(String, Option<u64>, u64), FsError> {
    let new = options.new_content.as_deref().ok_or_else(|| {
        FsError::InvalidArgument("new_content is required for insert mode".into())
    })?;
    let lines = split_lines(before);
    let total = lines.len();
    // BUG-02: `idx` is the insertion index in `0..=total`. Inserting *after*
    // the last line of a file (including an empty file, where line 1 is the
    // virtual end) yields `idx == total`, which must be a valid slice bound.
    let idx = if let Some(line) = options.line {
        let line = line as usize;
        if line == 0 || line > total + 1 {
            return Err(FsError::InvalidArgument(format!(
                "line {line} out of range (total {total}) in {rel}"
            )));
        }
        match options.position {
            InsertPosition::Before => line - 1,
            InsertPosition::After => line,
        }
    } else if let Some(anchor) = &options.anchor {
        let anchor_lines: Vec<&str> = anchor.lines().collect();
        if anchor_lines.is_empty() {
            return Err(FsError::InvalidArgument("anchor must be non-empty".into()));
        }
        let mut found: Option<usize> = None;
        for i in 0..=lines.len().saturating_sub(anchor_lines.len()) {
            if lines[i..i + anchor_lines.len()] == anchor_lines[..] {
                if found.is_some() {
                    return Err(FsError::InvalidArgument(format!(
                        "anchor matches multiple times in {rel}"
                    )));
                }
                found = Some(i);
            }
        }
        let i =
            found.ok_or_else(|| FsError::InvalidArgument(format!("anchor not found in {rel}")))?;
        match options.position {
            InsertPosition::Before => i,
            InsertPosition::After => i + anchor_lines.len(),
        }
    } else {
        return Err(FsError::InvalidArgument(
            "either line or anchor is required for insert mode".into(),
        ));
    };
    let idx = idx.min(total);
    let eol = detect_eol(before);
    let mut result: Vec<String> = Vec::new();
    result.extend(lines[..idx].iter().map(|s| s.to_string()));
    result.extend(split_new_content(new));
    result.extend(lines[idx..].iter().map(|s| s.to_string()));
    let after = join_lines(&result, eol, before.ends_with('\n'));
    let changed = new.lines().count() as u64;
    Ok((after, None, changed))
}

fn patch_delete(
    before: &str,
    options: &FsPatchOptions,
    rel: &str,
) -> Result<(String, Option<u64>, u64), FsError> {
    let start = options
        .start_line
        .ok_or_else(|| FsError::InvalidArgument("start_line is required for delete mode".into()))?;
    let end = options
        .end_line
        .ok_or_else(|| FsError::InvalidArgument("end_line is required for delete mode".into()))?;
    if start == 0 || end < start {
        return Err(FsError::InvalidArgument("invalid line range".into()));
    }
    let lines = split_lines(before);
    let total = lines.len() as u64;
    if start > total {
        return Err(FsError::InvalidArgument(format!(
            "start_line {start} > total {total} in {rel}"
        )));
    }
    let end = end.min(total);
    let eol = detect_eol(before);
    let mut result: Vec<String> = Vec::new();
    result.extend(lines[..(start - 1) as usize].iter().map(|s| s.to_string()));
    result.extend(lines[end as usize..].iter().map(|s| s.to_string()));
    let after = join_lines(&result, eol, before.ends_with('\n'));
    Ok((after, None, end - start + 1))
}

fn rel_path(ctx: &ToolContext, abs: &std::path::Path) -> String {
    abs.strip_prefix(ctx.workspace())
        .map(|p| {
            if p.as_os_str().is_empty() {
                ".".to_string()
            } else {
                p.to_string_lossy().replace('\\', "/")
            }
        })
        .unwrap_or_else(|_| abs.to_string_lossy().replace('\\', "/"))
}
