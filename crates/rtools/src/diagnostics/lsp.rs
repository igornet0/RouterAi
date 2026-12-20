//! `diagnostics.lsp` — optional Language Server Protocol diagnostics.
//!
//! Spawns a configured LSP server (one per configured server, matched by file
//! extension), performs the JSON-RPC over stdio handshake (`initialize` →
//! `initialized` → `textDocument/didOpen`), requests diagnostics with the pull
//! model (`textDocument/diagnostic`) and falls back to the
//! `textDocument/publishDiagnostics` notification, then shuts the server down.
//!
//! Servers are configured out-of-band (JSON map from file extension to a
//! server definition):
//!
//! ```text
//! ROUTERAI_LSP_SERVERS={"rs": {"command": ["rust-analyzer"], "language_id": "rust"}}
//! ```
//!
//! Every configured command is validated by [`ShellPolicy::for_agent`] (the
//! same allow-list as `exec.*`), runs with a sanitized environment in its own
//! process group, and is killed together with its children on timeout or
//! cancellation.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::context::ToolContext;
use crate::execution::policy::ShellPolicy;
use crate::security::WorkspaceSecurity;

use super::error::DiagError;
use super::errors::{DiagEntry, DiagSummary};

/// Default per-request timeout when none is configured.
pub const DEFAULT_LSP_TIMEOUT_SECS: u64 = 15;
/// Hard cap on the text sent to the server for one file.
pub const MAX_LSP_FILE_BYTES: usize = 1024 * 1024;
/// Hard cap on a single framed message read from the server.
pub const MAX_LSP_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// Hard cap on diagnostics returned for one request.
pub const MAX_LSP_DIAGNOSTICS: usize = 2000;

/// One configured LSP server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LspServerConfig {
    /// Name used in diagnostics `source` and reports.
    pub name: String,
    /// Command plus arguments (argv, no shell). The binary must pass the
    /// agent shell policy allow-list.
    pub command: Vec<String>,
    /// Optional `languageId` for `textDocument/didOpen` (defaults to a value
    /// derived from the extension).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_id: Option<String>,
    /// File extensions (without the dot) routed to this server.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Whether `textDocument/diagnostic` (pull model) is attempted first.
    #[serde(default = "default_true")]
    pub pull: bool,
    /// Per-request timeout in seconds.
    #[serde(default = "default_timeout_secs")]
    pub timeout_seconds: u64,
}

fn default_true() -> bool {
    true
}

fn default_timeout_secs() -> u64 {
    DEFAULT_LSP_TIMEOUT_SECS
}

/// Map of file extension (lower-case, no dot) → LSP server.
pub type LspServerMap = BTreeMap<String, LspServerConfig>;

impl LspServerConfig {
    /// Public JSON view for API responses and settings (the command argv is
    /// not a secret but is only exposed as configured).
    pub fn public_json(&self) -> Value {
        serde_json::json!({
            "name": self.name,
            "command": self.command,
            "language_id": self.language_id,
            "extensions": self.extensions,
            "pull": self.pull,
            "timeout_seconds": self.timeout_seconds,
        })
    }

    /// Parse the `ROUTERAI_LSP_SERVERS` JSON value.
    ///
    /// Accepts either an object mapping extension → server
    /// (`{"rs": {"name": "rust", "command": ["rust-analyzer"]}}`, where `name`
    /// defaults to the command binary) or an object mapping extension → argv
    /// array (`{"rs": ["rust-analyzer"]}`).
    pub fn parse_env_json(raw: &str) -> Result<LspServerMap, String> {
        let value: Value =
            serde_json::from_str(raw).map_err(|e| format!("invalid LSP server JSON: {e}"))?;
        let Value::Object(map) = value else {
            return Err("LSP servers must be a JSON object mapping extensions to servers".into());
        };
        let mut out = LspServerMap::new();
        for (ext, spec) in map {
            let ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
            if ext.is_empty() {
                return Err("LSP server extension must not be empty".into());
            }
            let config = match spec {
                Value::Array(argv) => {
                    let command: Vec<String> = serde_json::from_value(Value::Array(argv))
                        .map_err(|e| format!("invalid LSP command for `{ext}`: {e}"))?;
                    let name = command
                        .first()
                        .map(|c| {
                            Path::new(c)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or(c.as_str())
                                .to_string()
                        })
                        .unwrap_or_default();
                    LspServerConfig {
                        name,
                        command,
                        language_id: None,
                        extensions: Vec::new(),
                        pull: true,
                        timeout_seconds: DEFAULT_LSP_TIMEOUT_SECS,
                    }
                }
                other => serde_json::from_value::<LspServerConfig>(other)
                    .map_err(|e| format!("invalid LSP server for `{ext}`: {e}"))?,
            };
            if config.command.is_empty() {
                return Err(format!("LSP server for `{ext}` has an empty command"));
            }
            if config.name.trim().is_empty() {
                return Err(format!("LSP server for `{ext}` has an empty name"));
            }
            out.insert(ext, config);
        }
        Ok(out)
    }
}

