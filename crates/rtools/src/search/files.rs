//! `search.files` — search files by name / extension / size / mtime.

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::filters::FileFilters;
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
    /// Exclude regexes, matched against the relative path or any component
    /// (same semantics as `search text --exclude`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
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
            exclude: Vec::new(),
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
    /// Non-fatal notices (e.g. `--exclude` ignored for single-file roots).
    /// Skipped in JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn search_files(
    ctx: &ToolContext,
    options: SearchFilesOptions,
) -> Result<SearchFilesReport, SearchError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    let single = root.is_file();
    let mut warnings: Vec<String> = Vec::new();
    if single {
        if !options.exclude.is_empty() {
            warnings.push("`--exclude` is ignored when `path` is a file".into());
        }
    } else if !root.is_dir() {
        return Err(SearchError::NotADirectory(options.path.clone()));
    }

    let filters: Option<FileFilters> = if single || options.exclude.is_empty() {
        None
    } else {
        Some(
            FileFilters::new(&options.exclude, &[])
                .map_err(|e| SearchError::InvalidArgument(format!("exclude filters: {e}")))?,
        )
    };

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

    let mut files: Vec<SearchFileHit> = Vec::new();
    let limit = options.max_results;

    let mut check_and_push = |path: &std::path::Path| -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let rel = rel_path(ctx, path);
        if routerai_security::is_secret_relative(std::path::Path::new(&rel))
            || path
                .strip_prefix(ctx.workspace())
                .map(routerai_security::is_secret_relative)
                .unwrap_or(false)
        {
            return false;
        }
        if let Some(filters) = &filters {
            if filters.is_excluded_path(std::path::Path::new(&rel)) {
                return false;
            }
        }
        if let Some(gs) = &name_glob {
            if !gs.is_match(name) {
                return false;
            }
        }
        if let Some(want_ext) = &ext_lower {
            let got_ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase());
            if got_ext.as_deref() != Some(want_ext.as_str()) {
                return false;
            }
        }
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(_) => return false,
        };
        let size = meta.len();
        if let Some(min) = options.min_size {
            if size < min {
                return false;
            }
        }
        if let Some(max) = options.max_size {
            if size > max {
                return false;
            }
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);

        if let Some(after) = options.modified_after_ms {
            if mtime_ms.is_none_or(|m| m < after) {
                return false;
            }
        }
        if let Some(before) = options.modified_before_ms {
            if mtime_ms.is_none_or(|m| m > before) {
                return false;
            }
        }
        files.push(SearchFileHit {
            path: rel,
            size,
            mtime_ms,
        });
        limit > 0 && files.len() as u64 >= limit
    };

    if single {
        check_and_push(&root);
    } else {
        let mut walker = WalkBuilder::new(&root);
        walker
            .threads(1)
            .hidden(!options.include_hidden)
            .git_ignore(options.respect_gitignore)
            .git_global(options.respect_gitignore)
            .git_exclude(options.respect_gitignore);

        'outer: for entry in walker.build().filter_map(Result::ok) {
            let path = entry.path();
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            if check_and_push(path) {
                break 'outer;
            }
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
        warnings,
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
