//! `search.symbols` — regex MVP symbol extraction across common languages.

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::filters::{configure_walker, FileFilters};
use crate::security::WorkspaceSecurity;

use super::error::SearchError;
use super::symbols_ast;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchSymbolsOptions {
    pub path: String,
    pub include: Vec<String>,
    /// Exclude regexes, matched against the relative path or any component.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    pub kind: Option<String>,
    pub name_pattern: Option<String>,
    /// Exact full-name filter (positional `SYMBOL` on the CLI).
    /// Ignored when `name_pattern` is set. `None` or empty = no filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    pub max_symbols: u64,
}

impl Default for SearchSymbolsOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            include: super::defaults::DEFAULT_INCLUDE_SYMBOLS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            exclude: Vec::new(),
            kind: None,
            name_pattern: None,
            symbol: None,
            max_symbols: 10_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Symbol {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSymbolsReport {
    pub symbols: Vec<Symbol>,
    pub truncated: bool,
    pub method: String,
    /// Non-fatal notices (e.g. `--include` ignored for single-file roots).
    /// Skipped in JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

enum VisibilityStyle {
    Rust,
    JsTs,
    Python,
}

fn detect_visibility(style: &VisibilityStyle, line: &str) -> Option<String> {
    let t = line.trim_start();
    match style {
        VisibilityStyle::Rust => {
            if t.starts_with("pub ") || t.starts_with("pub(") {
                Some("public".to_string())
            } else {
                None
            }
        }
        VisibilityStyle::JsTs => {
            if t.starts_with("export ") || t.starts_with("export default ") {
                Some("public".to_string())
            } else {
                None
            }
        }
        VisibilityStyle::Python => None,
    }
}

fn rust_patterns() -> Result<Vec<(Regex, &'static str)>, SearchError> {
    Ok(vec![
        (
            Regex::new(
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)",
            )?,
            "fn",
        ),
        (
            Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)")?,
            "struct",
        ),
        (
            Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?enum\s+([A-Za-z_][A-Za-z0-9_]*)")?,
            "enum",
        ),
        (
            Regex::new(
                r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?trait\s+([A-Za-z_][A-Za-z0-9_]*)",
            )?,
            "trait",
        ),
        (
            Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?type\s+([A-Za-z_][A-Za-z0-9_]*)")?,
            "type",
        ),
        (
            Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?const\s+([A-Za-z_][A-Za-z0-9_]*)")?,
            "const",
        ),
        (
            Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)")?,
            "mod",
        ),
        (
            Regex::new(
                r"^\s*(?:unsafe\s+)?impl(?:<[^>]*>)?\s+(?:[^{]*?\bfor\s+)?([A-Za-z_][A-Za-z0-9_]*)",
            )?,
            "impl",
        ),
    ])
}

fn python_patterns() -> Result<Vec<(Regex, &'static str)>, SearchError> {
    Ok(vec![
        (Regex::new(r"^\s*def\s+([A-Za-z_][A-Za-z0-9_]*)")?, "def"),
        (
            Regex::new(r"^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)")?,
            "class",
        ),
    ])
}