/// Request options for `diagnostics.lsp`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiagLspOptions {
    /// File (or directory: every servable file inside, up to a bound) to check.
    pub path: String,
    /// Optional extension override (e.g. `rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Optional timeout override in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
}

impl Default for DiagLspOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            language: None,
            timeout_seconds: None,
        }
    }
}

/// One file's diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LspFileReport {
    /// Path relative to the workspace when possible.
    pub path: String,
    /// Server name.
    pub server: String,
    /// `"pull"` when `textDocument/diagnostic` answered, `"push"` when the
    /// `publishDiagnostics` notification was used.
    pub mode: String,
    /// Normalized diagnostics.
    pub diagnostics: Vec<DiagEntry>,
}

/// Result of `diagnostics.lsp`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagLspReport {
    /// Diagnostics for every checked file.
    pub files: Vec<LspFileReport>,
    /// Flattened normalized diagnostics.
    pub diagnostics: Vec<DiagEntry>,
    /// Counts per severity.
    pub summary: DiagSummary,
    /// Configured server names (empty when no server is configured).
    pub servers: Vec<String>,
    /// Files skipped because no configured server matches their extension.
    pub skipped: Vec<String>,
}

const MAX_DIRECTORY_FILES: usize = 200;

/// Collect LSP diagnostics for `options.path` using the servers configured
/// through `ROUTERAI_LSP_SERVERS`.
pub fn diag_lsp(ctx: &ToolContext, options: DiagLspOptions) -> Result<DiagLspReport, DiagError> {
    diag_lsp_with_servers(ctx, options, configured_servers())
}

/// Collect LSP diagnostics for `options.path` using an explicit server map.
pub fn diag_lsp_with_servers(
    ctx: &ToolContext,
    options: DiagLspOptions,
    servers: LspServerMap,
) -> Result<DiagLspReport, DiagError> {
    let server_names: Vec<String> = {
        let mut names: Vec<String> = servers.values().map(|s| s.name.clone()).collect();
        names.sort();
        names.dedup();
        names
    };
    let policy = ShellPolicy::for_agent();
    let timeout_override = options
        .timeout_seconds
        .map(|t| Duration::from_secs(t.max(1)));

    let target = if options.path.trim().is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &target)?;
    let mut files: Vec<PathBuf> = Vec::new();
    if root.is_dir() {
        collect_directory(&root, &mut files);
        files.sort();
    } else {
        files.push(root);
    }

    let mut reports = Vec::new();
    let mut all: Vec<DiagEntry> = Vec::new();
    let mut skipped = Vec::new();

    for file in files {
        let Some((ext, server)) = select_server(&servers, &file, options.language.as_deref())
        else {
            skipped.push(relative_display(ctx.workspace(), &file));
            continue;
        };
        let report = diagnose_file(ctx, &policy, server, ext, &file, timeout_override)?;
        for d in &report.diagnostics {
            if all.len() >= MAX_LSP_DIAGNOSTICS {
                break;
            }
            all.push(d.clone());
        }
        reports.push(report);
    }

    let count = |severity: &str| all.iter().filter(|d| d.severity == severity).count() as u64;
    Ok(DiagLspReport {
        files: reports,
        summary: DiagSummary {
            errors: count("error"),
            warnings: count("warning"),
            infos: count("info"),
        },
        servers: server_names,
        skipped,
        diagnostics: all,
    })
}

