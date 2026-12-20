//! `fs.list` — list files and directories.

use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::filters::FileFilters;
use crate::filesystem::tree::report::TreeOptions;
use crate::security::WorkspaceSecurity;

use super::error::FsError;

/// Maximum entries when `max_entries == 0` is not set.
pub const DEFAULT_MAX_ENTRIES: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: EntryKind,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<i64>,
    pub is_symlink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FsListOptions {
    pub path: String,
    pub recursive: bool,
    pub max_depth: Option<u64>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub max_entries: u64,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
    pub with_metadata: bool,
}

impl Default for FsListOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            recursive: false,
            max_depth: None,
            include: Vec::new(),
            // Same defaults as `tree`.
            exclude: TreeOptions::default().excludes,
            max_entries: DEFAULT_MAX_ENTRIES,
            include_hidden: false,
            respect_gitignore: true,
            with_metadata: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsListReport {
    pub entries: Vec<FsEntry>,
    pub count: u64,
    pub truncated: bool,
    pub path: String,
}

pub fn list_files(ctx: &ToolContext, options: FsListOptions) -> Result<FsListReport, FsError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(FsError::NotADirectory(options.path.clone()));
    }
    let rel_root = rel_path(ctx, &root);

    let filters = FileFilters::new(&options.exclude, &options.include)
        .map_err(|e| FsError::InvalidArgument(format!("filters: {e}")))?;

    let mut walker = WalkBuilder::new(&root);
    walker
        .threads(1)
        .hidden(!options.include_hidden)
        .git_ignore(options.respect_gitignore)
        .git_global(options.respect_gitignore)
        .git_exclude(options.respect_gitignore);
    if !options.recursive {
        walker.max_depth(Some(1));
    } else if let Some(depth) = options.max_depth {
        // +1: root is depth 0, so max_depth=1 means direct children.
        walker.max_depth(Some(depth as usize + 1));
    }

    let mut entries: Vec<FsEntry> = Vec::new();
    let mut truncated = false;

    for entry in walker.build().filter_map(Result::ok) {
        let path = entry.path();
        if path == root {
            continue;
        }
        let rel = rel_path(ctx, path);
        let rel_p = std::path::Path::new(&rel);
        // Secret / credential files and `.git` metadata are never listed.
        if routerai_security::is_secret_relative(rel_p)
            || rel_p.components().any(|c| {
                c.as_os_str()
                    .to_str()
                    .map(|s| s.eq_ignore_ascii_case(".git"))
                    .unwrap_or(false)
            })
        {
            continue;
        }
        if filters.is_excluded_path(rel_p) {
            continue;
        }
        let ft = match entry.file_type() {
            Some(ft) => ft,
            None => continue,
        };
        if ft.is_file() && !filters.is_included_path(rel_p) {
            continue;
        }
        let (kind, size, mtime_ms, is_symlink) =
            classify(entry.path(), ft.is_symlink(), options.with_metadata);
        entries.push(FsEntry {
            path: rel,
            kind,
            size,
            mtime_ms,
            is_symlink,
        });
        if options.max_entries > 0 && entries.len() as u64 >= options.max_entries {
            truncated = true;
            break;
        }
    }

    entries.sort_by(|a, b| {
        let al = a.path.to_lowercase();
        let bl = b.path.to_lowercase();
        al.cmp(&bl).then_with(|| a.path.cmp(&b.path))
    });

    let count = entries.len() as u64;
    Ok(FsListReport {
        entries,
        count,
        truncated,
        path: rel_root,
    })
}

fn classify(
    abs: &std::path::Path,
    is_symlink: bool,
    with_metadata: bool,
) -> (EntryKind, u64, Option<i64>, bool) {
    let sym_meta = std::fs::symlink_metadata(abs).ok();
    let kind = if is_symlink {
        EntryKind::Symlink
    } else if sym_meta.as_ref().is_some_and(|m| m.is_dir()) {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    let (size, mtime_ms) = if with_metadata {
        let meta = sym_meta.as_ref();
        let size = meta.map(|m| m.len()).unwrap_or(0);
        let mtime_ms = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        (size, mtime_ms)
    } else {
        (0, None)
    };
    (kind, size, mtime_ms, is_symlink)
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
