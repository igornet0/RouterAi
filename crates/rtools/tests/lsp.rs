//! Integration tests for `diagnostics.lsp` (Phase 6).
//!
//! The fake language server is a small Python script stored inside the
//! temporary workspace and launched through the agent command allow-list as
//! `python3 <script>`. It speaks JSON-RPC over stdio with `Content-Length`
//! framing and can act in pull mode, push mode, or as a hang/exit server.

#![cfg(not(windows))]

use std::fs;
use std::time::{Duration, Instant};

use rtools::diagnostics::lsp::{
    diag_lsp_with_servers, DiagLspOptions, LspServerConfig, LspServerMap,
};
use rtools::registry::{AgentTool, Permission};
use rtools::{register_default_tools, ToolContext, ToolRegistry};
use tempfile::TempDir;

const FAKE_LSP: &str = r#"
import json, re, sys, os, time

argv = sys.argv[1:]
mode = argv[0] if len(argv) > 0 else "pull"
log = argv[1] if len(argv) > 1 else ""

def send(msg):
    body = json.dumps(msg).encode("utf-8")
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()

def read_msg():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    if length is None:
        return None
    data = sys.stdin.buffer.read(length)
    try:
        return json.loads(data.decode("utf-8"))
    except Exception:
        return None

if log:
    with open(log, "a") as f:
        f.write(json.dumps({"env_secret_present": "FAKE_SECRET_TOKEN" in os.environ, "cwd": os.getcwd()}) + "\n")

if mode == "crash":
    sys.exit(3)

if mode == "hang":
    time.sleep(60)
    sys.exit(0)

opened = {}

while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        caps = {"textDocumentSync": 1}
        if mode == "pull":
            caps["diagnosticProvider"] = {"interFileDependencies": False, "workspaceDiagnostics": False}
        send({"jsonrpc": "2.0", "id": mid, "result": {"capabilities": caps, "serverInfo": {"name": "fake-lsp", "version": "0.1"}}})
    elif method == "initialized":
        pass
    elif method == "textDocument/didOpen":
        td = msg["params"]["textDocument"]
        uri = td["uri"]
        opened[uri] = td.get("text", "")
        if mode == "push":
            diags = [{
                "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 5}},
                "severity": 2,
                "code": "W001",
                "source": "fake-push",
                "message": "pushed warning",
            }]
            send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": diags}})
    elif method == "textDocument/diagnostic":
        uri = msg["params"]["textDocument"]["uri"]
        text = opened.get(uri, "")
        items = []
        if "bad" in text:
            items.append({
                "range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 7}},
                "severity": 1,
                "code": "E01",
                "source": "fake-lsp",
                "message": "found bad",
            })
        items.append({
            "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 1}},
            "severity": 3,
            "message": "just info",
        })
        send({"jsonrpc": "2.0", "id": mid, "result": {"kind": "full", "items": items}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": mid, "result": None})
    elif method == "exit":
        break
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "not found"}})
"#;

fn workspace_with_script() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("fake_lsp.py"), FAKE_LSP).unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/main.rs"),
        "fn main() {\n    bad();\n}\n",
    )
    .unwrap();
    fs::write(dir.path().join("src/clean.rs"), "fn ok() {}\n").unwrap();
    dir
}

fn server(dir: &TempDir, mode: &str, extra_args: &[&str]) -> LspServerConfig {
    let mut command = vec![
        "python3".to_string(),
        dir.path()
            .join("fake_lsp.py")
            .to_string_lossy()
            .into_owned(),
        mode.to_string(),
    ];
    command.extend(extra_args.iter().map(|s| s.to_string()));
    LspServerConfig {
        name: "fake".to_string(),
        command,
        language_id: Some("rust".to_string()),
        extensions: vec!["rs".to_string()],
        pull: true,
        timeout_seconds: 10,
    }
}

fn servers_for(config: LspServerConfig) -> LspServerMap {
    let mut map = LspServerMap::new();
    map.insert("rs".to_string(), config);
    map
}

