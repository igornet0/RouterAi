//! `fs.read` — read a file (whole / by byte range / by line range).
//!
//! Returns UTF-8 only in P1; UTF-16 (with BOM) is
//! recognised but currently rejected with `InvalidArgument` (P2 adds
//! decoding).

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::FsError;

/// Default `max_bytes` cap: 2 MiB.
pub const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, clap::ValueEnum)]
pub enum Encoding {
    #[default]
    #[serde(rename = "utf-8")]
    #[clap(name = "utf-8")]
    Utf8,
    #[serde(rename = "utf-16le")]
    #[clap(name = "utf-16le")]
    Utf16Le,
    #[serde(rename = "utf-16be")]
    #[clap(name = "utf-16be")]
    Utf16Be,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FsReadOptions {
    pub path: String,
    pub start_line: Option<u64>,
    pub end_line: Option<u64>,
    pub offset: u64,
    pub limit: u64,
    pub encoding: Encoding,
    pub max_bytes: u64,
}

impl Default for FsReadOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            start_line: None,
            end_line: None,
            offset: 0,
            limit: 0,
            encoding: Encoding::Utf8,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsReadReport {
    pub path: String,
    pub content: String,
    pub size: u64,
    pub encoding: Encoding,
    pub start_line: u64,
    pub end_line: u64,
    pub total_lines: u64,
    pub bytes_read: u64,
    pub truncated: bool,
}

pub fn read_file(ctx: &ToolContext, options: FsReadOptions) -> Result<FsReadReport, FsError> {
    if options.path.is_empty() {
        return Err(FsError::InvalidArgument("path is required".into()));
    }
    let resolved = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    let rel = rel_path(ctx, &resolved);

    let meta = std::fs::metadata(&resolved).map_err(map_meta_err(&rel))?;
    if !meta.is_file() {
        return Err(FsError::NotAFile(rel));
    }
    if options.max_bytes > 0 && meta.len() > options.max_bytes {
        return Err(FsError::TooLarge {
            path: rel,
            size: meta.len(),
            limit: options.max_bytes,
        });
    }

    let bytes = std::fs::read(&resolved).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied(rel.clone()),
        _ => FsError::Io(e),
    })?;

    // BOM detection (utf-16* rejected in P1; P2 decodes).
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Err(FsError::InvalidArgument(
            "utf-16le BOM detected; decoding is not supported yet (P2)".into(),
        ));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(FsError::InvalidArgument(
            "utf-16be BOM detected; decoding is not supported yet (P2)".into(),
        ));
    }
    if matches!(options.encoding, Encoding::Utf16Le | Encoding::Utf16Be) {
        return Err(FsError::InvalidArgument(
            "utf-16* requested but no BOM present".into(),
        ));
    }

    let text = std::str::from_utf8(&bytes)?;

    // Line-range mode.
    if options.start_line.is_some() || options.end_line.is_some() {
        return Ok(line_range_report(&rel, meta.len(), text, options));
    }

    // Byte-range mode.
    Ok(byte_range_report(&rel, meta.len(), text, options))
}

fn line_range_report(rel: &str, size: u64, text: &str, options: FsReadOptions) -> FsReadReport {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len() as u64;

    let start = options.start_line.unwrap_or(1).max(1);
    let end = match options.end_line {
        None => total,
        Some(e) if e < start && start > total => 0,
        Some(e) => e.min(total),
    };

    let (content, s_out, e_out) = if start > total || end < start {
        (String::new(), 0, 0)
    } else {
        let s = start as usize - 1;
        let e = end as usize;
        let joined = lines[s..e].join("\n");
        (joined, start, end)
    };

    let bytes_read = content.len() as u64;
    let truncated = e_out > 0 && e_out < total;
    FsReadReport {
        path: rel.to_string(),
        content,
        size,
        encoding: options.encoding,
        start_line: s_out,
        end_line: e_out,
        total_lines: total,
        bytes_read,
        truncated,
    }
}

fn byte_range_report(rel: &str, size: u64, text: &str, options: FsReadOptions) -> FsReadReport {
    let total = text.lines().count() as u64;
    let start = options.offset as usize;
    if start >= text.len() {
        return FsReadReport {
            path: rel.to_string(),
            content: String::new(),
            size,
            encoding: options.encoding,
            start_line: 0,
            end_line: 0,
            total_lines: total,
            bytes_read: 0,
            truncated: false,
        };
    }
    let end = if options.limit == 0 {
        text.len()
    } else {
        (start + options.limit as usize).min(text.len())
    };
    // Snap to a char boundary; truncation is tolerated here because we
    // did not honour max_bytes on full read, so content may be partial.
    let mut end = end;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let content = text[start..end].to_string();
    let bytes_read = content.len() as u64;
    let truncated = options.limit > 0 && (start + options.limit as usize) < text.len();
    FsReadReport {
        path: rel.to_string(),
        content,
        size,
        encoding: options.encoding,
        start_line: 0,
        end_line: 0,
        total_lines: total,
        bytes_read,
        truncated,
    }
}

fn map_meta_err(rel: &str) -> impl FnOnce(std::io::Error) -> FsError + '_ {
    move |e| match e.kind() {
        std::io::ErrorKind::NotFound => FsError::NotFound(rel.to_string()),
        std::io::ErrorKind::PermissionDenied => FsError::PermissionDenied(rel.to_string()),
        _ => FsError::Io(e),
    }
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
