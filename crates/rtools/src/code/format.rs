//! `code.format` — formatting check via rustfmt / ruff / prettier.

use std::collections::BTreeMap;
use std::path::Path;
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

pub fn code_format(
    ctx: &ToolContext,
    options: CodeFormatOptions,
) -> Result<CodeFormatReport, CodeError> {
    let root_path = if options.paths.is_empty() {
        ".".to_string()
    } else {
        options.paths[0].clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &root_path)?;

    let kind = match options.kind.as_str() {
        "" | "auto" => detect_format_kind(&root)?,
        k => k.to_string(),
    };

    let explicit_paths: Vec<String> = options.paths.clone();
    let mut argv: Vec<String> = Vec::new();
    let policy = match kind.as_str() {
        "rustfmt" => {
            argv.push("rustfmt".to_string());
            argv.push("--edition".to_string());
            argv.push("2021".to_string());
            if options.check {
                argv.push("--check".to_string());
            }
            if explicit_paths.is_empty() {
                return Err(CodeError::InvalidArgument(
                    "rustfmt requires explicit paths".into(),
                ));
            }
            argv.extend(explicit_paths.iter().cloned());
            ShellPolicy::with_allowed(["rustfmt"])
        }
        "ruff" => {
            argv.push("ruff".to_string());
            argv.push("format".to_string());
            if options.check {
                argv.push("--check".to_string());
            }
            if explicit_paths.is_empty() {
                argv.push(".".to_string());
            } else {
                argv.extend(explicit_paths.iter().cloned());
            }
            ShellPolicy::with_allowed(["ruff"])
        }
        "prettier" => {
            argv.push("prettier".to_string());
            if options.check {
                argv.push("--check".to_string());
            }
            if explicit_paths.is_empty() {
                argv.push(".".to_string());
            } else {
                argv.extend(explicit_paths.iter().cloned());
            }
            ShellPolicy::with_allowed(["prettier"])
        }
        other => {
            return Err(CodeError::InvalidArgument(format!(
                "unsupported format type: {other}"
            )));
        }
    };

    let timeout = Duration::from_secs(if options.timeout_seconds == 0 {
        60
    } else {
        options.timeout_seconds
    });

    let result = run_command(
        &policy,
        ctx.workspace(),
        &root,
        &argv,
        timeout,
        &BTreeMap::new(),
        None,
    )?;

    let combined = format!("{}\n{}", result.stdout, result.stderr);
    let mut files: Vec<FormatFile> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    match kind.as_str() {
        "rustfmt" => parse_rustfmt(&combined, &mut files),
        "ruff" => parse_ruff(&combined, &mut files),
        "prettier" => parse_prettier(&combined, &mut files),
        _ => {}
    }
    if result.timed_out {
        errors.push("formatting timed out".to_string());
    }
    if !result.stdout_truncated
        && !result.stderr_truncated
        && result.exit_code != 0
        && files.is_empty()
        && errors.is_empty()
    {
        errors.push(format!(
            "formatter exited with code {} and produced no parseable diagnostics",
            result.exit_code
        ));
    }

    let formatted = result.exit_code == 0 && !result.timed_out && errors.is_empty();

    Ok(CodeFormatReport {
        formatted,
        files,
        errors,
    })
}

fn detect_format_kind(root: &Path) -> Result<String, CodeError> {
    if root.join("Cargo.toml").is_file() {
        return Ok("rustfmt".to_string());
    }
    if root.join("pyproject.toml").is_file() || root.join("ruff.toml").is_file() {
        return Ok("ruff".to_string());
    }
    if root.join("package.json").is_file() {
        return Ok("prettier".to_string());
    }
    Err(CodeError::InvalidArgument(
        "no Cargo.toml / pyproject.toml / ruff.toml / package.json found".into(),
    ))
}

fn parse_rustfmt(combined: &str, out: &mut Vec<FormatFile>) {
    for line in combined.lines() {
        if let Some(rest) = line.strip_prefix("Diff in ") {
            if let Some(idx) = rest.find(" at line ") {
                let path = rest[..idx].to_string();
                if !out.iter().any(|f| f.path == path) {
                    out.push(FormatFile {
                        path,
                        changed: true,
                    });
                }
            }
        }
    }
}

fn parse_ruff(combined: &str, out: &mut Vec<FormatFile>) {
    for line in combined.lines() {
        if let Some(rest) = line.strip_prefix("Would reformat: ") {
            let path = rest.trim().to_string();
            if !path.is_empty() && !out.iter().any(|f| f.path == path) {
                out.push(FormatFile {
                    path,
                    changed: true,
                });
            }
        }
    }
}

fn parse_prettier(combined: &str, out: &mut Vec<FormatFile>) {
    for line in combined.lines() {
        if let Some(rest) = line.strip_prefix("[warn] ") {
            let p = rest.trim();
            if p.is_empty() || p.starts_with("Code style issues") {
                continue;
            }
            if !out.iter().any(|f| f.path == p) {
                out.push(FormatFile {
                    path: p.to_string(),
                    changed: true,
                });
            }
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