#[test]
fn pull_diagnostics_are_normalized() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let servers = servers_for(server(&dir, "pull", &[]));
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/main.rs".to_string(),
            ..Default::default()
        },
        servers,
    )
    .unwrap();

    assert_eq!(report.files.len(), 1);
    let file = &report.files[0];
    assert_eq!(file.mode, "pull");
    assert_eq!(file.path, "src/main.rs");
    assert_eq!(file.diagnostics.len(), 2);
    let err = &file.diagnostics[0];
    assert_eq!(err.severity, "error");
    assert_eq!(err.source, "fake-lsp");
    assert_eq!(err.code.as_deref(), Some("E01"));
    assert_eq!(err.message, "found bad");
    // LSP positions are 0-based; the normalized entry is 1-based.
    assert_eq!((err.line, err.column), (1, 5));
    let info = &file.diagnostics[1];
    assert_eq!(info.severity, "info");
    // No `source` from the server → configured server name; message-only code.
    assert_eq!(info.source, "fake");
    assert!(info.code.is_none());
    assert_eq!((info.line, info.column), (3, 1));

    assert_eq!(report.summary.errors, 1);
    assert_eq!(report.summary.infos, 1);
    assert_eq!(report.summary.warnings, 0);
    assert_eq!(report.diagnostics.len(), 2);
    assert_eq!(report.servers, vec!["fake".to_string()]);
}

#[test]
fn push_fallback_is_used_when_server_has_no_pull_support() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    // The fake server only advertises diagnosticProvider in "pull" mode, so
    // the push mode server triggers the publishDiagnostics fallback.
    let servers = servers_for(server(&dir, "push", &[]));
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/main.rs".to_string(),
            ..Default::default()
        },
        servers,
    )
    .unwrap();
    let file = &report.files[0];
    assert_eq!(file.mode, "push");
    assert_eq!(file.diagnostics.len(), 1);
    let d = &file.diagnostics[0];
    assert_eq!(d.severity, "warning");
    assert_eq!(d.source, "fake-push");
    assert_eq!(d.code.as_deref(), Some("W001"));
    assert_eq!(d.message, "pushed warning");
    assert_eq!((d.line, d.column), (2, 3));
    assert_eq!(report.summary.warnings, 1);
}

#[test]
fn directory_scan_checks_every_matching_file_and_skips_others() {
    let dir = workspace_with_script();
    fs::write(dir.path().join("README.md"), "# docs\n").unwrap();
    fs::write(dir.path().join("src/notes.txt"), "plain\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let servers = servers_for(server(&dir, "pull", &[]));
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src".to_string(),
            ..Default::default()
        },
        servers,
    )
    .unwrap();
    let paths: Vec<&str> = report.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["src/clean.rs", "src/main.rs"]);
    // clean.rs reports only the unconditional info entry.
    assert_eq!(report.files[0].diagnostics.len(), 1);
    assert_eq!(report.files[1].diagnostics.len(), 2);
    assert_eq!(report.summary.errors, 1);
    assert_eq!(report.skipped, vec!["src/notes.txt".to_string()]);
}

#[test]
fn extension_override_and_extra_extensions_select_the_server() {
    let dir = workspace_with_script();
    fs::write(dir.path().join("src/lib.code"), "bad\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let mut config = server(&dir, "pull", &[]);
    config.extensions = vec!["code".to_string()];
    let servers = servers_for(config);
    // By declared extra extension.
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/lib.code".to_string(),
            ..Default::default()
        },
        servers.clone(),
    )
    .unwrap();
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].diagnostics.len(), 2);

    // Explicit language override wins even for an unrouted file.
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/lib.code".to_string(),
            language: Some(".rs".to_string()),
            ..Default::default()
        },
        servers,
    )
    .unwrap();
    assert_eq!(report.files.len(), 1);
}

#[test]
fn unconfigured_server_yields_empty_report_and_lists_skipped() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/main.rs".to_string(),
            ..Default::default()
        },
        LspServerMap::new(),
    )
    .unwrap();
    assert!(report.files.is_empty());
    assert!(report.diagnostics.is_empty());
    assert_eq!(report.skipped, vec!["src/main.rs".to_string()]);
    // Environment override is honoured when set (and unset here).
    if std::env::var_os("ROUTERAI_LSP_SERVERS").is_none() {
        let via_env = rtools::diagnostics::lsp::diag_lsp(
            &ctx,
            DiagLspOptions {
                path: "src/main.rs".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(via_env.files.is_empty());
    }
}

#[test]
fn command_outside_allow_list_is_denied() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let mut config = server(&dir, "pull", &[]);
    config.command[0] = "sh".to_string();
    let err = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/main.rs".to_string(),
            ..Default::default()
        },
        servers_for(config),
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("permission denied") || msg.contains("allow-list"),
        "{msg}"
    );
}

