//! `code.analyze` — regex MVP structural analysis.

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::analyze_ast;
use super::error::CodeError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CodeAnalyzeOptions {
    pub path: String,
    pub include: Vec<String>,
    pub max_files: u64,
    pub with_complexity: bool,
}

impl Default for CodeAnalyzeOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            include: vec![
                "*.rs".to_string(),
                "*.py".to_string(),
                "*.js".to_string(),
                "*.ts".to_string(),
                "*.tsx".to_string(),
            ],
            max_files: 1000,
            with_complexity: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionInfo {
    pub name: String,
    pub line: u64,
    pub loc: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complexity: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructInfo {
    pub name: String,
    pub line: u64,
    pub public: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportInfo {
    pub path: String,
    pub line: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportInfo {
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileAnalysis {
    pub path: String,
    pub language: String,
    pub functions: Vec<FunctionInfo>,
    pub structs: Vec<StructInfo>,
    pub imports: Vec<ImportInfo>,
    pub public_exports: Vec<ExportInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeAnalyzeReport {
    pub files: Vec<FileAnalysis>,
    pub method: String,
}

fn compile_includes(patterns: &[String]) -> Result<Option<GlobSet>, CodeError> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(Glob::new(p).map_err(|e| CodeError::InvalidArgument(format!("glob: {e}")))?);
    }
    Ok(Some(b.build().map_err(|e| {
        CodeError::InvalidArgument(format!("glob: {e}"))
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

struct RustPatterns {
    fn_re: Regex,
    struct_re: Regex,
    use_re: Regex,
    pub_fn_re: Regex,
    pub_struct_re: Regex,
    branch_re: Regex,
}

fn rust_patterns() -> Result<RustPatterns, CodeError> {
    Ok(RustPatterns {
        fn_re: Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)")
            .map_err(re_err)?,
        struct_re: Regex::new(r"^\s*(?:pub(?:\([^)]*\))?\s+)?struct\s+([A-Za-z_][A-Za-z0-9_]*)")
            .map_err(re_err)?,
        use_re: Regex::new(r"^\s*(?:pub\s+)?use\s+([^;]+);")
            .map_err(re_err)?,
        pub_fn_re: Regex::new(r"^\s*pub(?:\s*\([^)]*\))?\s+(?:async\s+)?(?:unsafe\s+)?(?:const\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)")
            .map_err(re_err)?,
        pub_struct_re: Regex::new(r"^\s*pub(?:\s*\([^)]*\))?\s+struct\s+([A-Za-z_][A-Za-z0-9_]*)")
            .map_err(re_err)?,
        branch_re: Regex::new(r"\b(if|for|while|match)\b").map_err(re_err)?,
    })
}

struct PyPatterns {
    def_re: Regex,
    class_re: Regex,
    import_re: Regex,
    from_re: Regex,
    branch_re: Regex,
}

fn py_patterns() -> Result<PyPatterns, CodeError> {
    Ok(PyPatterns {
        def_re: Regex::new(r"^\s*def\s+([A-Za-z_][A-Za-z0-9_]*)").map_err(re_err)?,
        class_re: Regex::new(r"^\s*class\s+([A-Za-z_][A-Za-z0-9_]*)").map_err(re_err)?,
        import_re: Regex::new(r"^\s*import\s+(.+)").map_err(re_err)?,
        from_re: Regex::new(r"^\s*from\s+(\S+)\s+import").map_err(re_err)?,
        branch_re: Regex::new(r"\b(if|for|while)\b").map_err(re_err)?,
    })
}

struct JsPatterns {
    fn_re: Regex,
    class_re: Regex,
    import_re: Regex,
    export_re: Regex,
    branch_re: Regex,
}

fn js_patterns() -> Result<JsPatterns, CodeError> {
    Ok(JsPatterns {
        fn_re: Regex::new(r"^\s*(?:export\s+(?:default\s+)?)?(?:async\s+)?function\s+([A-Za-z_$][A-Za-z0-9_$]*)")
            .map_err(re_err)?,
        class_re: Regex::new(r"^\s*(?:export\s+(?:default\s+)?)?(?:abstract\s+)?class\s+([A-Za-z_$][A-Za-z0-9_$]*)")
            .map_err(re_err)?,
        import_re: Regex::new(r#"^\s*import\s+(?:[^'"]+from\s+)?['"]([^'"]+)['"]"#)
            .map_err(re_err)?,
        export_re: Regex::new(r"^\s*export\s+(?:default\s+)?(?:async\s+)?(fn|function|class|const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)")
            .map_err(re_err)?,
        branch_re: Regex::new(r"\b(if|for|while|switch)\b").map_err(re_err)?,
    })
}

fn re_err(e: regex::Error) -> CodeError {
    CodeError::InvalidArgument(format!("regex: {e}"))
}

fn analyze_rust(
    lines: &[&str],
    lang: &mut FileAnalysis,
    with_complexity: bool,
    pats: &RustPatterns,
) -> Result<(), CodeError> {
    let mut fn_lines: Vec<(String, u64)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let ln = i as u64 + 1;
        if let Some(c) = pats.fn_re.captures(line) {
            if let Some(m) = c.get(1) {
                fn_lines.push((m.as_str().to_string(), ln));
            }
        }
        if let Some(c) = pats.struct_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.structs.push(StructInfo {
                    name: m.as_str().to_string(),
                    line: ln,
                    public: pats.pub_struct_re.is_match(line),
                });
            }
        }
        if let Some(c) = pats.use_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.imports.push(ImportInfo {
                    path: m.as_str().trim().to_string(),
                    line: ln,
                });
            }
        }
        if let Some(c) = pats.pub_fn_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.public_exports.push(ExportInfo {
                    kind: "fn".to_string(),
                    name: m.as_str().to_string(),
                });
            }
        }
        if let Some(c) = pats.pub_struct_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.public_exports.push(ExportInfo {
                    kind: "struct".to_string(),
                    name: m.as_str().to_string(),
                });
            }
        }
    }
    for (idx, (name, start)) in fn_lines.iter().enumerate() {
        let end = if idx + 1 < fn_lines.len() {
            fn_lines[idx + 1].1
        } else {
            lines.len() as u64 + 1
        };
        let loc = end.saturating_sub(*start);
        let complexity = if with_complexity {
            let mut count = 1u64;
            for l in &lines[*start as usize..(end as usize - 1).min(lines.len())] {
                count += pats.branch_re.find_iter(l).count() as u64;
            }
            Some(count)
        } else {
            None
        };
        lang.functions.push(FunctionInfo {
            name: name.clone(),
            line: *start,
            loc,
            complexity,
        });
    }
    Ok(())
}

