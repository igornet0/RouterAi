//! `exec.test` — test orchestration (cargo/pytest/npm).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::command::{resolve_cwd, run_command, STDERR_CAP, STDOUT_CAP};
use super::error::ExecError;
use super::policy::ShellPolicy;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExecTestOptions {
    pub path: String,
    pub kind: String,
    pub filter: Option<String>,
    pub timeout_seconds: u64,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

impl Default for ExecTestOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            kind: "auto".to_string(),
            filter: None,
            timeout_seconds: 300,
            cwd: String::new(),
            env: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecTestReport {
    pub detected_type: String,
    pub exit_code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored: Option<u64>,
    pub output: String,
    pub timed_out: bool,
    pub duration_ms: u64,
}

pub fn exec_test(
    ctx: &ToolContext,
    options: ExecTestOptions,
    policy: &ShellPolicy,
) -> Result<ExecTestReport, ExecError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &path)?;
    let kind = match options.kind.as_str() {
        "" | "auto" => detect_test_kind(&root)?,
        k => k.to_string(),
    };
    let argv = test_argv(&kind, &options)?;
    let cwd = if options.cwd.is_empty() {
        root.clone()
    } else {
        resolve_cwd(&root, &options.cwd)?
    };
    let timeout = Duration::from_secs(if options.timeout_seconds == 0 {
        300
    } else {
        options.timeout_seconds
    });
    let result = run_command(
        policy,
        ctx.workspace(),
        &cwd,
        &argv,
        timeout,
        &options.env,
        None,
    )?;

    let mut combined = result.stdout.clone();
    if !result.stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(&result.stderr);
    }

    let (passed, failed, ignored) = parse_test_summary(&kind, &combined);

    Ok(ExecTestReport {
        detected_type: kind,
        exit_code: result.exit_code,
        passed,
        failed,
        ignored,
        output: combined,
        timed_out: result.timed_out,
        duration_ms: result.duration_ms,
    })
}

fn detect_test_kind(root: &Path) -> Result<String, ExecError> {
    if root.join("Cargo.toml").is_file() {
        return Ok("cargo".to_string());
    }
    if root.join("pyproject.toml").is_file() || root.join("pytest.ini").is_file() {
        return Ok("pytest".to_string());
    }
    if root.join("package.json").is_file() {
        return Ok("npm".to_string());
    }
    Err(ExecError::InvalidArgument(
        "no Cargo.toml / pytest.ini / pyproject.toml / package.json found".into(),
    ))
}

fn test_argv(kind: &str, opts: &ExecTestOptions) -> Result<Vec<String>, ExecError> {
    let mut argv: Vec<String> = Vec::new();
    match kind {
        "cargo" => {
            argv.push("cargo".into());
            argv.push("test".into());
            if let Some(f) = &opts.filter {
                if !f.is_empty() {
                    argv.push(f.clone());
                }
            }
        }
        "pytest" => {
            argv.push("pytest".into());
            if let Some(f) = &opts.filter {
                if !f.is_empty() {
                    argv.push("-k".into());
                    argv.push(f.clone());
                }
            }
        }
        "npm" => {
            argv.push("npm".into());
            argv.push("test".into());
        }
        other => {
            return Err(ExecError::InvalidArgument(format!(
                "unsupported test type: {other}"
            )))
        }
    }
    Ok(argv)
}

fn parse_test_summary(kind: &str, output: &str) -> (Option<u64>, Option<u64>, Option<u64>) {
    let _ = (STDOUT_CAP, STDERR_CAP);
    match kind {
        "cargo" => {
            // 'test result: ok. 5 passed; 0 failed; 0 ignored; ...'
            static RE: OnceLock<Regex> = OnceLock::new();
            let re = RE.get_or_init(|| {
                Regex::new(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored")
                    .expect("valid cargo test summary regex")
            });
            match re.captures(output) {
                Some(c) => {
                    let p = c.get(1).and_then(|m| m.as_str().parse().ok());
                    let f = c.get(2).and_then(|m| m.as_str().parse().ok());
                    let i = c.get(3).and_then(|m| m.as_str().parse().ok());
                    (p, f, i)
                }
                None => (None, None, None),
            }
        }
        "pytest" => {
            // '5 passed, 1 failed'
            static PASS_RE: OnceLock<Regex> = OnceLock::new();
            static FAIL_RE: OnceLock<Regex> = OnceLock::new();
            let pass_re = PASS_RE
                .get_or_init(|| Regex::new(r"(\d+) passed").expect("valid pytest pass regex"));
            let fail_re = FAIL_RE
                .get_or_init(|| Regex::new(r"(\d+) failed").expect("valid pytest fail regex"));
            let p = pass_re
                .captures(output)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse().ok());
            let f = fail_re
                .captures(output)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse().ok());
            (p, f, None)
        }
        _ => (None, None, None),
    }
}

pub fn format_text(report: &ExecTestReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "test ({}) exit={} timed_out={} duration={}ms",
        report.detected_type, report.exit_code, report.timed_out, report.duration_ms
    ));
    if let Some(p) = report.passed {
        out.push_str(&format!(" passed={p}"));
    }
    if let Some(f) = report.failed {
        out.push_str(&format!(" failed={f}"));
    }
    if let Some(i) = report.ignored {
        out.push_str(&format!(" ignored={i}"));
    }
    out.push('\n');
    out.push_str(&report.output);
    out
}

pub fn format_json(report: &ExecTestReport, pretty: bool) -> Result<String, ExecError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
