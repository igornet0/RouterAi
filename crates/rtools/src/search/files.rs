//! `search.files` — search files by name / extension / size / mtime.

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::SearchError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchFilesOptions {
    pub path: String,
    pub name: Option<String>,
    pub extension: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Epoch milliseconds. (RFC3339 support deferred until a `chrono`
    /// dependency is authorised.)
    pub modified_after_ms: Option<i64>,
    pub modified_before_ms: Option<i64>,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
    pub max_results: u64,
}

impl Default for SearchFilesOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            name: None,
            extension: None,
            min_size: None,
            max_size: None,
            modified_after_ms: None,
            modified_before_ms: None,
            include_hidden: false,
            respect_gitignore: true,
            max_results: 10_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchFileHit {
    pub path: String,
    pub size: u64,
    pub mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchFilesReport {
    pub files: Vec<SearchFileHit>,
    pub count: u64,
    pub truncated: bool,
}

pub fn search_files(
    ctx: &ToolContext,
    options: SearchFilesOptions,
) -> Result<SearchFilesReport, SearchError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(SearchError::NotADirectory(options.path.clone()));
    }

    let name_glob: Option<GlobSet> = match options.name.as_deref() {
        Some(pat) if !pat.is_empty() => {
            let mut b = GlobSetBuilder::new();
            b.add(Glob::new(pat).map_err(|e| SearchError::InvalidArgument(format!("glob: {e}")))?);
            Some(
                b.build()
                    .map_err(|e| SearchError::InvalidArgument(format!("glob: {e}")))?,
            )
        }
        _ => None,
    };
    let ext_lower = options.extension.as_deref().map(|e| e.to_ascii_lowercase());

    let mut walker = WalkBuilder::new(&root);
    walker
        .threads(1)
        .hidden(!options.include_hidden)
        .git_ignore(options.respect_gitignore)
        .git_global(options.respect_gitignore)
        .git_exclude(options.respect_gitignore);

    let mut files: Vec<SearchFileHit> = Vec::new();
    let limit = options.max_results;

    'outer: for entry in walker.build().filter_map(Result::ok) {
        let path = entry.path();
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(gs) = &name_glob {
            if !gs.is_match(name) {
                continue;
            }
        }
        if let Some(want_ext) = &ext_lower {
            let got_ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if got_ext.as_deref() != Some(want_ext.as_str()) {
                continue;
            }
        }
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let size = meta.len();
        if let Some(min) = options.min_size {
            if size < min {
                continue;
            }
        }
        if let Some(max) = options.max_size {
            if size > max {
                continue;
            }
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);

        if let Some(after) = options.modified_after_ms {
            if mtime_ms.is_none_or(|m| m < after) {
                continue;
            }
        }
        if let Some(before) = options.modified_before_ms {
            if mtime_ms.is_none_or(|m| m > before) {
                continue;
            }
        }
        files.push(SearchFileHit {
            path: rel_path(ctx, path),
            size,
            mtime_ms,
        });
        if limit > 0 && files.len() as u64 >= limit {
            break 'outer;
        }
    }

    files.sort_by(|a, b| {
        let al = a.path.to_lowercase();
        let bl = b.path.to_lowercase();
        al.cmp(&bl).then_with(|| a.path.cmp(&b.path))
    });
    let truncated = limit > 0 && files.len() as u64 >= limit;
    let count = files.len() as u64;
    Ok(SearchFilesReport {
        files,
        count,
        truncated,
    })
}

pub fn format_text(report: &SearchFilesReport) -> String {
    let mut out = String::new();
    for f in &report.files {
        out.push_str(&f.path);
        out.push('\n');
    }
    if report.truncated {
        out.push_str("(truncated)\n");
    }
    out
}

pub fn format_json(report: &SearchFilesReport, pretty: bool) -> Result<String, SearchError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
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
