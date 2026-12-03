//! CLI dispatcher — top-level help, domains, `tree` alias, exit codes.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

#[test]
fn help_lists_all_domains() {
    let out = Command::new(bin()).arg("--help").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for domain in [
        "tree",
        "fs",
        "search",
        "code",
        "exec",
        "git",
        "project",
        "diagnostics",
    ] {
        assert!(s.contains(domain), "domain {domain:?} missing in --help");
    }
}

#[test]
fn version_flag_ok() {
    let out = Command::new(bin()).arg("--version").output().unwrap();
    assert!(out.status.success());
}

#[test]
fn fs_help_ok() {
    let out = Command::new(bin()).args(["fs", "--help"]).output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in ["read", "list", "write", "patch", "delete"] {
        assert!(s.contains(sub), "sub {sub:?} missing in `fs --help`");
    }
}

#[test]
fn search_help_ok() {
    let out = Command::new(bin())
        .args(["search", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in ["text", "files", "symbols", "references"] {
        assert!(s.contains(sub), "sub {sub:?} missing in `search --help`");
    }
}

#[test]
fn code_help_ok() {
    let out = Command::new(bin())
        .args(["code", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in ["diff", "analyze", "lint", "format"] {
        assert!(s.contains(sub), "sub {sub:?} missing in `code --help`");
    }
}

#[test]
fn code_diff_help_ok() {
    let out = Command::new(bin())
        .args(["code", "diff", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--base", "--head", "--unified-context", "--max-bytes"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `code diff --help`"
        );
    }
}

#[test]
fn exec_help_ok() {
    let out = Command::new(bin())
        .args(["exec", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in ["command", "build", "test", "check"] {
        assert!(s.contains(sub), "sub {sub:?} missing in `exec --help`");
    }
}

#[test]
fn exec_command_help_ok() {
    let out = Command::new(bin())
        .args(["exec", "command", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--allow-cmd", "--cwd", "--timeout-seconds", "--env"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `exec command --help`"
        );
    }
}

#[test]
fn exec_build_help_ok() {
    let out = Command::new(bin())
        .args(["exec", "build", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--allow-cmd",
        "--kind",
        "--target",
        "--release",
        "--feature",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `exec build --help`"
        );
    }
}

#[test]
fn exec_test_help_ok() {
    let out = Command::new(bin())
        .args(["exec", "test", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--allow-cmd", "--kind", "--filter"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `exec test --help`"
        );
    }
}

#[test]
fn exec_check_help_ok() {
    let out = Command::new(bin())
        .args(["exec", "check", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--allow-cmd", "--check", "--timeout-seconds"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `exec check --help`"
        );
    }
}

#[cfg(unix)]
#[test]
fn exec_command_denied_without_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["exec", "command", "--", "echo", "hi"])
        .arg("--workspace")
        .arg(dir.path())
        .env_remove("RTOOLS_ALLOW_CMDS")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("allowlist"),
        "expected allowlist error, got: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn exec_command_echo_with_allowlist() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["exec", "command", "--allow-cmd", "echo", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .args(["--", "echo", "hi"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["exit_code"], 0);
    assert_eq!(v["stdout"].as_str().unwrap().trim(), "hi");
    assert_eq!(v["timed_out"], false);
}

#[test]
fn git_help_ok() {
    let out = Command::new(bin())
        .args(["git", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in ["status", "diff", "log", "blame", "branch", "commit"] {
        assert!(s.contains(sub), "sub {sub:?} missing in `git --help`");
    }
}

#[test]
fn git_status_help_ok() {
    let out = Command::new(bin())
        .args(["git", "status", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn git_diff_help_ok() {
    let out = Command::new(bin())
        .args(["git", "diff", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--staged", "--base", "--head", "--file", "--max-bytes"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `git diff --help`"
        );
    }
}

#[test]
fn git_log_help_ok() {
    let out = Command::new(bin())
        .args(["git", "log", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--limit",
        "--since",
        "--until",
        "--author",
        "--message-pattern",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `git log --help`"
        );
    }
}

#[test]
fn git_blame_help_ok() {
    let out = Command::new(bin())
        .args(["git", "blame", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--start-line", "--end-line"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `git blame --help`"
        );
    }
}

#[test]
fn git_branch_help_ok() {
    let out = Command::new(bin())
        .args(["git", "branch", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("--name"),
        "flag --name missing in `git branch --help`"
    );
}

#[test]
fn git_commit_help_ok() {
    let out = Command::new(bin())
        .args(["git", "commit", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--message", "--files", "--dry-run"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `git commit --help`"
        );
    }
}

#[test]
fn project_help_ok() {
    let out = Command::new(bin())
        .args(["project", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn fs_write_help_ok() {
    let out = Command::new(bin())
        .args(["fs", "write", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--content", "--mode", "--create-dirs"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `fs write --help`"
        );
    }
}

#[test]
fn fs_patch_help_ok() {
    let out = Command::new(bin())
        .args(["fs", "patch", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--mode",
        "--old-string",
        "--new-string",
        "--expected-content",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `fs patch --help`"
        );
    }
}

#[test]
fn fs_delete_help_ok() {
    let out = Command::new(bin())
        .args(["fs", "delete", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--recursive", "--preview", "--missing-ok"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `fs delete --help`"
        );
    }
}

#[test]
fn fs_read_without_path_is_usage_error() {
    let out = Command::new(bin()).args(["fs", "read"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn exec_command_is_stub_in_p2() {
    let out = Command::new(bin())
        .args(["exec", "command"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn code_analyze_help_ok() {
    let out = Command::new(bin())
        .args(["code", "analyze", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--include", "--max-files", "--no-complexity"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `code analyze --help`"
        );
    }
}

#[test]
fn code_lint_help_ok() {
    let out = Command::new(bin())
        .args(["code", "lint", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--kind", "--timeout-seconds"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `code lint --help`"
        );
    }
}

#[test]
fn code_format_help_ok() {
    let out = Command::new(bin())
        .args(["code", "format", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--kind", "--write", "--timeout-seconds"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `code format --help`"
        );
    }
}

#[test]
fn diagnostics_help_ok() {
    let out = Command::new(bin())
        .args(["diagnostics", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in ["errors", "explain", "health"] {
        assert!(
            s.contains(sub),
            "sub {sub:?} missing in `diagnostics --help`"
        );
    }
}

#[test]
fn diagnostics_errors_help_ok() {
    let out = Command::new(bin())
        .args(["diagnostics", "errors", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--source", "--timeout-seconds"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `diagnostics errors --help`"
        );
    }
}

#[test]
fn diagnostics_explain_help_ok() {
    let out = Command::new(bin())
        .args(["diagnostics", "explain", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("--context-lines"),
        "flag --context-lines missing in `diagnostics explain --help`"
    );
}

#[test]
fn diagnostics_health_help_ok() {
    let out = Command::new(bin())
        .args(["diagnostics", "health", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn project_scan_help_ok() {
    let out = Command::new(bin())
        .args(["project", "scan", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--max-depth",
        "--include",
        "--exclude",
        "--max-file-size",
        "--tokenizer",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `project scan --help`"
        );
    }
}

#[test]
fn project_stats_help_ok() {
    let out = Command::new(bin())
        .args(["project", "stats", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--max-depth",
        "--large-file-threshold",
        "--high-loc-threshold",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `project stats --help`"
        );
    }
}

#[test]
fn project_anomalies_help_ok() {
    let out = Command::new(bin())
        .args(["project", "anomalies", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--max-depth", "--hidden"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `project anomalies --help`"
        );
    }
}

#[test]
fn project_detect_help_ok() {
    let out = Command::new(bin())
        .args(["project", "detect", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("--max-depth"));
}

#[test]
fn project_structure_help_ok() {
    let out = Command::new(bin())
        .args(["project", "structure", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--max-depth", "--rust-modules"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `project structure --help`"
        );
    }
}

#[test]
fn project_dependencies_help_ok() {
    let out = Command::new(bin())
        .args(["project", "dependencies", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--kind", "--with-graph", "--with-cycles"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `project dependencies --help`"
        );
    }
}

#[test]
fn project_symbols_is_stub_in_p3() {
    let out = Command::new(bin())
        .args(["project", "symbols"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn project_tree_is_alias_for_tree() {
    let out = Command::new(bin())
        .args(["project", "tree", "."])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.stdout.is_empty());
}

#[test]
fn tree_still_works() {
    let out = Command::new(bin()).args(["tree", "."]).output().unwrap();
    assert!(out.status.success());
}

#[test]
fn search_symbols_help_ok() {
    let out = Command::new(bin())
        .args(["search", "symbols", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--include", "--kind", "--name-pattern", "--max-symbols"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `search symbols --help`"
        );
    }
}

#[test]
fn search_references_help_ok() {
    let out = Command::new(bin())
        .args(["search", "references", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in ["--include", "--max-results"] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in `search references --help`"
        );
    }
}

#[test]
fn search_symbols_smoke_cli_json() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();
    let out = Command::new(bin())
        .args(["search", "symbols", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let syms = v["symbols"].as_array().unwrap();
    assert!(syms
        .iter()
        .any(|s| s["name"] == "main" && s["kind"] == "fn"));
    assert_eq!(v["method"], "ast");
}

#[test]
fn search_references_smoke_cli_json() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.rs"), "fn foo() {}\nfoo();\n").unwrap();
    let out = Command::new(bin())
        .args(["search", "references", "foo", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["count"].as_u64().unwrap() >= 1);
    assert_eq!(v["method"], "regex");
    assert_eq!(v["truncated"], false);
}

#[test]
fn search_references_smoke_cli_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "foo();\n").unwrap();
    let out = Command::new(bin())
        .args(["search", "references", "foo"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("a.rs:1:1:call:"),
        "expected `a.rs:1:1:call:` line, got: {s:?}"
    );
}

#[test]
fn search_symbols_csv_not_supported() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["search", "symbols", "--format", "csv"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn search_references_ndjson_not_supported() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["search", "references", "foo", "--format", "ndjson"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
