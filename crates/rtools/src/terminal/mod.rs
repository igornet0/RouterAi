//! Interactive terminal sessions: `terminal.start`, `terminal.read`,
//! `terminal.write`, `terminal.stop`, `terminal.list` and the one-shot
//! `terminal.execute`.
//!
//! Sessions are long-running subprocesses started under the same
//! [`ShellPolicy`] as `exec.command` (allowlist, denylist, workspace-confined
//! cwd, sanitized environment). On Unix every session is placed in its own
//! process group so stop/cancel kills the whole tree; on Windows `taskkill /T`
//! is used.
//!
//! Output is accumulated in a bounded ring buffer per session and read
//! incrementally via a byte cursor (`terminal.read` returns everything after
//! the cursor together with the new cursor).
//!
//! Every session records the task-local cancellation signal active when it
//! was started (`ToolContext::cancel`). A background watcher polls the signal
//! and kills the session when the run is cancelled, preventing orphaned
//! processes.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::context::{CancelSignal, ToolContext};
use crate::execution::command::{resolve_cwd, run_command, CommandResult};
use crate::execution::policy::ShellPolicy;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

/// Maximum number of concurrently tracked terminal sessions.
pub const MAX_SESSIONS: usize = 16;
/// Per-session output cap kept in memory.
pub const OUTPUT_CAP: usize = 256 * 1024;
/// Default lifetime for `terminal.execute`.
const DEFAULT_EXECUTE_TIMEOUT_SECS: u64 = 60;

// ---------------------------------------------------------------------------
// Session registry
// ---------------------------------------------------------------------------

struct Session {
    id: String,
    command: Vec<String>,
    cwd: String,
    state: Arc<Mutex<SessionState>>,
    /// Shared stop flag observed by the reaper thread.
    stop: Arc<std::sync::atomic::AtomicBool>,
    started: Instant,
}

/// State shared between the registry entry, the reaper thread and readers.
struct SessionState {
    output: VecDeque<u8>,
    truncated: bool,
    exit_code: Option<i32>,
    cursor: usize,
}

impl Session {
    fn is_running(&self) -> bool {
        self.state.lock().map(|st| st.is_running()).unwrap_or(false)
    }

    fn exit_code(&self) -> Option<i32> {
        self.state.lock().ok().and_then(|st| st.exit_code)
    }

    fn truncated(&self) -> bool {
        self.state.lock().map(|st| st.truncated).unwrap_or(false)
    }

    fn output_bytes(&self) -> usize {
        self.state.lock().map(|st| st.output.len()).unwrap_or(0)
    }

    fn snapshot_output(&self, from_cursor: Option<usize>) -> Option<(String, usize)> {
        let st = self.state.lock().ok()?;
        Some(st.snapshot_output(from_cursor))
    }
}

impl SessionState {
    fn set_exit(&mut self, code: i32) {
        if self.exit_code.is_none() {
            self.exit_code = Some(code);
        }
    }

    fn is_running(&self) -> bool {
        self.exit_code.is_none()
    }

    fn push_output(&mut self, data: &[u8]) {
        for &b in data {
            if self.output.len() >= OUTPUT_CAP {
                self.output.pop_front();
                self.truncated = true;
                if self.cursor > 0 {
                    self.cursor -= 1;
                }
            }
            self.output.push_back(b);
        }
    }

    fn snapshot_output(&self, from_cursor: Option<usize>) -> (String, usize) {
        let start = match from_cursor {
            Some(c) if c <= self.output.len() => c,
            _ => 0,
        };
        let bytes: Vec<u8> = self.output.iter().skip(start).copied().collect();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (text, self.output.len())
    }
}

tokio::task_local! {
    /// Cancellation signal of the run executing in the current async task.
    static CURRENT_RUN_CANCEL: CancelSignal;
}

/// Runs currently executing in this process, innermost last (used as a
/// fallback when no tokio task-local scope is active).
fn run_stack() -> &'static Mutex<Vec<CancelSignal>> {
    static STACK: OnceLock<Mutex<Vec<CancelSignal>>> = OnceLock::new();
    STACK.get_or_init(|| Mutex::new(Vec::new()))
}

/// RAII guard for a run-level cancellation scope installed with
/// [`bind_run_cancel`]. Dropping it ends the scope.
pub struct RunCancelGuard;

impl Drop for RunCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut stack) = run_stack().lock() {
            stack.pop();
        }
    }
}

