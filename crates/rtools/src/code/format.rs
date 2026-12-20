//! `code.format` — formatting check via rustfmt / ruff / prettier.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::execution::command::run_command;
use crate::execution::policy::ShellPolicy;
use crate::security::WorkspaceSecurity;

use super::error::CodeError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CodeFormatOptions {
    pub paths: Vec<String>,
    pub kind: String,
    pub check: bool,
    pub timeout_seconds: u64,
}

impl Default for CodeFormatOptions {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            kind: "auto".to_string(),
            check: true,
            timeout_seconds: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormatFile {
    pub path: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeFormatReport {
    pub formatted: bool,
    pub files: Vec<FormatFile>,
    pub errors: Vec<String>,
}

/// Canonical formatter family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Formatter {
    Rustfmt,
    Ruff,
    Prettier,
}

impl Formatter {
    fn binary(self) -> &'static str {
        match self {
            Formatter::Rustfmt => "rustfmt",
            Formatter::Ruff => "ruff",
            Formatter::Prettier => "prettier",
        }
    }

    /// Map a user-supplied `kind` (CLI alias or canonical name) to a formatter.
    fn parse_kind(kind: &str) -> Option<Self> {
        match kind.trim().to_ascii_lowercase().as_str() {
            "rustfmt" | "rust" => Some(Formatter::Rustfmt),
            "ruff" | "python" => Some(Formatter::Ruff),
            "prettier" | "node" => Some(Formatter::Prettier),
            _ => None,
        }
    }
}

/// One formatter invocation: a working directory plus the paths passed to the
/// formatter (relative to that directory).
struct Invocation {
    formatter: Formatter,
    cwd: PathBuf,
    targets: Vec<String>,
}

pub fn code_format(
    ctx: &ToolContext,
    options: CodeFormatOptions,
) -> Result<CodeFormatReport, CodeError> {
    let timeout = Duration::from_secs(if options.timeout_seconds == 0 {
        60
    } else {
        options.timeout_seconds
    });

    let requested: Option<Formatter> = match options.kind.as_str() {
        "" | "auto" => None,
        k => match Formatter::parse_kind(k) {
            Some(f) => Some(f),
            None => {
                return Err(CodeError::InvalidArgument(format!(
                    "unsupported format type: {k}"
                )));
            }
        },
    };

    let invocations = if options.paths.is_empty() {
        // Auto mode: find the project root (manifest) from the workspace.
        let workspace = ctx.workspace().to_path_buf();
        let formatter = match requested {
            Some(f) => f,
            None => detect_format_kind(&workspace)?,
        };
        vec![build_invocation(&workspace, formatter, &[])?]
    } else {
        // Resolve every requested path inside the workspace first.
        let mut resolved: Vec<PathBuf> = Vec::with_capacity(options.paths.len());
        for p in &options.paths {
            resolved.push(WorkspaceSecurity::resolve_existing(ctx, p)?);
        }
        let formatter = match requested {
            Some(f) => f,
            None => detect_format_kind(&resolved[0])?,
        };
        let project_root = match find_project_root(&resolved[0], formatter) {
            Some(r) => r,
            None => ctx.workspace().to_path_buf(),
        };
        let mut rel_targets: Vec<String> = Vec::with_capacity(resolved.len());
        for path in &resolved {
            let rel = path
                .strip_prefix(&project_root)
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|_| path.clone());
            rel_targets.push(rel.to_string_lossy().replace('\\', "/"));
        }
        vec![build_invocation(&project_root, formatter, &rel_targets)?]
    };

    let mut files: Vec<FormatFile> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut all_ok = true;

    for invocation in invocations {
        let formatter = invocation.formatter;
        let policy = ShellPolicy::with_allowed([formatter.binary()]);
        let argv = build_argv(formatter, &invocation.targets, options.check);
        let result = match run_command(
            &policy,
            ctx.workspace(),
            &invocation.cwd,
            &argv,
            timeout,
            &BTreeMap::new(),
            None,
        ) {
            Ok(r) => r,
            Err(crate::execution::error::ExecError::Io(e))
                if e.kind() == std::io::ErrorKind::NotFound =>
            {
                return Err(CodeError::InvalidArgument(format!(
                    "formatter `{}` not found in PATH; install it or pass --kind with an available formatter",
                    formatter.binary()
                )));
            }
            Err(e) => return Err(e.into()),
        };

        let combined = format!("{}\n{}", result.stdout, result.stderr);
        let before = files.len();
        match formatter {
            Formatter::Rustfmt => {
                parse_rustfmt(&combined, &invocation.cwd, ctx.workspace(), &mut files)
            }
            Formatter::Ruff => parse_ruff(&combined, &invocation.cwd, &mut files),
            Formatter::Prettier => parse_prettier(&combined, &invocation.cwd, &mut files),
        }
        if result.timed_out {
            errors.push("formatting timed out".to_string());
        }
        if !result.stdout_truncated
            && !result.stderr_truncated
            && result.exit_code != 0
            && files.len() == before
            && errors.is_empty()
        {
            errors.push(format!(
                "formatter exited with code {} and produced no parseable diagnostics",
                result.exit_code
            ));
        }
        if result.exit_code != 0 || result.timed_out {
            all_ok = false;
        }
    }

    // In `--check` mode, a listed file means "would reformat" (not
    // formatted); in write mode the formatter has already rewritten files.
    let formatted = all_ok && errors.is_empty() && !(options.check && !files.is_empty());

    Ok(CodeFormatReport {
        formatted,
        files,
        errors,
    })
}

