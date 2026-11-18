//! `diagnostics.errors` — normalize compiler/linter errors into a single shape.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::code::lint::{code_lint, CodeLintOptions};
use crate::context::ToolContext;
use crate::execution::command::run_command;
use crate::execution::policy::ShellPolicy;
use crate::security::WorkspaceSecurity;

use super::error::DiagError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiagErrorsOptions {
    pub path: String,
    pub sources: Vec<String>,
    pub timeout_seconds: u64,
}

impl Default for DiagErrorsOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            sources: vec!["build".to_string(), "test".to_string(), "lint".to_string()],
            timeout_seconds: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagEntry {
    pub path: String,
    pub line: u64,
    pub column: u64,
    pub severity: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagSummary {
    pub errors: u64,
    pub warnings: u64,
    pub infos: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagErrorsReport {
    pub errors: Vec<DiagEntry>,
    pub summary: DiagSummary,
}

pub fn diag_errors(
    ctx: &ToolContext,
    options: DiagErrorsOptions,
) -> Result<DiagErrorsReport, DiagError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &path)?;

    let want = |name: &str| options.sources.iter().any(|s| s == name);
    let mut all: Vec<DiagEntry> = Vec::new();

    if want("lint") {
        let lint_opts = CodeLintOptions {
            path: path.clone(),
            kind: "auto".to_string(),
            timeout_seconds: options.timeout_seconds,
        };
        if let Ok(rep) = code_lint(ctx, lint_opts) {
            for d in rep.diagnostics {
                all.push(DiagEntry {
                    path: d.path,
                    line: d.line,
                    column: d.column,
                    severity: d.severity,
                    source: d.source,
                    code: d.code,
                    message: d.message,
                });
            }
        }
    }

    if want("build") && root.join("Cargo.toml").is_file() {
        let policy = ShellPolicy::with_allowed(["cargo"]);
        let argv = vec![
            "cargo".to_string(),
            "check".to_string(),
            "--message-format=json".to_string(),
        ];
        let timeout = Duration::from_secs(if options.timeout_seconds == 0 {
            300
        } else {
            options.timeout_seconds
        });
        if let Ok(res) = run_command(
            &policy,
            ctx.workspace(),
            &root,
            &argv,
            timeout,
            &BTreeMap::new(),
            None,
        ) {
            parse_cargo_check(&res.stdout, "cargo", &mut all);
        }
    }

    let errors_count = all.iter().filter(|d| d.severity == "error").count() as u64;
    let warnings_count = all.iter().filter(|d| d.severity == "warning").count() as u64;
    let infos_count = all.iter().filter(|d| d.severity == "info").count() as u64;

    Ok(DiagErrorsReport {
        errors: all,
        summary: DiagSummary {
            errors: errors_count,
            warnings: warnings_count,
            infos: infos_count,
        },
    })
}

fn parse_cargo_check(stdout: &str, source: &str, out: &mut Vec<DiagEntry>) {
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
        out.push(DiagEntry {
            path,
            line: line_no,
            column,
            severity: severity.to_string(),
            source: source.to_string(),
            code,
            message,
        });
    }
}

pub fn format_text(report: &DiagErrorsReport) -> String {
    let mut out = String::new();
    for d in &report.errors {
        let code = d.code.as_deref().unwrap_or("");
        out.push_str(&format!(
            "{}:{}:{} {} {} {}: {}\n",
            d.path, d.line, d.column, d.severity, d.source, code, d.message
        ));
    }
    out.push_str(&format!(
        "summary: {} errors, {} warnings, {} infos\n",
        report.summary.errors, report.summary.warnings, report.summary.infos
    ));
    out
}

pub fn format_json(report: &DiagErrorsReport, pretty: bool) -> Result<String, DiagError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
