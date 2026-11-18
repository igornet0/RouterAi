//! `exec.build` — build orchestration (cargo/npm/make).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::command::{resolve_cwd, run_command, CommandResult};
use super::error::ExecError;
use super::policy::ShellPolicy;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExecBuildOptions {
    pub path: String,
    pub kind: String,
    pub target: Option<String>,
    pub release: bool,
    pub features: Vec<String>,
    pub timeout_seconds: u64,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

impl Default for ExecBuildOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            kind: "auto".to_string(),
            target: None,
            release: false,
            features: Vec::new(),
            timeout_seconds: 300,
            cwd: String::new(),
            env: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecBuildReport {
    pub detected_type: String,
    #[serde(flatten)]
    pub result: CommandResult,
}

pub fn exec_build(
    ctx: &ToolContext,
    options: ExecBuildOptions,
    policy: &ShellPolicy,
) -> Result<ExecBuildReport, ExecError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &path)?;
    let kind = match options.kind.as_str() {
        "" | "auto" => detect_build_kind(&root)?,
        k => k.to_string(),
    };
    let argv = build_argv(&kind, &options)?;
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
    Ok(ExecBuildReport {
        detected_type: kind,
        result,
    })
}

fn detect_build_kind(root: &Path) -> Result<String, ExecError> {
    if root.join("Cargo.toml").is_file() {
        return Ok("cargo".to_string());
    }
    if root.join("package.json").is_file() {
        return Ok("npm".to_string());
    }
    if root.join("Makefile").is_file() || root.join("makefile").is_file() {
        return Ok("make".to_string());
    }
    Err(ExecError::InvalidArgument(
        "no Cargo.toml / package.json / Makefile found".into(),
    ))
}

fn build_argv(kind: &str, opts: &ExecBuildOptions) -> Result<Vec<String>, ExecError> {
    let mut argv: Vec<String> = Vec::new();
    match kind {
        "cargo" => {
            argv.push("cargo".into());
            argv.push("build".into());
            if opts.release {
                argv.push("--release".into());
            }
            if let Some(t) = &opts.target {
                argv.push("--target".into());
                argv.push(t.clone());
            }
            if !opts.features.is_empty() {
                argv.push("--features".into());
                argv.push(opts.features.join(","));
            }
        }
        "npm" => {
            argv.push("npm".into());
            argv.push("run".into());
            let t = opts.target.clone().unwrap_or_else(|| "build".to_string());
            argv.push(t);
        }
        "make" => {
            argv.push("make".into());
            if let Some(t) = &opts.target {
                argv.push(t.clone());
            }
        }
        other => {
            return Err(ExecError::InvalidArgument(format!(
                "unsupported build type: {other}"
            )))
        }
    }
    Ok(argv)
}

pub fn format_text(report: &ExecBuildReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "build ({}) exit={} timed_out={} duration={}ms\n",
        report.detected_type,
        report.result.exit_code,
        report.result.timed_out,
        report.result.duration_ms
    ));
    if !report.result.stdout.is_empty() {
        out.push_str(&report.result.stdout);
        if !report.result.stdout.ends_with('\n') {
            out.push('\n');
        }
    }
    if !report.result.stderr.is_empty() {
        out.push_str(&report.result.stderr);
        if !report.result.stderr.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub fn format_json(report: &ExecBuildReport, pretty: bool) -> Result<String, ExecError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