fn build_argv(formatter: Formatter, targets: &[String], check: bool) -> Vec<String> {
    let mut argv: Vec<String> = vec![formatter.binary().to_string()];
    match formatter {
        Formatter::Rustfmt => {
            argv.push("--edition".to_string());
            argv.push("2021".to_string());
            if check {
                argv.push("--check".to_string());
            }
            argv.extend(targets.iter().cloned());
        }
        Formatter::Ruff => {
            argv.push("format".to_string());
            if check {
                argv.push("--check".to_string());
            }
            if targets.is_empty() {
                argv.push(".".to_string());
            } else {
                argv.extend(targets.iter().cloned());
            }
        }
        Formatter::Prettier => {
            if check {
                argv.push("--check".to_string());
            }
            if targets.is_empty() {
                argv.push(".".to_string());
            } else {
                argv.extend(targets.iter().cloned());
            }
        }
    }
    argv
}

fn build_invocation(
    project_root: &Path,
    formatter: Formatter,
    rel_targets: &[String],
) -> Result<Invocation, CodeError> {
    let targets: Vec<String> = match formatter {
        Formatter::Rustfmt => {
            if rel_targets.is_empty() {
                rust_files(project_root)?
            } else {
                let mut files = Vec::new();
                for rel in rel_targets {
                    let abs = project_root.join(rel);
                    if abs.is_dir() {
                        files.extend(rust_files(&abs)?);
                    } else {
                        files.push(rel.clone());
                    }
                }
                files
            }
        }
        Formatter::Ruff | Formatter::Prettier => rel_targets.to_vec(),
    };
    Ok(Invocation {
        formatter,
        cwd: project_root.to_path_buf(),
        targets,
    })
}

/// Collect `.rs` files under `dir` (recursively, skipping hidden directories
/// and `target/`) as paths relative to `dir`, sorted for determinism.
fn rust_files(dir: &Path) -> Result<Vec<String>, CodeError> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let rd = std::fs::read_dir(&current).map_err(CodeError::Io)?;
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                if name == "target" || name.starts_with('.') {
                    continue;
                }
                stack.push(path);
            } else if file_type.is_file() && path.extension().and_then(|e| e.to_str()) == Some("rs")
            {
                if let Ok(rel) = path.strip_prefix(dir) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    out.sort();
    if out.is_empty() {
        return Err(CodeError::InvalidArgument(format!(
            "no .rs files found under {}",
            dir.display()
        )));
    }
    Ok(out)
}

