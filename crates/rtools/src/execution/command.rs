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

    // Run the child in its own process group so a timeout can terminate the
    // whole tree (shells and background grandchildren included) instead of
    // leaving orphans that hold the output pipes open (BUG-06).
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let start = Instant::now();
    let mut child = cmd.spawn().map_err(ExecError::Io)?;
    // COMPAT-02: the Windows process-tree killer needs the pid too.
    let child_pid = child.id();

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
                    terminate_process_tree(&mut child, child_pid);
                    timed_out = true;
                    break None;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                terminate_process_tree(&mut child, child_pid);
                return Err(ExecError::Io(e));
            }
        }
    };

    // BUG-06: a descendant that left the process group (e.g. `setsid` or a
    // daemon) can still hold stdout/stderr open after the direct child exits
    // or is killed. Never block forever on the reader threads: when timed out
    // or the pipes are not closed promptly, reap the readers in the background
    // and return what we have (the `CommandResult` caps output anyway).
    let (stdout, stdout_truncated, stderr, stderr_truncated) =
        collect_output(out_handle, err_handle, timed_out, exit_status.is_some());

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

/// Collect stdout/stderr from the reader threads without blocking forever.
///
/// A normal exit drains both pipes completely (so all output is captured).
/// A timed-out command — or one whose descendant kept stdout/stderr open
/// after the direct child exited (BUG-06) — may never close the pipes, so we
/// wait only briefly and return whatever was already read.
fn collect_output(
    out_handle: std::thread::JoinHandle<(String, bool)>,
    err_handle: std::thread::JoinHandle<(String, bool)>,
    timed_out: bool,
    exited: bool,
) -> (String, bool, String, bool) {
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = out_tx.send(out_handle.join().unwrap_or((String::new(), false)));
    });
    std::thread::spawn(move || {
        let _ = err_tx.send(err_handle.join().unwrap_or((String::new(), false)));
    });
    if !timed_out && exited {
        let stdout = out_rx.recv().unwrap_or((String::new(), false));
        let stderr = err_rx.recv().unwrap_or((String::new(), false));
        return (stdout.0, stdout.1, stderr.0, stderr.1);
    }
    let wait = Duration::from_millis(500);
    let stdout = out_rx.recv_timeout(wait).unwrap_or((String::new(), false));
    let stderr = err_rx.recv_timeout(wait).unwrap_or((String::new(), false));
    (stdout.0, stdout.1, stderr.0, stderr.1)
}

/// Kill the child and every process in its process group (Unix) or its
/// process tree (Windows), then reap the direct child.
#[cfg(unix)]
fn terminate_process_tree(child: &mut std::process::Child, pid: u32) {
    // `process_group(0)` made the child the leader of its own group, so the
    // group id equals its pid. Kill the group first so grandchildren that
    // still hold stdout/stderr are closed too.
    let pgid = pid as i32;
    if pgid > 0 {
        // SAFETY: `kill(2)` with a negative pid targets the process group we
        // created for this child; no memory is shared with the caller.
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(windows)]
fn terminate_process_tree(child: &mut std::process::Child, pid: u32) {
    // Windows has no process groups equivalent to Unix; `taskkill /T /F`
    // terminates the child and its descendants.
    if pid > 0 {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(not(any(unix, windows)))]
fn terminate_process_tree(child: &mut std::process::Child, _pid: u32) {
    let _ = child.kill();
    let _ = child.wait();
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

/// Script interpreter for internal shell commands (CI stages, COMPAT-02).
///
/// Unix uses the POSIX shell (`sh -c`); Windows has no `sh` by default, so
/// `cmd.exe /C /D /S /C` is used instead (wrapped in one argument so the whole
/// command string is passed verbatim to `cmd`).
#[cfg(windows)]
pub fn shell_argv(command: &str) -> Vec<String> {
    vec![
        "cmd.exe".to_string(),
        "/D".to_string(),
        "/S".to_string(),
        "/C".to_string(),
        command.to_string(),
    ]
}

#[cfg(not(windows))]
pub fn shell_argv(command: &str) -> Vec<String> {
    vec!["sh".to_string(), "-c".to_string(), command.to_string()]
}

/// Run a command without the `ShellPolicy` allowlist, for internal callers
/// that have their own trust model (e.g. the local CI engine, whose stages
/// are guarded by the `.github/ci.toml` trust check). The command still runs
/// in its own process group, its output is capped, secrets are stripped from
/// the environment via `ShellPolicy::should_sanitize_env`, and the whole
/// process tree is killed on timeout.
///
/// `workspace`/`cwd` are used as given (the caller decides what is a valid
/// working directory); the child inherits `std::env` minus sanitized keys plus
/// `extra_env`.
pub fn run_command_unrestricted(
    workspace: &Path,
    cwd: &Path,
    argv: &[String],
    timeout: Duration,
    extra_env: &BTreeMap<String, String>,
) -> Result<CommandResult, ExecError> {
    if argv.is_empty() {
        return Err(ExecError::InvalidArgument("empty command".into()));
    }
    let policy = ShellPolicy::with_allowed(Vec::<String>::new());
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.current_dir(cwd);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.stdin(Stdio::null());
    cmd.env_clear();
    for (k, v) in std::env::vars() {
        if !policy.should_sanitize_env(&k) {
            cmd.env(k, v);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let _ = workspace;
    let start = Instant::now();
    let mut child = cmd.spawn().map_err(ExecError::Io)?;
    // COMPAT-02: the Windows process-tree killer needs the pid too.
    let child_pid = child.id();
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
                    terminate_process_tree(&mut child, child_pid);
                    timed_out = true;
                    break None;
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                terminate_process_tree(&mut child, child_pid);
                return Err(ExecError::Io(e));
            }
        }
    };
    let (stdout, stdout_truncated, stderr, stderr_truncated) =
        collect_output(out_handle, err_handle, timed_out, exit_status.is_some());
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
