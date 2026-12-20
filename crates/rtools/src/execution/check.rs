//! `exec.check` — orchestrates build/test/deps/lint/format checks.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::code::format::{code_format, CodeFormatOptions};
use crate::code::lint::{code_lint, CodeLintOptions};
use crate::context::ToolContext;
use crate::project::dependencies::{dependencies, ProjectDependenciesOptions};
use crate::security::WorkspaceSecurity;

use super::build::{exec_build, ExecBuildOptions};
use super::error::ExecError;
use super::policy::ShellPolicy;
use super::test::{exec_test, ExecTestOptions};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExecCheckOptions {
    pub path: String,
    pub checks: Vec<String>,
    pub timeout_seconds: u64,
}

impl Default for ExecCheckOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            checks: Vec::new(),
            timeout_seconds: 600,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckEntry {
    pub name: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecCheckReport {
    pub checks: Vec<CheckEntry>,
    pub passed: bool,
    pub timed_out: bool,
}

pub fn exec_check(
    ctx: &ToolContext,
    options: ExecCheckOptions,
    policy: &ShellPolicy,
) -> Result<ExecCheckReport, ExecError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let _root = WorkspaceSecurity::resolve_existing(ctx, &path)?;

    let wanted: Vec<String> = if options.checks.is_empty() {
        vec!["build".into(), "test".into(), "deps".into()]
    } else {
        options.checks.clone()
    };

    let budget = Duration::from_secs(if options.timeout_seconds == 0 {
        600
    } else {
        options.timeout_seconds
    });
    let overall_start = Instant::now();
    let mut checks: Vec<CheckEntry> = Vec::new();
    let mut any_timed_out = false;

    for name in &wanted {
        if overall_start.elapsed() >= budget {
            checks.push(CheckEntry {
                name: name.clone(),
                passed: false,
                skipped: Some(true),
                reason: Some("overall timeout budget exhausted".into()),
                details: None,
                duration_ms: 0,
            });
            continue;
        }
        let remaining = budget.saturating_sub(overall_start.elapsed());
        let remaining_secs = remaining.as_secs().max(1);
        let start = Instant::now();
        match name.as_str() {
            "build" => {
                let opts = ExecBuildOptions {
                    path: path.clone(),
                    timeout_seconds: remaining_secs,
                    ..Default::default()
                };
                match exec_build(ctx, opts, policy) {
                    Ok(r) => {
                        any_timed_out |= r.result.timed_out;
                        let passed = r.result.exit_code == 0 && !r.result.timed_out;
                        checks.push(CheckEntry {
                            name: "build".into(),
                            passed,
                            skipped: None,
                            reason: None,
                            details: Some(serde_json::json!({
                                "exit_code": r.result.exit_code,
                                "timed_out": r.result.timed_out,
                            })),
                            duration_ms: start.elapsed().as_millis() as u64,
                        });
                    }
                    Err(e) => checks.push(CheckEntry {
                        name: "build".into(),
                        passed: false,
                        skipped: None,
                        reason: Some(e.to_string()),
                        details: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                    }),
                }
            }
            "test" => {
                let opts = ExecTestOptions {
                    path: path.clone(),
                    timeout_seconds: remaining_secs,
                    ..Default::default()
                };
                match exec_test(ctx, opts, policy) {
                    Ok(r) => {
                        any_timed_out |= r.timed_out;
                        let passed = r.exit_code == 0 && !r.timed_out;
                        checks.push(CheckEntry {
                            name: "test".into(),
                            passed,
                            skipped: None,
                            reason: None,
                            details: Some(serde_json::json!({
                                "exit_code": r.exit_code,
                                "timed_out": r.timed_out,
                                "passed": r.passed,
                                "failed": r.failed,
                                "ignored": r.ignored,
                            })),
                            duration_ms: start.elapsed().as_millis() as u64,
                        });
                    }
                    Err(e) => checks.push(CheckEntry {
                        name: "test".into(),
                        passed: false,
                        skipped: None,
                        reason: Some(e.to_string()),
                        details: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                    }),
                }
            }
            "deps" => {
                let opts = ProjectDependenciesOptions {
                    path: path.clone(),
                    ..Default::default()
                };
                match dependencies(ctx, opts) {
                    Ok(_) => checks.push(CheckEntry {
                        name: "deps".into(),
                        passed: true,
                        skipped: None,
                        reason: None,
                        details: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                    }),
                    Err(e) => checks.push(CheckEntry {
                        name: "deps".into(),
                        passed: false,
                        skipped: None,
                        reason: Some(e.to_string()),
                        details: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                    }),
                }
            }
            "lint" => {
                // FUNC-08: run the real linter (`code.lint` uses its own
                // `ShellPolicy` for cargo/ruff/eslint, matching `exec.build`).
                let opts = CodeLintOptions {
                    path: path.clone(),
                    timeout_seconds: remaining_secs,
                    ..Default::default()
                };
                // `code.lint` runs `cargo clippy --message-format=json`.
                match code_lint(ctx, opts) {
                    Ok(r) => {
                        // `code.lint` runs clippy without `-D warnings`, so
                        // lint findings are reported as warnings; any
                        // diagnostic (error or warning) means the code is not
                        // lint-clean and the `lint` check fails.
                        let passed = r.summary.errors == 0 && r.summary.warnings == 0;
                        checks.push(CheckEntry {
                            name: "lint".into(),
                            passed,
                            skipped: None,
                            reason: if passed {
                                None
                            } else {
                                Some(format!(
                                    "{} lint error(s), {} warning(s)",
                                    r.summary.errors, r.summary.warnings
                                ))
                            },
                            details: Some(serde_json::json!({
                                "errors": r.summary.errors,
                                "warnings": r.summary.warnings,
                                "infos": r.summary.infos,
                            })),
                            duration_ms: start.elapsed().as_millis() as u64,
                        });
                    }
                    Err(e) => checks.push(CheckEntry {
                        name: "lint".into(),
                        passed: false,
                        skipped: None,
                        reason: Some(e.to_string()),
                        details: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                    }),
                }
            }
            "format" => {
                // FUNC-08: run the real formatter in check mode.
                let opts = CodeFormatOptions {
                    kind: "auto".into(),
                    check: true,
                    timeout_seconds: remaining_secs,
                    ..Default::default()
                };
                match code_format(ctx, opts) {
                    Ok(r) => {
                        let passed = r.formatted;
                        checks.push(CheckEntry {
                            name: "format".into(),
                            passed,
                            skipped: None,
                            reason: if passed {
                                None
                            } else if !r.errors.is_empty() {
                                Some(r.errors.join("; "))
                            } else {
                                Some(format!(
                                    "{} file(s) need formatting",
                                    r.files.iter().filter(|f| f.changed).count()
                                ))
                            },
                            details: Some(serde_json::json!({
                                "formatted": r.formatted,
                                "files": r.files.len(),
                                "unformatted": r.files.iter().filter(|f| f.changed).count(),
                            })),
                            duration_ms: start.elapsed().as_millis() as u64,
                        });
                    }
                    Err(e) => checks.push(CheckEntry {
                        name: "format".into(),
                        passed: false,
                        skipped: None,
                        reason: Some(e.to_string()),
                        details: None,
                        duration_ms: start.elapsed().as_millis() as u64,
                    }),
                }
            }
            // FUNC-08: an unknown check name is an error, never a silent pass.
            other => checks.push(CheckEntry {
                name: other.to_string(),
                passed: false,
                skipped: None,
                reason: Some(format!(
                    "unknown check name {other:?}; expected one of: build, test, deps, lint, format"
                )),
                details: None,
                duration_ms: 0,
            }),
        }
    }

    // A check passes only when it actually ran and succeeded; skipped checks
    // never make the report pass on their own.
    let passed = checks.iter().all(|c| c.passed && c.skipped != Some(true));
    Ok(ExecCheckReport {
        checks,
        passed,
        timed_out: any_timed_out,
    })
}

pub fn format_text(report: &ExecCheckReport) -> String {
    let mut out = String::new();
    for c in &report.checks {
        let tag = if c.skipped == Some(true) {
            "skip"
        } else if c.passed {
            "pass"
        } else {
            "FAIL"
        };
        out.push_str(&format!("{} {} ({}ms)\n", tag, c.name, c.duration_ms));
        if let Some(r) = &c.reason {
            out.push_str(&format!("     {r}\n"));
        }
    }
    out.push_str(&format!("passed: {}\n", report.passed));
    out
}

pub fn format_json(report: &ExecCheckReport, pretty: bool) -> Result<String, ExecError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