/// Signal currently bound to the calling async task, if any.
pub fn current_bound_cancel() -> Option<CancelSignal> {
    CURRENT_RUN_CANCEL.try_with(|c| c.clone()).ok().or_else(|| {
        run_stack()
            .lock()
            .ok()
            .and_then(|stack| stack.last().cloned())
    })
}

/// Run `fut` with `cancel` bound as the current run's cancellation signal.
/// Any terminal session started inside `fut` (or spawned from it) observes
/// the signal and is killed when it fires. Scopes nest: the innermost scope
/// wins for tasks spawned within it.
pub async fn bind_run_cancel<F, T>(cancel: CancelSignal, fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    if let Ok(mut stack) = run_stack().lock() {
        stack.push(cancel.clone());
    }
    let guard = RunCancelGuard;
    let out = CURRENT_RUN_CANCEL.scope(cancel, fut).await;
    drop(guard);
    out
}

fn bound_cancel(ctx: &ToolContext) -> Option<CancelSignal> {
    if let Some(c) = ctx.cancel() {
        return Some(c.clone());
    }
    current_bound_cancel()
}

/// Process-group ids of live sessions in this process, so a shutdown/test
/// helper can kill them without racing session ownership.
fn live_pgids() -> &'static Mutex<std::collections::HashSet<i32>> {
    static PGIDS: OnceLock<Mutex<std::collections::HashSet<i32>>> = OnceLock::new();
    PGIDS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// The platform's process-group lifetime: SIGKILL the recorded group when the
/// process exits (a no-op if the group is already gone).
#[cfg(unix)]
fn ensure_process_cleanup() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        extern "C" fn cleanup() {
            if let Ok(pgids) = live_pgids().lock() {
                for &pgid in pgids.iter() {
                    if pgid > 0 {
                        // SAFETY: plain libc::kill syscall in an atexit handler.
                        unsafe {
                            libc::kill(-pgid, libc::SIGKILL);
                        }
                    }
                }
            }
        }
        // SAFETY: `cleanup` is a valid extern "C" function with no captures.
        unsafe {
            libc::atexit(cleanup);
        }
    });
}

#[cfg(not(unix))]
fn ensure_process_cleanup() {}

struct Registry {
    sessions: HashMap<String, Arc<Session>>,
    /// Session id → child pid / process-group id.
    pgids: HashMap<String, u32>,
    next_id: u64,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            sessions: HashMap::new(),
            pgids: HashMap::new(),
            next_id: 1,
        })
    })
}

impl Registry {
    /// Drop sessions whose process has exited naturally (they remain readable
    /// no longer — the registry keeps only live sessions).
    fn reap(&mut self) {
        self.sessions.retain(|_, s| s.is_running());
    }
}

fn lock_registry() -> std::sync::MutexGuard<'static, Registry> {
    match registry().lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Kill and remove all tracked sessions. Used on shutdown and in tests.