/// Walk up from `start` to find the directory containing the manifest for the
/// given formatter. If `start` is a file, start from its parent directory.
fn find_project_root(start: &Path, formatter: Formatter) -> Option<PathBuf> {
    let mut dir = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if manifest_matches(&dir, formatter) {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn manifest_matches(dir: &Path, formatter: Formatter) -> bool {
    match formatter {
        Formatter::Rustfmt => dir.join("Cargo.toml").is_file(),
        Formatter::Ruff => {
            dir.join("pyproject.toml").is_file()
                || dir.join("ruff.toml").is_file()
                || dir.join(".ruff.toml").is_file()
        }
        Formatter::Prettier => dir.join("package.json").is_file(),
    }
}

fn detect_format_kind(root: &Path) -> Result<Formatter, CodeError> {
    // Walk up from `root` (and from a file's parent if `root` is a file).
    let start = if root.is_file() {
        root.parent().unwrap_or(root)
    } else {
        root
    };
    let mut dir = start.to_path_buf();
    loop {
        if manifest_matches(&dir, Formatter::Rustfmt) {
            return Ok(Formatter::Rustfmt);
        }
        if manifest_matches(&dir, Formatter::Ruff) {
            return Ok(Formatter::Ruff);
        }
        if manifest_matches(&dir, Formatter::Prettier) {
            return Ok(Formatter::Prettier);
        }
        if !dir.pop() {
            break;
        }
    }
    // Fall back to the file extension of the requested path.
    if let Some(ext) = root.extension().and_then(|e| e.to_str()) {
        match ext.to_ascii_lowercase().as_str() {
            "rs" => return Ok(Formatter::Rustfmt),
            "py" | "pyi" => return Ok(Formatter::Ruff),
            "js" | "jsx" | "ts" | "tsx" | "json" | "css" | "html" | "md" => {
                return Ok(Formatter::Prettier)
            }
            _ => {}
        }
    }
    Err(CodeError::InvalidArgument(
        "no Cargo.toml / pyproject.toml / ruff.toml / package.json found".into(),
    ))
}

fn push_file(out: &mut Vec<FormatFile>, path: String) {
    if !path.is_empty() && !out.iter().any(|f| f.path == path) {
        out.push(FormatFile {
            path,
            changed: true,
        });
    }
}

fn parse_rustfmt(combined: &str, cwd: &Path, workspace: &Path, out: &mut Vec<FormatFile>) {
    for line in combined.lines() {
        let line = line.trim();
        // `Diff in /path/to/file.rs at line 12:`
        let raw = if let Some(rest) = line.strip_prefix("Diff in ") {
            if let Some(idx) = rest.find(" at line ") {
                Some(rest[..idx].trim())
            } else {
                // `Diff in /path/to/file.rs:12:`
                strip_rustfmt_line_suffix(rest)
            }
        } else {
            None
        };
        if let Some(raw) = raw {
            push_file(out, display_path(raw, cwd, workspace));
        }
    }
}

/// rustfmt prints absolute paths; present them relative to the workspace when
/// possible so reports are portable.
fn display_path(raw: &str, cwd: &Path, workspace: &Path) -> String {
    let p = Path::new(raw);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    let canon = std::fs::canonicalize(&abs).unwrap_or(abs);
    canon
        .strip_prefix(workspace)
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| raw.to_string())
}

/// Strip a trailing `:<line>:` (optionally followed by `:<col>` or more
/// `:`-separated fields) from a rustfmt diagnostic path.
fn strip_rustfmt_line_suffix(rest: &str) -> Option<&str> {
    let trimmed = rest.trim();
    let mut parts = trimmed.rsplitn(3, ':');
    let _last = parts.next()?;
    let line = parts.next()?;
    let path = parts.next()?;
    if !line.is_empty() && line.chars().all(|c| c.is_ascii_digit()) && !path.is_empty() {
        Some(path)
    } else {
        None
    }
}

fn parse_ruff(combined: &str, _cwd: &Path, out: &mut Vec<FormatFile>) {
    for line in combined.lines() {
        if let Some(rest) = line.strip_prefix("Would reformat: ") {
            push_file(out, rest.trim().to_string());
        }
    }
}

fn parse_prettier(combined: &str, _cwd: &Path, out: &mut Vec<FormatFile>) {
    for line in combined.lines() {
        if let Some(rest) = line.strip_prefix("[warn] ") {
            let p = rest.trim();
            if p.is_empty() || p.starts_with("Code style issues") {
                continue;
            }
            push_file(out, p.to_string());
        }
    }
}

pub fn format_text(report: &CodeFormatReport) -> String {
    let mut out = String::new();
    for f in &report.files {
        out.push_str(&format!(
            "{}: {}\n",
            f.path,
            if f.changed { "would reformat" } else { "ok" }
        ));
    }
    for e in &report.errors {
        out.push_str(&format!("error: {e}\n"));
    }
    out.push_str(&format!("formatted: {}\n", report.formatted));
    out
}

pub fn format_json(report: &CodeFormatReport, pretty: bool) -> Result<String, CodeError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rustfmt_colon_and_at_line_formats() {
        let mut out = Vec::new();
        parse_rustfmt(
            "Diff in /private/tmp/rtools-unit-ws/src/main.rs:1:\nDiff in /tmp/a.rs at line 7:\n",
            Path::new("/tmp/rtools-unit-ws"),
            Path::new("/private/tmp/rtools-unit-ws"),
            &mut out,
        );
        assert_eq!(
            out.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            vec!["src/main.rs", "/tmp/a.rs"]
        );
    }

    #[test]
    fn kind_aliases_map_to_formatters() {
        assert_eq!(Formatter::parse_kind("rust"), Some(Formatter::Rustfmt));
        assert_eq!(Formatter::parse_kind("rustfmt"), Some(Formatter::Rustfmt));
        assert_eq!(Formatter::parse_kind("python"), Some(Formatter::Ruff));
        assert_eq!(Formatter::parse_kind("node"), Some(Formatter::Prettier));
        assert_eq!(Formatter::parse_kind("bogus"), None);
    }
}