/// Servers configured through `ROUTERAI_LSP_SERVERS`. Invalid JSON yields an
/// empty map (reported to stderr once by the caller if needed).
pub fn configured_servers() -> LspServerMap {
    match std::env::var("ROUTERAI_LSP_SERVERS") {
        Ok(raw) if !raw.trim().is_empty() => match LspServerConfig::parse_env_json(&raw) {
            Ok(map) => map,
            Err(err) => {
                eprintln!("routerai rtools: ignoring invalid ROUTERAI_LSP_SERVERS: {err}");
                LspServerMap::new()
            }
        },
        _ => LspServerMap::new(),
    }
}

fn collect_directory(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            !p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with('.') || n == "node_modules" || n == "target")
                .unwrap_or(false)
        })
        .collect();
    children.sort();
    for child in children {
        if out.len() >= MAX_DIRECTORY_FILES {
            return;
        }
        if child.is_dir() {
            collect_directory(&child, out);
        } else if child.is_file() {
            out.push(child);
        }
    }
}

fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

fn select_server<'a>(
    servers: &'a LspServerMap,
    file: &Path,
    override_ext: Option<&str>,
) -> Option<(String, &'a LspServerConfig)> {
    let ext = override_ext
        .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
        .or_else(|| extension_of(file))?;
    if let Some(server) = servers.get(&ext) {
        return Some((ext, server));
    }
    servers
        .iter()
        .find(|(_, server)| {
            server
                .extensions
                .iter()
                .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext))
        })
        .map(|(key, server)| (key.clone(), server))
}

fn language_id_for(ext: &str) -> &str {
    match ext {
        "rs" => "rust",
        "ts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "py" => "python",
        "go" => "go",
        "java" => "java",
        "c" | "h" => "c",
        "cpp" | "cc" | "hpp" | "hh" => "cpp",
        "json" => "json",
        "md" => "markdown",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "html" => "html",
        "css" => "css",
        other => other,
    }
}

