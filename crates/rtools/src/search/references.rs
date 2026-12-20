//! `search.references` — regex MVP references for a symbol.

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::filters::{configure_walker, FileFilters};
use crate::security::WorkspaceSecurity;

use super::error::SearchError;
use super::references_ast;

/// True when `s` looks like a single Rust identifier — the only shape the
/// AST-based reference classifier can safely target. Paths (`a::b`), member
/// expressions (`a.b`), and wildcards (`_`) fall back to the regex classifier.
fn is_rust_ident(s: &str) -> bool {
    if s.is_empty() || s == "_" {
        return false;
    }
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchReferencesOptions {
    pub symbol: String,
    pub path: String,
    pub include: Vec<String>,
    /// Exclude regexes, matched against the relative path or any component.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// When `true`, matches inside string literals are kept on the regex
    /// fallback path. The AST path is naturally string-free regardless.
    pub include_strings: bool,
    pub max_results: u64,
}

impl Default for SearchReferencesOptions {
    fn default() -> Self {
        Self {
            symbol: String::new(),
            path: ".".to_string(),
            include: Vec::new(),
            exclude: Vec::new(),
            include_strings: false,
            max_results: 1000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reference {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub kind: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchReferencesReport {
    pub references: Vec<Reference>,
    pub count: u64,
    pub truncated: bool,
    pub method: String,
    /// Non-fatal notices (e.g. `--include` ignored for single-file roots).
    /// Skipped in JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Heuristic: returns true if `byte_pos` falls inside a single- or
/// double-quoted string literal (basic escape handling). Used to skip
/// false-positive matches such as `foo` inside `'./foo'`.
fn is_inside_string(line: &str, byte_pos: usize) -> bool {
    let bytes = line.as_bytes();
    let end = byte_pos.min(bytes.len());
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;
    while i < end {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
        } else if in_double {
            if b == b'"' {
                in_double = false;
            }
        } else if b == b'\'' {
            in_single = true;
        } else if b == b'"' {
            in_double = true;
        }
        i += 1;
    }
    in_single || in_double
}

/// Returns the identifier-like word immediately preceding `pos` (with
/// trailing whitespace trimmed). Empty when `pos` is at a non-word boundary.
fn word_before(line: &str, pos: usize) -> &str {
    let prefix = &line[..pos];
    let trimmed = prefix.trim_end();
    let start = trimmed
        .char_indices()
        .rev()
        .find(|&(_, c)| !c.is_alphanumeric() && c != '_')
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    &trimmed[start..]
}

fn is_declaration_prefix(line: &str, match_start: usize) -> bool {
    matches!(
        word_before(line, match_start),
        "fn" | "def"
            | "function"
            | "class"
            | "struct"
            | "enum"
            | "trait"
            | "type"
            | "interface"
            | "const"
            | "let"
            | "var"
            | "mod"
    )
}

fn classify(line: &str, call_re: &Regex, match_start: usize) -> &'static str {
    let t = line.trim_start();
    if t.starts_with("use ") {
        return "use";
    }
    if t.starts_with("import ") {
        return "import";
    }
    if t.starts_with("impl ") || t.starts_with("impl<") {
        return "impl";
    }
    if is_declaration_prefix(line, match_start) {
        return "other";
    }
    if let Some(m) = call_re.find(line) {
        if m.start() == match_start {
            return "call";
        }
    }
    "other"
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

pub fn search_references(
    ctx: &ToolContext,
    options: SearchReferencesOptions,
) -> Result<SearchReferencesReport, SearchError> {
    if options.symbol.trim().is_empty() {
        return Err(SearchError::InvalidArgument("symbol is required".into()));
    }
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
    let word_re = Regex::new(&format!(r"\b{}\b", regex::escape(&options.symbol)))?;
    let call_re = Regex::new(&format!(r"\b{}\s*\(", regex::escape(&options.symbol)))?;

    let mut references: Vec<Reference> = Vec::new();
    let limit = options.max_results;
    let mut truncated = false;
    let mut used_ast = false;
    let symbol_is_ident = is_rust_ident(&options.symbol);
    let symbol_owned = options.symbol.clone();
    let include_strings = options.include_strings;

    let mut scan_file = |path: &std::path::Path| -> bool {
        let rel = rel_path(ctx, path);
        let Ok(content) = std::fs::read_to_string(path) else {
            return false;
        };

        // P9b: AST for identifier symbols in `.rs` files. Falls back to
        // regex for non-Rust files, non-identifier symbols, and parse errors.
        if symbol_is_ident && path.extension().and_then(|e| e.to_str()) == Some("rs") {
            if let Ok(ast_refs) =
                references_ast::extract_rust_references(&content, &rel, &symbol_owned)
            {
                used_ast = true;
                for r in ast_refs {
                    if limit > 0 && references.len() as u64 >= limit {
                        truncated = true;
                        return true;
                    }
                    references.push(r);
                }
                return false;
            }
        }

        for (i, line) in content.lines().enumerate() {
            for m in word_re.find_iter(line) {
                if !include_strings && is_inside_string(line, m.start()) {
                    continue;
                }
                if limit > 0 && references.len() as u64 >= limit {
                    truncated = true;
                    return true;
                }
                let kind = classify(line, &call_re, m.start());
                references.push(Reference {
                    path: rel.clone(),
                    line: i as u64 + 1,
                    column: m.start() as u64 + 1,
                    kind: kind.to_string(),
                    content: line.to_string(),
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

    let count = references.len() as u64;
    let method = if used_ast { "ast" } else { "regex" };
    Ok(SearchReferencesReport {
        references,
        count,
        truncated,
        method: method.to_string(),
        warnings,
    })
}

pub fn format_text(report: &SearchReferencesReport) -> String {
    let mut out = String::new();
    for r in &report.references {
        out.push_str(&format!(
            "{}:{}:{}:{}:{}\n",
            r.path, r.line, r.column, r.kind, r.content
        ));
    }
    if report.truncated {
        out.push_str("(truncated)\n");
    }
    out
}

pub fn format_json(report: &SearchReferencesReport, pretty: bool) -> Result<String, SearchError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
