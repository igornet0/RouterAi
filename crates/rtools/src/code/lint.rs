//! `code.lint` — static analysis via cargo clippy / ruff / eslint.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context::ToolContext;
use crate::execution::command::run_command;
use crate::execution::policy::ShellPolicy;
use crate::security::WorkspaceSecurity;

use super::error::CodeError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CodeLintOptions {
    pub path: String,
    pub kind: String,
    pub timeout_seconds: u64,
}

impl Default for CodeLintOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            kind: "auto".to_string(),
            timeout_seconds: 120,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub severity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeLintSummary {
    pub errors: u64,
    pub warnings: u64,
    pub infos: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeLintReport {
    pub diagnostics: Vec<Diagnostic>,
    pub summary: CodeLintSummary,
}

pub fn code_lint(ctx: &ToolContext, options: CodeLintOptions) -> Result<CodeLintReport, CodeError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &path)?;

    let kind = match options.kind.as_str() {
        "" | "auto" => detect_lint_kind(&root)?,
        k => k.to_string(),
    };

    let (argv, policy) = match kind.as_str() {
        "clippy" => (
            vec![
                "cargo".to_string(),
                "clippy".to_string(),
                "--message-format=json".to_string(),
            ],
            ShellPolicy::with_allowed(["cargo"]),
        ),
        "ruff" => (
            vec![
                "ruff".to_string(),
                "check".to_string(),
                "--output-format=json".to_string(),
            ],
            ShellPolicy::with_allowed(["ruff"]),
        ),
        "eslint" => (
            vec!["eslint".to_string(), "-f".to_string(), "json".to_string()],
            ShellPolicy::with_allowed(["eslint"]),
        ),
        other => {
            return Err(CodeError::InvalidArgument(format!(
                "unsupported lint type: {other}"
            )));
        }
    };

    let timeout = Duration::from_secs(if options.timeout_seconds == 0 {
        120
    } else {
        options.timeout_seconds
    });

    let result = match run_command(
        &policy,
        ctx.workspace(),
        &root,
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
                "linter `{}` not found in PATH; install it or pass --kind with an available linter",
                argv[0]
            )));
        }
        Err(e) => return Err(e.into()),
    };

    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    match kind.as_str() {
        "clippy" => parse_clippy(&result.stdout, &mut diagnostics),
        "ruff" => parse_ruff(&result.stdout, &mut diagnostics),
        "eslint" => parse_eslint(&result.stdout, &mut diagnostics),
        _ => {}
    }

    let errors = diagnostics.iter().filter(|d| d.severity == "error").count() as u64;
    let warnings = diagnostics
        .iter()
        .filter(|d| d.severity == "warning")
        .count() as u64;
    let infos = diagnostics.iter().filter(|d| d.severity == "info").count() as u64;

    Ok(CodeLintReport {
        diagnostics,
        summary: CodeLintSummary {
            errors,
            warnings,
            infos,
        },
    })
}

fn detect_lint_kind(root: &Path) -> Result<String, CodeError> {
    if root.join("Cargo.toml").is_file() {
        return Ok("clippy".to_string());
    }
    if root.join("pyproject.toml").is_file() || root.join("ruff.toml").is_file() {
        return Ok("ruff".to_string());
    }
    if root.join("package.json").is_file() {
        return Ok("eslint".to_string());
    }
    Err(CodeError::InvalidArgument(
        "no Cargo.toml / pyproject.toml / ruff.toml / package.json found".into(),
    ))
}

fn parse_clippy(stdout: &str, out: &mut Vec<Diagnostic>) {
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("reason").and_then(|s| s.as_str()) != Some("compiler-message") {
            continue;
        }
        let Some(msg) = v.get("message") else {
            continue;
        };
        let level = msg.get("level").and_then(|s| s.as_str()).unwrap_or("");
        let severity = match level {
            "error" | "error: internal compiler error" => "error",
            "warning" => "warning",
            "note" | "help" | "failure-note" => "info",
            _ => continue,
        };
        let message = msg
            .get("message")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let code = msg
            .get("code")
            .and_then(|c| c.get("code"))
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());
        let (path, line_no, column) = msg
            .get("spans")
            .and_then(|s| s.as_array())
            .and_then(|arr| {
                arr.iter()
                    .find(|sp| sp.get("is_primary").and_then(|p| p.as_bool()) == Some(true))
                    .or_else(|| arr.first())
            })
            .map(|sp| {
                (
                    sp.get("file_name")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string(),
                    sp.get("line_start").and_then(|n| n.as_u64()).unwrap_or(0),
                    sp.get("column_start").and_then(|n| n.as_u64()).unwrap_or(0),
                )
            })
            .unwrap_or_default();
        out.push(Diagnostic {
            path,
            line: line_no,
            column,
            severity: severity.to_string(),
            code,
            message,
            source: "clippy".to_string(),
        });
    }
}

fn parse_ruff(stdout: &str, out: &mut Vec<Diagnostic>) {
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(stdout) {
        for item in items {
            if let Some(d) = ruff_diag(&item) {
                out.push(d);
            }
        }
        return;
    }
    for line in stdout.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if let Some(d) = ruff_diag(&v) {
                out.push(d);
            }
        }
    }
}

fn ruff_diag(item: &Value) -> Option<Diagnostic> {
    let path = item.get("filename")?.as_str()?.to_string();
    let msg = item.get("message")?.as_str()?.to_string();
    let code = item
        .get("code")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());
    let (line_no, column) = item
        .get("location")
        .map(|loc| {
            (
                loc.get("row").and_then(|n| n.as_u64()).unwrap_or(0),
                loc.get("column").and_then(|n| n.as_u64()).unwrap_or(0),
            )
        })
        .unwrap_or((0, 0));
    Some(Diagnostic {
        path,
        line: line_no,
        column,
        severity: "warning".to_string(),
        code,
        message: msg,
        source: "ruff".to_string(),
    })
}

fn parse_eslint(stdout: &str, out: &mut Vec<Diagnostic>) {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(stdout) else {
        return;
    };
    for item in items {
        let path = item
            .get("filePath")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        let Some(msgs) = item.get("messages").and_then(|m| m.as_array()) else {
            continue;
        };
        for m in msgs {
            let severity = match m.get("severity").and_then(|s| s.as_u64()) {
                Some(2) => "error",
                Some(1) => "warning",
                _ => "info",
            };
            let message = m
                .get("message")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let code = m
                .get("ruleId")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            let line_no = m.get("line").and_then(|n| n.as_u64()).unwrap_or(0);
            let column = m.get("column").and_then(|n| n.as_u64()).unwrap_or(0);
            out.push(Diagnostic {
                path: path.clone(),
                line: line_no,
                column,
                severity: severity.to_string(),
                code,
                message,
                source: "eslint".to_string(),
            });
        }
    }
}

pub fn format_text(report: &CodeLintReport) -> String {
    let mut out = String::new();
    for d in &report.diagnostics {
        let code = d.code.as_deref().unwrap_or("");
        out.push_str(&format!(
            "{}:{}:{} {} {}: {}\n",
            d.path, d.line, d.column, d.severity, code, d.message
        ));
    }
    out.push_str(&format!(
        "summary: {} errors, {} warnings, {} infos\n",
        report.summary.errors, report.summary.warnings, report.summary.infos
    ));
    out
}

pub fn format_json(report: &CodeLintReport, pretty: bool) -> Result<String, CodeError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