fn relative_display(workspace: &Path, path: &Path) -> String {
    path.strip_prefix(workspace)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn file_uri(path: &Path) -> Result<String, DiagError> {
    Url::from_file_path(path)
        .map(|u| u.to_string())
        .map_err(|_| {
            DiagError::InvalidArgument(format!("cannot build file URI for {}", path.display()))
        })
}

fn diagnose_file(
    ctx: &ToolContext,
    policy: &ShellPolicy,
    server: &LspServerConfig,
    ext: String,
    file: &Path,
    timeout_override: Option<Duration>,
) -> Result<LspFileReport, DiagError> {
    let workspace = ctx.workspace().to_path_buf();
    let timeout =
        timeout_override.unwrap_or_else(|| Duration::from_secs(server.timeout_seconds.max(1)));
    policy.validate(&server.command, ctx.workspace(), ctx.workspace())?;

    let bytes = std::fs::read(file)?;
    let text = if bytes.len() > MAX_LSP_FILE_BYTES {
        String::from_utf8_lossy(&bytes[..MAX_LSP_FILE_BYTES]).into_owned()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let uri = file_uri(file)?;
    let language_id = server
        .language_id
        .clone()
        .unwrap_or_else(|| language_id_for(&ext).to_string());
    let rel = relative_display(&workspace, file);
    let deadline = Instant::now() + timeout;

    let mut child = spawn_server(policy, server, ctx.workspace())?;
    let mut stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            kill_child(&mut child);
            return Err(DiagError::Io(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "LSP server stdin unavailable",
            )));
        }
    };
    let stdout = child.stdout.take();
    let (tx, rx) = mpsc::channel::<Value>();
    let reader = std::thread::spawn(move || read_loop(stdout, tx));
    let _stderr_drain = drain_stderr(child.stderr.take());

    let result = (|| -> Result<(String, Vec<DiagEntry>), DiagError> {
        // 1. initialize
        let root_uri = file_uri(&workspace).ok();
        let init_id = send_request(
            &mut stdin,
            1,
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root_uri,
                "workspaceFolders": root_uri.map(|u| json!([{ "uri": u, "name": "workspace" }])),
                "capabilities": {
                    "textDocument": {
                        "publishDiagnostics": {},
                        "diagnostic": { "dynamicRegistration": false, "relatedDocumentSupport": false }
                    }
                },
                "clientInfo": { "name": "routerai-rtools", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        let init = wait_response(&rx, init_id, ctx, deadline)?;
        let result = init.get("result").cloned().unwrap_or(Value::Null);
        let has_pull = result
            .get("capabilities")
            .and_then(|c| c.get("diagnosticProvider"))
            .map(|v| !v.is_null())
            .unwrap_or(false);

        // 2. initialized
        send_notification(&mut stdin, "initialized", json!({}))?;

        // 3. didOpen
        send_notification(
            &mut stdin,
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": language_id,
                    "version": 1,
                    "text": text
                }
            }),
        )?;

        // 4. pull diagnostics when the server advertises them, otherwise push.
        if server.pull && has_pull {
            let diag_id = send_request(
                &mut stdin,
                2,
                "textDocument/diagnostic",
                json!({ "textDocument": { "uri": uri } }),
            )?;
            let response = wait_response(&rx, diag_id, ctx, deadline)?;
            if let Some(error) = response.get("error") {
                return Err(DiagError::InvalidArgument(format!(
                    "LSP server `{}` answered textDocument/diagnostic with error: {}",
                    server.name,
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                )));
            }
            let items = response
                .get("result")
                .and_then(|r| r.get("items"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let diags = normalize_items(&items, &server.name, &rel);
            return Ok(("pull".to_string(), diags));
        }

        // Push fallback: wait for publishDiagnostics for this uri (or a
        // diagnostic refresh request) until the deadline.
        let mut items: Option<Vec<Value>> = None;
        while let Some(message) = wait_message(&rx, ctx, deadline)? {
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "textDocument/publishDiagnostics"
                && message
                    .get("params")
                    .and_then(|p| p.get("uri"))
                    .and_then(Value::as_str)
                    == Some(uri.as_str())
            {
                items = Some(
                    message
                        .get("params")
                        .and_then(|p| p.get("diagnostics"))
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                );
                break;
            }
            if method == "workspace/diagnostic/refresh" {
                break;
            }
            // Respond to server→client requests so the server is not blocked.
            if let Some(id) = message.get("id") {
                let reply = json!({ "jsonrpc": "2.0", "id": id, "result": null });
                write_frame(&mut stdin, &reply)?;
            }
        }
        let items = items.ok_or_else(|| {
            DiagError::InvalidArgument(format!(
                "LSP server `{}` did not publish diagnostics in time",
                server.name
            ))
        })?;
        let diags = normalize_items(&items, &server.name, &rel);
        Ok(("push".to_string(), diags))
    })();

    // Best-effort polite shutdown only on success; on timeout, cancellation or
    // an error the server (and its process group) is killed immediately.
    if result.is_ok() {
        drop(stdin);
        let _ = send_shutdown(&mut child);
    } else {
        drop(stdin);
        kill_child(&mut child);
    }
    reader.join().ok();
    let (mode, diagnostics) = result?;
    Ok(LspFileReport {
        path: rel,
        server: server.name.clone(),
        mode,
        diagnostics,
    })
}

fn spawn_server(
    policy: &ShellPolicy,
    server: &LspServerConfig,
    workspace: &Path,
) -> Result<Child, DiagError> {
    let mut cmd = Command::new(&server.command[0]);
    cmd.args(&server.command[1..]);
    cmd.current_dir(workspace);
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.env_clear();
    for (k, v) in std::env::vars_os() {
        let name = k.to_string_lossy();
        if !policy.should_sanitize_env(&name) {
            cmd.env(name.as_ref(), v);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn().map_err(|e| {
        DiagError::Io(std::io::Error::new(
            e.kind(),
            format!("spawn LSP server `{}`: {e}", server.name),
        ))
    })
}

fn kill_child(child: &mut Child) {
    let _ = child.kill();
    #[cfg(unix)]
    if let Ok(pgid) = i32::try_from(child.id()) {
        // SAFETY: `killpg` only signals the process group whose leader we
        // spawned (`process_group(0)`); no memory is accessed. Done after
        // `child.kill()` so the group id is still owned by our child.
        #[allow(unsafe_code)]
        unsafe {
            libc::killpg(pgid, libc::SIGKILL);
        }
    }
    let _ = child.wait();
}

fn drain_stderr(stderr: Option<std::process::ChildStderr>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut stderr) = stderr else {
            return;
        };
        let mut buf = [0u8; 4096];
        // Bound the drain so a noisy server cannot block the pipe forever.
        let mut total = 0usize;
        while total < 64 * 1024 {
            match stderr.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
    })
}