fn analyze_python(
    lines: &[&str],
    lang: &mut FileAnalysis,
    with_complexity: bool,
    pats: &PyPatterns,
) -> Result<(), CodeError> {
    let mut fn_lines: Vec<(String, u64)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let ln = i as u64 + 1;
        if let Some(c) = pats.def_re.captures(line) {
            if let Some(m) = c.get(1) {
                fn_lines.push((m.as_str().to_string(), ln));
            }
        }
        if let Some(c) = pats.class_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.structs.push(StructInfo {
                    name: m.as_str().to_string(),
                    line: ln,
                    public: !m.as_str().starts_with('_'),
                });
            }
        }
        if let Some(c) = pats.import_re.captures(line) {
            if let Some(m) = c.get(1) {
                for mod_name in m.as_str().split(',') {
                    lang.imports.push(ImportInfo {
                        path: mod_name.trim().to_string(),
                        line: ln,
                    });
                }
            }
        }
        if let Some(c) = pats.from_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.imports.push(ImportInfo {
                    path: m.as_str().to_string(),
                    line: ln,
                });
            }
        }
    }
    for (idx, (name, start)) in fn_lines.iter().enumerate() {
        let end = if idx + 1 < fn_lines.len() {
            fn_lines[idx + 1].1
        } else {
            lines.len() as u64 + 1
        };
        let loc = end.saturating_sub(*start);
        let complexity = if with_complexity {
            let mut count = 1u64;
            for l in &lines[*start as usize..(end as usize - 1).min(lines.len())] {
                count += pats.branch_re.find_iter(l).count() as u64;
            }
            Some(count)
        } else {
            None
        };
        lang.functions.push(FunctionInfo {
            name: name.clone(),
            line: *start,
            loc,
            complexity,
        });
    }
    Ok(())
}

