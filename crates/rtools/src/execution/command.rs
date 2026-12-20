//! Private command runner — the single execution contract for `exec.*`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::error::ExecError;
use super::policy::ShellPolicy;

pub const STDOUT_CAP: usize = 256 * 1024;
pub const STDERR_CAP: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ExecCommandOptions {
    pub command: Vec<String>,
    pub cwd: String,
    pub timeout_seconds: u64,
    pub env: BTreeMap<String, String>,
    pub stdin: Option<String>,
}

impl Default for ExecCommandOptions {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            cwd: ".".to_string(),
            timeout_seconds: 60,
            env: BTreeMap::new(),
            stdin: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandResult {
    pub command: Vec<String>,
    pub cwd: String,
    pub exit_code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub duration_ms: u64,
}

pub fn run_command(
    policy: &ShellPolicy,
    workspace: &Path,
    cwd: &Path,
    argv: &[String],
    timeout: Duration,
    extra_env: &BTreeMap<String, String>,
    stdin: Option<&str>,
) -> Result<CommandResult, ExecError> {
    policy.validate(argv, cwd, workspace)?;

    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.current_dir(cwd);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    cmd.env_clear();
    // `vars_os` (lossy) rather than `vars`: `std::env::vars` panics when any
    // inherited value is not valid Unicode, and agent-spawned processes run on
    // blocking pool threads where that panic would poison the tool call.
    for (k, v) in std::env::vars_os() {
        let name = k.to_string_lossy();
        if !policy.should_sanitize_env(&name) {
            cmd.env(name.as_ref(), v);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    let start = Instant::now();
    let mut child = cmd.spawn().map_err(ExecError::Io)?;

    if let Some(data) = stdin {
        if let Some(mut sin) = child.stdin.take() {
            let data = data.to_string();
            thread::spawn(move || {
                let _ = sin.write_all(data.as_bytes());
            });
        }
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || read_capped(stdout_pipe, STDOUT_CAP));
    let err_handle = thread::spawn(move || read_capped(stderr_pipe, STDERR_CAP));

    let mut timed_out = false;
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break None;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(ExecError::Io(e));
            }
        }
    };

    let (stdout, stdout_truncated) = out_handle.join().unwrap_or((String::new(), false));
    let (stderr, stderr_truncated) = err_handle.join().unwrap_or((String::new(), false));

    let duration_ms = start.elapsed().as_millis() as u64;
    let exit_code = match exit_status {
        Some(s) => s.code().unwrap_or(-1),
        None => 124,
    };

    Ok(CommandResult {
        command: argv.to_vec(),
        cwd: cwd.to_string_lossy().into_owned(),
        exit_code,
        signal: None,
        timed_out,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
        duration_ms,
    })
}

fn read_capped<R: Read>(r: Option<R>, cap: usize) -> (String, bool) {
    let Some(mut r) = r else {
        return (String::new(), false);
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    loop {
        match r.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() + n > cap {
                    let remaining = cap.saturating_sub(buf.len());
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                } else {
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
            Err(_) => break,
        }
    }
    (String::from_utf8_lossy(&buf).into_owned(), truncated)
}

pub fn resolve_cwd(workspace: &Path, cwd: &str) -> Result<PathBuf, ExecError> {
    let path = Path::new(cwd);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    };
    let canon = std::fs::canonicalize(&candidate)?;
    Ok(canon)
}

pub fn format_command_text(report: &CommandResult) -> String {
    let mut out = String::new();
    out.push_str(&format!("command: {}\n", report.command.join(" ")));
    out.push_str(&format!("cwd: {}\n", report.cwd));
    out.push_str(&format!("exit: {}\n", report.exit_code));
    out.push_str(&format!("timed_out: {}\n", report.timed_out));
    out.push_str(&format!("duration_ms: {}\n", report.duration_ms));
    if !report.stdout.is_empty() {
        out.push_str("--- stdout ---\n");
        out.push_str(&report.stdout);
        if !report.stdout.ends_with('\n') {
            out.push('\n');
        }
    }
    if !report.stderr.is_empty() {
        out.push_str("--- stderr ---\n");
        out.push_str(&report.stderr);
        if !report.stderr.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub fn format_command_json(report: &CommandResult, pretty: bool) -> Result<String, ExecError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