fn read_loop(stdout: Option<std::process::ChildStdout>, tx: mpsc::Sender<Value>) {
    let Some(stdout) = stdout else {
        return;
    };
    let mut reader = BufReader::new(stdout);
    loop {
        match read_frame(&mut reader) {
            Ok(Some(message)) => {
                if tx.send(message).is_err() {
                    break;
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }
}

fn read_frame(reader: &mut impl BufRead) -> std::io::Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let Some(len) = content_length else {
        return Ok(None);
    };
    if len > MAX_LSP_MESSAGE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "LSP message exceeds size cap",
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    match serde_json::from_slice::<Value>(&body) {
        Ok(value) => Ok(Some(value)),
        Err(_) => Ok(Some(Value::Null)),
    }
}

fn write_frame(stdin: &mut impl Write, message: &Value) -> Result<(), DiagError> {
    let body = serde_json::to_vec(message)?;
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len())?;
    stdin.write_all(&body)?;
    stdin.flush()?;
    Ok(())
}

fn send_request(
    stdin: &mut impl Write,
    id: u64,
    method: &str,
    params: Value,
) -> Result<u64, DiagError> {
    write_frame(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
    )?;
    Ok(id)
}

fn send_notification(stdin: &mut impl Write, method: &str, params: Value) -> Result<(), DiagError> {
    write_frame(
        stdin,
        &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
    )
}

fn send_shutdown(child: &mut Child) -> Result<(), DiagError> {
    if let Some(mut stdin) = child.stdin.take() {
        let _ = write_frame(
            &mut stdin,
            &json!({ "jsonrpc": "2.0", "id": 999, "method": "shutdown" }),
        );
        let _ = write_frame(&mut stdin, &json!({ "jsonrpc": "2.0", "method": "exit" }));
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        match child.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    kill_child(child);
    Ok(())
}

fn wait_message(
    rx: &Receiver<Value>,
    ctx: &ToolContext,
    deadline: Instant,
) -> Result<Option<Value>, DiagError> {
    loop {
        if ctx.is_cancelled() {
            return Err(DiagError::PermissionDenied("cancelled".to_string()));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        let slice = (deadline - now).min(Duration::from_millis(50));
        match rx.recv_timeout(slice) {
            Ok(message) if !message.is_null() => return Ok(Some(message)),
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

fn wait_response(
    rx: &Receiver<Value>,
    id: u64,
    ctx: &ToolContext,
    deadline: Instant,
) -> Result<Value, DiagError> {
    while let Some(message) = wait_message(rx, ctx, deadline)? {
        if message.get("id").and_then(Value::as_u64) == Some(id) {
            return Ok(message);
        }
        if message.get("method").is_some() && message.get("id").is_none() {
            // Notification: ignore.
            continue;
        }
    }
    Err(DiagError::InvalidArgument(
        "LSP server did not answer in time".to_string(),
    ))
}

fn severity_name(value: Option<&Value>) -> &'static str {
    match value.and_then(Value::as_u64) {
        Some(1) => "error",
        Some(2) => "warning",
        Some(3) => "info",
        Some(4) => "hint",
        _ => "info",
    }
}

fn normalize_items(items: &[Value], server: &str, rel_path: &str) -> Vec<DiagEntry> {
    let mut out = Vec::new();
    for item in items {
        if out.len() >= MAX_LSP_DIAGNOSTICS {
            break;
        }
        let range = item.get("range");
        let line = range
            .and_then(|r| r.get("start"))
            .and_then(|s| s.get("line"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let column = range
            .and_then(|r| r.get("start"))
            .and_then(|s| s.get("character"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        let code = item.get("code").and_then(|c| match c {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        let message = item
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(DiagEntry {
            path: rel_path.to_string(),
            line,
            column,
            severity: severity_name(item.get("severity")).to_string(),
            source: item
                .get("source")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(server)
                .to_string(),
            code,
            message,
        });
    }
    out
}
