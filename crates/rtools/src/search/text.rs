//! `search.text` — regex search over file contents.

use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::filters::FileFilters;
use crate::security::WorkspaceSecurity;

use super::error::SearchError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchTextOptions {
    pub pattern: String,
    pub path: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub case_insensitive: bool,
    pub max_results: u64,
    pub context_before: u64,
    pub context_after: u64,
}

impl Default for SearchTextOptions {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            path: ".".to_string(),
            include: Vec::new(),
            exclude: Vec::new(),
            case_insensitive: false,
            max_results: 1000,
            context_before: 0,
            context_after: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextMatch {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub content: String,
    pub context_before: Vec<String>,
    pub context_after: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchTextReport {
    pub matches: Vec<TextMatch>,
    pub count: u64,
    pub truncated: bool,
    /// Non-fatal notices (e.g. `--include` ignored for single-file roots).
    /// Skipped in JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub fn search_text(
    ctx: &ToolContext,
    options: SearchTextOptions,
) -> Result<SearchTextReport, SearchError> {
    if options.pattern.is_empty() {
        return Err(SearchError::InvalidArgument("pattern is required".into()));
    }
    let regex = RegexBuilder::new(&options.pattern)
        .case_insensitive(options.case_insensitive)
        .build()?;

    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    let single = root.is_file();
    let mut warnings: Vec<String> = Vec::new();
    if single {
        if !options.include.is_empty() {
            warnings.push("`--include` is ignored when `path` is a file".into());
        }
        if !options.exclude.is_empty() {
            warnings.push("`--exclude` is ignored when `path` is a file".into());
        }
    } else if !root.is_dir() {
        return Err(SearchError::NotADirectory(options.path.clone()));
    }

    let filters = if single {
        None
    } else {
        Some(
            FileFilters::new(&options.exclude, &options.include)
                .map_err(|e| SearchError::InvalidArgument(format!("filters: {e}")))?,
        )
    };

    let limit = options.max_results;
    let cb = options.context_before as usize;
    let ca = options.context_after as usize;
    let mut matches: Vec<TextMatch> = Vec::new();

    let mut scan_file = |path: &std::path::Path, rel: String| -> bool {
        let Ok(content) = std::fs::read_to_string(path) else {
            return false;
        };
        let lines: Vec<&str> = content.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if regex.is_match(line) {
                let column = regex.find(line).map(|m| m.start() as u64 + 1).unwrap_or(0);
                let cb_start = i.saturating_sub(cb);
                let cb_lines: Vec<String> =
                    lines[cb_start..i].iter().map(|s| s.to_string()).collect();
                let ca_end = (i + 1 + ca).min(lines.len());
                let ca_lines: Vec<String> =
                    lines[i + 1..ca_end].iter().map(|s| s.to_string()).collect();
                matches.push(TextMatch {
                    path: rel.clone(),
                    line: i as u64 + 1,
                    column,
                    content: line.to_string(),
                    context_before: cb_lines,
                    context_after: ca_lines,
                });
                if limit > 0 && matches.len() as u64 >= limit {
                    return true;
                }
            }
        }
        false
    };

    if single {
        let rel = rel_path(ctx, &root);
        scan_file(&root, rel);
    } else {
        let filters = filters.as_ref().expect("filters must exist in dir mode");
        let mut walker = WalkBuilder::new(&root);
        walker
            .threads(1)
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true);

        'outer: for entry in walker.build().filter_map(Result::ok) {
            let path = entry.path();
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let rel = rel_path(ctx, path);
            let rel_p = std::path::Path::new(&rel);
            if routerai_security::is_secret_relative(rel_p)
                || path
                    .strip_prefix(ctx.workspace())
                    .is_ok_and(routerai_security::is_secret_relative)
            {
                continue;
            }
            if filters.is_excluded_path(rel_p) || !filters.is_included_path(rel_p) {
                continue;
            }
            if scan_file(path, rel) {
                break 'outer;
            }
        }
    }

    let truncated = limit > 0 && matches.len() as u64 >= limit;
    let count = matches.len() as u64;
    Ok(SearchTextReport {
        matches,
        count,
        truncated,
        warnings,
    })
}

pub fn format_text(report: &SearchTextReport) -> String {
    let mut out = String::new();
    for m in &report.matches {
        out.push_str(&format!(
            "{}:{}:{}:{}\n",
            m.path, m.line, m.column, m.content
        ));
    }
    if report.truncated {
        out.push_str("(truncated)\n");
    }
    out
}

pub fn format_json(report: &SearchTextReport, pretty: bool) -> Result<String, SearchError> {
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