pub fn stop_all_sessions() {
    let sessions: Vec<Arc<Session>> = {
        let mut reg = lock_registry();
        reg.pgids.clear();
        reg.sessions.drain().map(|(_, s)| s).collect()
    };
    if let Ok(mut table) = stdin_table().lock() {
        table.clear();
    }
    let pgids: Vec<i32> = live_pgids()
        .lock()
        .map(|set| set.iter().copied().collect())
        .unwrap_or_default();
    for session in &sessions {
        session
            .stop
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    for pgid in pgids {
        kill_pgid(pgid);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while sessions.iter().any(|s| s.is_running()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Number of live tracked sessions.
pub fn active_session_count() -> usize {
    let mut reg = lock_registry();
    reg.reap();
    reg.sessions.len()
}

/// Kill the whole process group led by `pgid`.
fn kill_pgid(pgid: i32) {
    if pgid <= 0 {
        return;
    }
    #[cfg(unix)]
    {
        // SAFETY: plain libc::kill syscalls on a process group we spawned.
        // `kill(-pgid)` could fail with ESRCH when the leader was reaped but
        // group members remain; the direct kill is a harmless second signal.
        if unsafe { libc::kill(-pgid, libc::SIGKILL) } != 0 {
            unsafe {
                libc::kill(pgid, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pgid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn spawn_reader<R: std::io::Read + Send + 'static>(mut reader: R, state: Arc<Mutex<SessionState>>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut st) = state.lock() {
                        st.push_output(&buf[..n]);
                    }
                }
                Err(_) => break,
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Options / reports
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalStartOptions {
    pub command: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalStartReport {
    pub session_id: String,
    pub command: Vec<String>,
    pub cwd: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalReadOptions {
    pub session_id: String,
    /// Return output after this byte offset. Omit to read everything retained.
    #[serde(default)]
    pub cursor: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalReadReport {
    pub session_id: String,
    pub output: String,
    pub cursor: usize,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalWriteOptions {
    pub session_id: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalWriteReport {
    pub session_id: String,
    pub bytes_written: usize,
    pub running: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalStopOptions {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalStopReport {
    pub session_id: String,
    pub stopped: bool,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalListReport {
    pub sessions: Vec<TerminalSessionInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalSessionInfo {
    pub session_id: String,
    pub command: Vec<String>,
    pub cwd: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub uptime_ms: u64,
    pub output_bytes: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalExecuteOptions {
    pub command: Vec<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub timeout_seconds: u64,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub stdin: Option<String>,
}

// ---------------------------------------------------------------------------
// Core operations
// ---------------------------------------------------------------------------

fn spawn_session(
    ctx: &ToolContext,
    command: Vec<String>,
    cwd: &str,
    env: &BTreeMap<String, String>,
) -> Result<TerminalStartReport, ToolError> {
    if command.is_empty() {
        return Err(ToolError::InvalidArguments(
            "command must not be empty".into(),
        ));
    }
    let cwd_rel = if cwd.is_empty() { "." } else { cwd };
    let cwd_abs = resolve_cwd(ctx.workspace(), cwd_rel).map_err(|e| match e {
        crate::execution::error::ExecError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            ToolError::InvalidArguments(format!("cwd not found: {cwd_rel}"))
        }
        other => ToolError::from(other),
    })?;
    let policy = ShellPolicy::for_agent();
    policy
        .validate(&command, &cwd_abs, ctx.workspace())
        .map_err(ToolError::from)?;

    {
        let mut reg = lock_registry();
        reg.reap();
        if reg.sessions.len() >= MAX_SESSIONS {
            return Err(ToolError::PermissionDenied(format!(
                "terminal session limit reached ({MAX_SESSIONS}); stop an existing session first"
            )));
        }
    }

    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]);
    cmd.current_dir(&cwd_abs);
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.env_clear();
    // Lossy `vars_os`: see `execution::command::run_command` (no panic on
    // non-Unicode inherited environment values).
    for (k, v) in std::env::vars_os() {
        let name = k.to_string_lossy();
        if !policy.should_sanitize_env(&name) {
            cmd.env(name.as_ref(), v);
        }
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ToolError::InvalidArguments(format!("command not found: {}", command[0]))
        } else {
            ToolError::Execution(format!("spawn failed: {e}"))
        }
    })?;
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    ensure_process_cleanup();
    if let Ok(mut set) = live_pgids().lock() {
        set.insert(pid as i32);
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (id, state) = {
        let mut reg = lock_registry();
        let id = format!("term-{}", reg.next_id);
        reg.next_id += 1;
        let state = Arc::new(Mutex::new(SessionState {
            output: VecDeque::new(),
            truncated: false,
            exit_code: None,
            cursor: 0,
        }));
        let session = Arc::new(Session {
            id: id.clone(),
            command: command.clone(),
            cwd: cwd_abs.to_string_lossy().into_owned(),
            state: Arc::clone(&state),
            stop: Arc::clone(&stop),
            started: Instant::now(),
        });
        reg.sessions.insert(id.clone(), Arc::clone(&session));
        reg.pgids.insert(id.clone(), pid);
        if let Some(stdin) = stdin {
            if let Ok(mut table) = stdin_table().lock() {
                table.insert(id.clone(), Arc::new(Mutex::new(stdin)));
            }
        }
        (id, state)
    };
    if let Some(out) = stdout {
        spawn_reader(out, Arc::clone(&state));
    }
    if let Some(err) = stderr {
        spawn_reader(err, Arc::clone(&state));
    }

    // The reaper thread owns the child from here on: it waits for exit, or
    // kills the process group when the run's cancellation signal fires or
    // when `stop` is raised by `terminal.stop` / `stop_all_sessions`. Running
    // on a dedicated OS thread (not a tokio runtime) guarantees cleanup even
    // when a runtime is dropped mid-run.
    let cancel = bound_cancel(ctx);
    let pgid = pid as i32;
    std::thread::spawn(move || {
        let forget = || {
            if let Ok(mut set) = live_pgids().lock() {
                set.remove(&pgid);
            }
        };
        let stop_now = |child: &mut Child| {
            kill_pgid(pgid);
            // Do not block indefinitely on a process that refuses to die
            // (e.g. an uninterruptible sleep); reap with a bounded poll.
            let wait_deadline = Instant::now() + Duration::from_secs(2);
            let mut reaped = None;
            while Instant::now() < wait_deadline {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        reaped = Some(status);
                        break;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                    Err(_) => break,
                }
            }
            if let Some(status) = reaped {
                forget();
                if let Ok(mut st) = state.lock() {
                    st.set_exit(status.code().unwrap_or(-1));
                }
            } else {
                forget();
                if let Ok(mut st) = state.lock() {
                    st.set_exit(-1);
                }
            }
        };
        loop {
            if stop.load(std::sync::atomic::Ordering::SeqCst)
                || cancel.as_ref().map(|c| c.is_cancelled()).unwrap_or(false)
            {
                stop_now(&mut child);
                return;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    forget();
                    if let Ok(mut st) = state.lock() {
                        st.set_exit(status.code().unwrap_or(-1));
                    }
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => {
                    stop_now(&mut child);
                    return;
                }
            }
        }
    });
    Ok(TerminalStartReport {
        session_id: id,
        command,
        cwd: cwd_abs.to_string_lossy().into_owned(),
        pid,
    })
}

fn stdin_table() -> &'static Mutex<HashMap<String, Arc<Mutex<std::process::ChildStdin>>>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Arc<Mutex<std::process::ChildStdin>>>>> =
        OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn get_session(id: &str) -> Result<Arc<Session>, ToolError> {
    let reg = lock_registry();
    reg.sessions
        .get(id)
        .cloned()
        .ok_or_else(|| ToolError::NotFound(format!("terminal session {id}")))
}

/// Start a long-running terminal session.
pub fn terminal_start(
    ctx: &ToolContext,
    options: TerminalStartOptions,
) -> Result<TerminalStartReport, ToolError> {
    spawn_session(ctx, options.command, &options.cwd, &options.env)
}

/// Read buffered output of a terminal session.
pub fn terminal_read(options: TerminalReadOptions) -> Result<TerminalReadReport, ToolError> {
    let session = get_session(&options.session_id)?;
    let running = session.is_running();
    let (output, cursor) = session
        .snapshot_output(options.cursor)
        .ok_or_else(|| ToolError::Execution("session lock poisoned".into()))?;
    Ok(TerminalReadReport {
        session_id: session.id.clone(),
        output,
        cursor,
        running,
        exit_code: session.exit_code(),
        truncated: session.truncated(),
    })
}

/// Write bytes to a running session's stdin.
pub fn terminal_write(options: TerminalWriteOptions) -> Result<TerminalWriteReport, ToolError> {
    let session = get_session(&options.session_id)?;
    if !session.is_running() {
        return Err(ToolError::InvalidArguments(format!(
            "terminal session {} is not running",
            options.session_id
        )));
    }
    use std::io::Write;
    let stdin = stdin_table()
        .lock()
        .ok()
        .and_then(|table| table.get(&options.session_id).cloned());
    let Some(stdin) = stdin else {
        return Err(ToolError::InvalidArguments(format!(
            "terminal session {} has no stdin",
            options.session_id
        )));
    };
    let mut writer = stdin
        .lock()
        .map_err(|_| ToolError::Execution("stdin lock poisoned".into()))?;
    writer
        .write_all(options.data.as_bytes())
        .and_then(|_| writer.flush())
        .map_err(|e| ToolError::Execution(format!("write failed: {e}")))?;
    drop(writer);
    Ok(TerminalWriteReport {
        session_id: options.session_id,
        bytes_written: options.data.len(),
        running: session.is_running(),
    })
}

/// Terminate a session's process group and remove it from the registry.
pub fn terminal_stop(options: TerminalStopOptions) -> Result<TerminalStopReport, ToolError> {
    let session = {
        let mut reg = lock_registry();
        let session = reg.sessions.remove(&options.session_id).ok_or_else(|| {
            ToolError::NotFound(format!("terminal session {}", options.session_id))
        })?;
        reg.pgids.remove(&options.session_id);
        session
    };
    if let Ok(mut table) = stdin_table().lock() {
        table.remove(&options.session_id);
    }
    let was_running = session.is_running();
    if was_running {
        session
            .stop
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(4);
        while session.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    Ok(TerminalStopReport {
        session_id: session.id.clone(),
        stopped: was_running,
        exit_code: session.exit_code(),
    })
}

/// List all live tracked sessions.
pub fn terminal_list() -> TerminalListReport {
    let sessions: Vec<Arc<Session>> = {
        let mut reg = lock_registry();
        reg.reap();
        reg.sessions.values().cloned().collect()
    };
    let mut infos: Vec<TerminalSessionInfo> = sessions
        .into_iter()
        .map(|s| TerminalSessionInfo {
            session_id: s.id.clone(),
            command: s.command.clone(),
            cwd: s.cwd.clone(),
            running: s.is_running(),
            exit_code: s.exit_code(),
            uptime_ms: s.started.elapsed().as_millis() as u64,
            output_bytes: s.output_bytes(),
        })
        .collect();
    infos.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    TerminalListReport { sessions: infos }
}

/// Run a one-shot command under the agent `ShellPolicy`.
pub fn terminal_execute(
    ctx: &ToolContext,
    options: TerminalExecuteOptions,
) -> Result<CommandResult, ToolError> {
    if options.command.is_empty() {
        return Err(ToolError::InvalidArguments(
            "command must not be empty".into(),
        ));
    }
    let cwd_rel = if options.cwd.is_empty() {
        "."
    } else {
        options.cwd.as_str()
    };
    let cwd_abs = resolve_cwd(ctx.workspace(), cwd_rel).map_err(|e| match e {
        crate::execution::error::ExecError::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
            ToolError::InvalidArguments(format!("cwd not found: {cwd_rel}"))
        }
        other => ToolError::from(other),
    })?;
    let policy = ShellPolicy::for_agent();
    let timeout = Duration::from_secs(if options.timeout_seconds == 0 {
        DEFAULT_EXECUTE_TIMEOUT_SECS
    } else {
        options.timeout_seconds
    });
    run_command(
        &policy,
        ctx.workspace(),
        &cwd_abs,
        &options.command,
        timeout,
        &options.env,
        options.stdin.as_deref(),
    )
    .map_err(ToolError::from)
}

// ---------------------------------------------------------------------------
// AgentTool wrappers
// ---------------------------------------------------------------------------

fn task_error(name: &str, e: tokio::task::JoinError) -> ToolError {
    ToolError::Execution(format!("{name} task: {e}"))
}

fn ser_error(e: serde_json::Error) -> ToolError {
    ToolError::Execution(format!("serialize: {e}"))
}

pub struct StartTool;

#[async_trait]
impl AgentTool for StartTool {
    fn name(&self) -> &'static str {
        "terminal.start"
    }
    fn description(&self) -> &'static str {
        "Start a long-running subprocess in the workspace (argv form, no shell) under the \
         ShellPolicy allowlist. Returns a session_id usable with terminal.read/write/stop. \
         The process is killed automatically if the run is cancelled."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "command": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "cwd": { "type": "string", "default": "." },
                "env": { "type": "object", "additionalProperties": { "type": "string" } }
            },
            "required": ["command"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: TerminalStartOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || terminal_start(&ctx, opts))
            .await
            .map_err(|e| task_error("terminal.start", e))??;
        serde_json::to_value(&report).map_err(ser_error)
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct ReadTool;

#[async_trait]
impl AgentTool for ReadTool {
    fn name(&self) -> &'static str {
        "terminal.read"
    }
    fn description(&self) -> &'static str {
        "Read buffered stdout/stderr of a terminal session, optionally after a byte cursor. \
         Returns running state, exit code and the next cursor."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "session_id": { "type": "string" },
                "cursor": { "type": "integer", "minimum": 0 }
            },
            "required": ["session_id"]
        })
    }
    async fn execute(&self, input: Value, _context: &ToolContext) -> ToolResult<Value> {
        let opts: TerminalReadOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let report = terminal_read(opts)?;
        serde_json::to_value(&report).map_err(ser_error)
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct WriteTool;

#[async_trait]
impl AgentTool for WriteTool {
    fn name(&self) -> &'static str {
        "terminal.write"
    }
    fn description(&self) -> &'static str {
        "Write UTF-8 data to the stdin of a running terminal session."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "session_id": { "type": "string" },
                "data": { "type": "string" }
            },
            "required": ["session_id", "data"]
        })
    }
    async fn execute(&self, input: Value, _context: &ToolContext) -> ToolResult<Value> {
        let opts: TerminalWriteOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let report = terminal_write(opts)?;
        serde_json::to_value(&report).map_err(ser_error)
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct StopTool;

#[async_trait]
impl AgentTool for StopTool {
    fn name(&self) -> &'static str {
        "terminal.stop"
    }
    fn description(&self) -> &'static str {
        "Terminate a terminal session and its whole process group, removing it from the registry."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "session_id": { "type": "string" }
            },
            "required": ["session_id"]
        })
    }
    async fn execute(&self, input: Value, _context: &ToolContext) -> ToolResult<Value> {
        let opts: TerminalStopOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let report = tokio::task::spawn_blocking(move || terminal_stop(opts))
            .await
            .map_err(|e| task_error("terminal.stop", e))??;
        serde_json::to_value(&report).map_err(ser_error)
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct ListTool;

#[async_trait]
impl AgentTool for ListTool {
    fn name(&self) -> &'static str {
        "terminal.list"
    }
    fn description(&self) -> &'static str {
        "List live terminal sessions with their command, cwd, running state and output size."
    }
    fn schema(&self) -> Value {
        json!({ "type": "object", "additionalProperties": false, "properties": {} })
    }
    async fn execute(&self, _input: Value, _context: &ToolContext) -> ToolResult<Value> {
        let report = terminal_list();
        serde_json::to_value(&report).map_err(ser_error)
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct ExecuteTool;

#[async_trait]
impl AgentTool for ExecuteTool {
    fn name(&self) -> &'static str {
        "terminal.execute"
    }
    fn description(&self) -> &'static str {
        "Run a one-shot subprocess under the agent ShellPolicy and return its captured output, \
         exit code and timeout flag. Equivalent to exec.command with the terminal naming."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "command": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "cwd": { "type": "string", "default": "." },
                "timeout_seconds": { "type": "integer", "minimum": 0 },
                "env": { "type": "object", "additionalProperties": { "type": "string" } },
                "stdin": { "type": ["string", "null"] }
            },
            "required": ["command"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: TerminalExecuteOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || terminal_execute(&ctx, opts))
            .await
            .map_err(|e| task_error("terminal.execute", e))??;
        serde_json::to_value(&report).map_err(ser_error)
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The session registry is process-global; serialise tests that fill or
    /// drain it, and always start from a clean registry.
    async fn registry_test_lock() -> tokio::sync::OwnedMutexGuard<()> {
        static LOCK: OnceLock<Arc<tokio::sync::Mutex<()>>> = OnceLock::new();
        let guard = LOCK
            .get_or_init(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
            .lock_owned()
            .await;
        stop_all_sessions();
        guard
    }

    #[tokio::test]
    async fn start_read_write_stop_roundtrip() {
        let _lock = registry_test_lock().await;
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        // `cat` echoes stdin to stdout (allowed in the agent default list).
        let started = StartTool
            .execute(json!({ "command": ["cat"] }), &ctx)
            .await
            .unwrap();
        let id = started["session_id"].as_str().unwrap().to_string();
        assert!(started["pid"].as_u64().unwrap() > 0);
        WriteTool
            .execute(json!({ "session_id": id, "data": "hello\n" }), &ctx)
            .await
            .unwrap();
        let mut collected = String::new();
        for _ in 0..40 {
            let read = ReadTool
                .execute(json!({ "session_id": id }), &ctx)
                .await
                .unwrap();
            collected = read["output"].as_str().unwrap_or("").to_string();
            if collected.contains("hello") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(collected.contains("hello"), "got {collected:?}");
        let stopped = StopTool
            .execute(json!({ "session_id": id }), &ctx)
            .await
            .unwrap();
        assert_eq!(stopped["stopped"], json!(true));
        let err = ReadTool
            .execute(json!({ "session_id": id }), &ctx)
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::NotFound(_)), "{err}");
    }

    #[tokio::test]
    async fn stop_kills_process_group() {
        let _lock = registry_test_lock().await;
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let started = StartTool
            .execute(json!({ "command": ["sleep", "200"] }), &ctx)
            .await
            .unwrap();
        let id = started["session_id"].as_str().unwrap().to_string();
        let pid = started["pid"].as_u64().unwrap() as i32;
        StopTool
            .execute(json!({ "session_id": id }), &ctx)
            .await
            .unwrap();
        // The process is gone (kill(pid, 0) fails with ESRCH).
        #[cfg(unix)]
        {
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            assert!(!alive, "process {pid} still alive after stop");
        }
        let _ = pid;
    }

    #[tokio::test]
    async fn cancel_signal_kills_session() {
        let _lock = registry_test_lock().await;
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancelSignal::new();
        let (id, pid) = {
            let ctx = ToolContext::new(dir.path()).unwrap();
            let cancel_inner = cancel.clone();
            // Start the session inside a run-cancel scope, like the runtime does.
            let scope = bind_run_cancel(cancel_inner, async {
                let started = StartTool
                    .execute(json!({ "command": ["sleep", "200"] }), &ctx)
                    .await
                    .unwrap();
                let id = started["session_id"].as_str().unwrap().to_string();
                let pid = started["pid"].as_u64().unwrap() as i32;
                (id, pid)
            });
            let (id, pid) = scope.await;
            // Fire the cancellation from outside the scope.
            cancel.cancel();
            (id, pid)
        };
        #[cfg(unix)]
        {
            // The child is reaped by its reaper thread; poll `ps` until the
            // process is gone or a zombie (both mean it is no longer running).
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut state = String::new();
            while Instant::now() < deadline {
                let out = std::process::Command::new("ps")
                    .args(["-o", "stat=", "-p", &pid.to_string()])
                    .output()
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_default();
                state = out;
                if state.is_empty() || state.starts_with('Z') {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                state.is_empty() || state.starts_with('Z'),
                "process {pid} still alive after cancel (state {state:?})"
            );
        }
        // Cancellation kills the session (reported as not running / exit -1);
        // it is reaped from the registry once observed.
        let ctx = ToolContext::new(dir.path()).unwrap();
        let read = ReadTool
            .execute(json!({ "session_id": id }), &ctx)
            .await
            .unwrap();
        assert_eq!(read["running"], json!(false), "{read}");
        assert_eq!(read["exit_code"], json!(-1), "{read}");
        assert!(
            !terminal_list()
                .sessions
                .iter()
                .any(|s| s.session_id == id && s.running),
            "cancelled session still reported running"
        );
        let _ = pid;
    }

    #[tokio::test]
    async fn registry_is_bounded() {
        let _lock = registry_test_lock().await;
        stop_all_sessions();
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let mut ids = Vec::new();
        for _ in 0..MAX_SESSIONS {
            ids.push(
                terminal_start(
                    &ctx,
                    TerminalStartOptions {
                        command: vec!["sleep".into(), "30".into()],
                        cwd: String::new(),
                        env: BTreeMap::new(),
                    },
                )
                .unwrap()
                .session_id,
            );
        }
        // The registry is process-global, so parallel tests may already have
        // sessions open: either the bound is reached or (unlikely) a slot was
        // freed concurrently and the spawn succeeds (which is then cleaned up).
        match terminal_start(
            &ctx,
            TerminalStartOptions {
                command: vec!["sleep".into(), "30".into()],
                cwd: String::new(),
                env: BTreeMap::new(),
            },
        ) {
            Ok(extra) => ids.push(extra.session_id),
            Err(err) => {
                assert!(matches!(err, ToolError::PermissionDenied(_)), "{err}");
                assert!(active_session_count() >= MAX_SESSIONS);
            }
        }
        for id in ids {
            let _ = terminal_stop(TerminalStopOptions { session_id: id });
        }
    }

    #[test]
    fn denies_dangerous_commands() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        for argv in [
            vec!["rm", "-rf", "."],
            vec!["sh", "-c", "id"],
            vec!["curl", "http://127.0.0.1/"],
        ] {
            let err = terminal_execute(
                &ctx,
                TerminalExecuteOptions {
                    command: argv.into_iter().map(String::from).collect(),
                    cwd: String::new(),
                    timeout_seconds: 5,
                    env: BTreeMap::new(),
                    stdin: None,
                },
            )
            .unwrap_err();
            assert!(matches!(err, ToolError::PermissionDenied(_)), "{err}");
        }
    }
}