fn js_patterns() -> Result<Vec<(Regex, &'static str)>, SearchError> {
    Ok(vec![
        (
            Regex::new(
                r"^\s*(?:export\s+(?:default\s+)?)?(?:async\s+)?function\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            )?,
            "function",
        ),
        (
            Regex::new(
                r"^\s*(?:export\s+(?:default\s+)?)?(?:abstract\s+)?class\s+([A-Za-z_$][A-Za-z0-9_$]*)",
            )?,
            "class",
        ),
        (
            Regex::new(r"^\s*(?:export\s+)?interface\s+([A-Za-z_$][A-Za-z0-9_$]*)")?,
            "interface",
        ),
        (
            Regex::new(r"^\s*(?:export\s+)?type\s+([A-Za-z_$][A-Za-z0-9_$]*)")?,
            "type",
        ),
        (
            Regex::new(r"^\s*(?:export\s+)?const\s+([A-Za-z_$][A-Za-z0-9_$]*)")?,
            "const",
        ),
        (
            Regex::new(r"^\s*(?:export\s+)?let\s+([A-Za-z_$][A-Za-z0-9_$]*)")?,
            "var",
        ),
        (
            Regex::new(r"^\s*(?:export\s+)?var\s+([A-Za-z_$][A-Za-z0-9_$]*)")?,
            "var",
        ),
    ])
}

fn extract_symbol(
    line: &str,
    patterns: &[(Regex, &'static str)],
    style: &VisibilityStyle,
) -> Option<(String, String, Option<String>)> {
    for (re, kind) in patterns {
        if let Some(caps) = re.captures(line) {
            if let Some(m) = caps.get(1) {
                return Some((
                    m.as_str().to_string(),
                    (*kind).to_string(),
                    detect_visibility(style, line),
                ));
            }
        }
    }
    None
}

fn compile_includes(patterns: &[String]) -> Result<Option<GlobSet>, SearchError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(Glob::new(p).map_err(|e| SearchError::InvalidArgument(format!("glob: {e}")))?);
    }
    Ok(Some(b.build().map_err(|e| {
        SearchError::InvalidArgument(format!("glob: {e}"))
    })?))
}

fn path_included(gs: &Option<GlobSet>, rel: &str, name: &str) -> bool {
    let Some(gs) = gs else {
        return true;
    };
    gs.is_match(rel) || gs.is_match(name)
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

pub fn search_symbols(
    ctx: &ToolContext,
    options: SearchSymbolsOptions,
) -> Result<SearchSymbolsReport, SearchError> {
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

    let includes = compile_includes(&options.include)?;
    let exclude_filters: Option<FileFilters> = if single || options.exclude.is_empty() {
        None
    } else {
        Some(
            FileFilters::new(&options.exclude, &[])
                .map_err(|e| SearchError::InvalidArgument(format!("exclude filters: {e}")))?,
        )
    };
    // A1: `--name-pattern` wins; fall back to the positional `symbol`
    // as an exact full-name match. Empty strings mean "no filter".
    let name_filter: Option<Regex> = match options.name_pattern.as_deref() {
        Some(p) if !p.is_empty() => Some(Regex::new(p)?),
        _ => match options.symbol.as_deref() {
            Some(s) if !s.is_empty() => Some(Regex::new(&format!("^{}$", regex::escape(s)))?),
            _ => None,
        },
    };
    let kind_filter: Option<String> = options
        .kind
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let rust_pats = rust_patterns()?;
    let py_pats = python_patterns()?;
    let js_pats = js_patterns()?;

    let mut symbols: Vec<Symbol> = Vec::new();
    let limit = options.max_symbols;
    let mut truncated = false;
    let mut used_ast = false;

    let mut scan_file = |path: &std::path::Path| -> bool {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "rs" | "py" | "js" | "ts" | "tsx") {
            return false;
        }
        let rel = rel_path(ctx, path);
        let Ok(content) = std::fs::read_to_string(path) else {
            return false;
        };

        // P9: prefer AST for `.rs` files. Fall back to regex on parse error.
        if ext == "rs" {
            if let Ok(ast_syms) = symbols_ast::extract_rust_symbols(&content, &rel) {
                used_ast = true;
                for s in ast_syms {
                    if let Some(k) = &kind_filter {
                        if &s.kind != k {
                            continue;
                        }
                    }
                    if let Some(nf) = &name_filter {
                        if !nf.is_match(&s.name) {
                            continue;
                        }
                    }
                    if limit > 0 && symbols.len() as u64 >= limit {
                        truncated = true;
                        return true;
                    }
                    symbols.push(s);
                }
                return false;
            }
        }

        let (patterns, style) = match ext {
            "rs" => (&rust_pats, VisibilityStyle::Rust),
            "py" => (&py_pats, VisibilityStyle::Python),
            _ => (&js_pats, VisibilityStyle::JsTs),
        };
        for (i, line) in content.lines().enumerate() {
            if let Some((name, kind, vis)) = extract_symbol(line, patterns, &style) {
                if let Some(k) = &kind_filter {
                    if &kind != k {
                        continue;
                    }
                }
                if let Some(nf) = &name_filter {
                    if !nf.is_match(&name) {
                        continue;
                    }
                }
                if limit > 0 && symbols.len() as u64 >= limit {
                    truncated = true;
                    return true;
                }
                let column = line.find(&name).map(|idx| idx as u64 + 1).unwrap_or(1);
                symbols.push(Symbol {
                    path: rel.clone(),
                    line: i as u64 + 1,
                    column,
                    kind,
                    name,
                    visibility: vis,
                });
            }
        }
        false
    };

    if single {
        scan_file(&root);
    } else {
        let mut walker = WalkBuilder::new(&root);
        walker
            .threads(1)
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .require_git(false);
        if let Some(filters) = &exclude_filters {
            configure_walker(&mut walker, &root, filters);
        }

        'outer: for entry in walker.build().filter_map(Result::ok) {
            let path = entry.path();
            if !entry.file_type().is_some_and(|ft| ft.is_file()) {
                continue;
            }
            let rel = rel_path(ctx, path);
            if let Some(filters) = &exclude_filters {
                if filters.is_excluded_path_kind(std::path::Path::new(&rel), false) {
                    continue;
                }
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !path_included(&includes, &rel, name) {
                continue;
            }
            if scan_file(path) {
                break 'outer;
            }
        }
    }

    // B2: deterministic ordering — walker order is unspecified across runs.
    symbols.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.line.cmp(&b.line))
            .then(a.column.cmp(&b.column))
            .then(a.kind.cmp(&b.kind))
            .then(a.name.cmp(&b.name))
    });

    let method = if used_ast { "ast" } else { "regex" };
    Ok(SearchSymbolsReport {
        symbols,
        truncated,
        method: method.to_string(),
        warnings,
    })
}

pub fn format_text(report: &SearchSymbolsReport) -> String {
    let mut out = String::new();
    for s in &report.symbols {
        out.push_str(&format!(
            "{}:{}:{}:{} {}\n",
            s.path, s.line, s.column, s.kind, s.name
        ));
    }
    if report.truncated {
        out.push_str("(truncated)\n");
    }
    out
}

pub fn format_json(report: &SearchSymbolsReport, pretty: bool) -> Result<String, SearchError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