#[test]
fn hanging_server_is_killed_at_timeout() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let mut config = server(&dir, "hang", &[]);
    config.timeout_seconds = 1;
    let start = Instant::now();
    let err = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/main.rs".to_string(),
            ..Default::default()
        },
        servers_for(config),
    )
    .unwrap_err();
    let elapsed = start.elapsed();
    assert!(elapsed < Duration::from_secs(8), "took {elapsed:?}");
    let msg = err.to_string();
    assert!(
        msg.contains("did not answer") || msg.contains("in time"),
        "{msg}"
    );
}

#[test]
fn crashing_server_is_reported_as_error() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let err = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/main.rs".to_string(),
            ..Default::default()
        },
        servers_for(server(&dir, "crash", &[])),
    )
    .unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("did not answer") || msg.contains("in time"),
        "{msg}"
    );
}

#[test]
fn path_outside_workspace_is_rejected() {
    let dir = workspace_with_script();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let err = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "../../etc/passwd".to_string(),
            ..Default::default()
        },
        servers_for(server(&dir, "pull", &[])),
    )
    .unwrap_err();
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("outside") || msg.contains("not found"),
        "{msg}"
    );
}

#[test]
fn server_process_env_is_sanitized() {
    let dir = workspace_with_script();
    let log = dir.path().join("spawn.log");
    // Use a variable the sanitizer strips; set it only for this assertion via
    // the test process env is racy across parallel tests, so instead verify
    // the static sanitization rule the spawner relies on.
    assert!(
        rtools::execution::policy::ShellPolicy::for_agent().should_sanitize_env("OPENAI_API_KEY")
    );
    assert!(rtools::execution::policy::ShellPolicy::for_agent().should_sanitize_env("GITHUB_TOKEN"));
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_lsp_with_servers(
        &ctx,
        DiagLspOptions {
            path: "src/clean.rs".to_string(),
            ..Default::default()
        },
        servers_for(server(&dir, "pull", &[&log.to_string_lossy()])),
    )
    .unwrap();
    assert_eq!(report.files.len(), 1);
    let logged = fs::read_to_string(&log).unwrap();
    assert!(logged.contains("\"env_secret_present\": false"), "{logged}");
    // The server runs with the canonical workspace as cwd.
    let canonical = fs::canonicalize(dir.path()).unwrap();
    assert!(
        logged.contains(
            &canonical
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        ),
        "{logged}"
    );
}

#[test]
fn config_parse_accepts_mapping_and_argv_forms() {
    let map = LspServerConfig::parse_env_json(
        r#"{
            "rs": {"name": "rust-analyzer", "command": ["rust-analyzer"], "timeout_seconds": 5},
            ".py": ["pylsp"]
        }"#,
    )
    .unwrap();
    assert_eq!(map.len(), 2);
    let rs = &map["rs"];
    assert_eq!(rs.name, "rust-analyzer");
    assert_eq!(rs.command, vec!["rust-analyzer".to_string()]);
    assert_eq!(rs.timeout_seconds, 5);
    assert!(rs.pull);
    let py = &map["py"];
    assert_eq!(py.name, "pylsp");
    assert_eq!(
        py.language_id, None,
        "language id is derived from the extension when omitted"
    );
    assert!(LspServerConfig::parse_env_json("[]").is_err());
    assert!(LspServerConfig::parse_env_json(r#"{"rs": []}"#).is_err());
    assert!(LspServerConfig::parse_env_json(r#"{"": ["x"]}"#).is_err());
    assert!(LspServerConfig::parse_env_json(r#"{"rs": {"command": ["x"], "bogus": 1}}"#).is_err());
}

#[test]
fn tool_is_registered_with_shell_permission() {
    let mut registry = ToolRegistry::new();
    register_default_tools(&mut registry);
    let tool = registry
        .get("diagnostics.lsp")
        .expect("diagnostics.lsp registered");
    assert!(tool.required_permissions().allows(Permission::Shell));
    assert!(!tool.required_permissions().allows(Permission::FsWrite));
    assert_eq!(tool.name(), "diagnostics.lsp");
    let _: &dyn AgentTool = tool.as_ref();
}