fn analyze_js(
    lines: &[&str],
    lang: &mut FileAnalysis,
    with_complexity: bool,
    pats: &JsPatterns,
) -> Result<(), CodeError> {
    let mut fn_lines: Vec<(String, u64)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let ln = i as u64 + 1;
        if let Some(c) = pats.fn_re.captures(line) {
            if let Some(m) = c.get(1) {
                fn_lines.push((m.as_str().to_string(), ln));
            }
        }
        if let Some(c) = pats.class_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.structs.push(StructInfo {
                    name: m.as_str().to_string(),
                    line: ln,
                    public: line.trim_start().starts_with("export"),
                });
            }
        }
        if let Some(c) = pats.import_re.captures(line) {
            if let Some(m) = c.get(1) {
                lang.imports.push(ImportInfo {
                    path: m.as_str().to_string(),
                    line: ln,
                });
            }
        }
        if let Some(c) = pats.export_re.captures(line) {
            if let (Some(k), Some(n)) = (c.get(1), c.get(2)) {
                lang.public_exports.push(ExportInfo {
                    kind: k.as_str().to_string(),
                    name: n.as_str().to_string(),
                });
            }
        }
    }
    for (idx, (name, start)) in fn_lines.iter().enumerate() {
        let end = if idx + 1 < fn_lines.len() {
            fn_lines[idx + 1].1
        } else {
            lines.len() as u64 + 1
        };
        let loc = end.saturating_sub(*start);
        let complexity = if with_complexity {
            let mut count = 1u64;
            for l in &lines[*start as usize..(end as usize - 1).min(lines.len())] {
                count += pats.branch_re.find_iter(l).count() as u64;
            }
            Some(count)
        } else {
            None
        };
        lang.functions.push(FunctionInfo {
            name: name.clone(),
            line: *start,
            loc,
            complexity,
        });
    }
    Ok(())
}

pub fn code_analyze(
    ctx: &ToolContext,
    options: CodeAnalyzeOptions,
) -> Result<CodeAnalyzeReport, CodeError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(CodeError::InvalidArgument(format!(
            "not a directory: {}",
            options.path
        )));
    }
    let includes = compile_includes(&options.include)?;

    let mut walker = WalkBuilder::new(&root);
    walker
        .threads(1)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false);

    let rust_pats = rust_patterns()?;
    let py_pats = py_patterns()?;
    let js_pats = js_patterns()?;
    let mut files: Vec<FileAnalysis> = Vec::new();
    let mut used_ast = false;
    for entry in walker.build().filter_map(Result::ok) {
        if options.max_files > 0 && files.len() as u64 >= options.max_files {
            break;
        }
        let path = entry.path();
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let lang = match ext {
            "rs" => "rust",
            "py" => "python",
            "js" => "javascript",
            "ts" | "tsx" => "typescript",
            _ => continue,
        };
        let rel = rel_path(ctx, path);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !path_included(&includes, &rel, name) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };

        // P9: prefer AST for `.rs` files. Fall back to regex on parse error.
        if lang == "rust" {
            if let Ok(fa) = analyze_ast::analyze_rust_ast(&content, &rel, options.with_complexity) {
                used_ast = true;
                files.push(fa);
                continue;
            }
        }

        let lines: Vec<&str> = content.lines().collect();
        let mut fa = FileAnalysis {
            path: rel,
            language: lang.to_string(),
            functions: Vec::new(),
            structs: Vec::new(),
            imports: Vec::new(),
            public_exports: Vec::new(),
        };
        match lang {
            "rust" => analyze_rust(&lines, &mut fa, options.with_complexity, &rust_pats)?,
            "python" => analyze_python(&lines, &mut fa, options.with_complexity, &py_pats)?,
            _ => analyze_js(&lines, &mut fa, options.with_complexity, &js_pats)?,
        }
        files.push(fa);
    }

    let method = if used_ast { "ast" } else { "regex" };
    Ok(CodeAnalyzeReport {
        files,
        method: method.to_string(),
    })
}

pub fn format_text(report: &CodeAnalyzeReport) -> String {
    let mut out = String::new();
    for f in &report.files {
        out.push_str(&format!("== {} ({})\n", f.path, f.language));
        for func in &f.functions {
            out.push_str(&format!(
                "  fn {} (line {}, loc {})\n",
                func.name, func.line, func.loc
            ));
        }
        for s in &f.structs {
            out.push_str(&format!("  struct {} (line {})\n", s.name, s.line));
        }
    }
    out
}

pub fn format_json(report: &CodeAnalyzeReport, pretty: bool) -> Result<String, CodeError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
