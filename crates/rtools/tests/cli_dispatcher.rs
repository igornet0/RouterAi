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

// --- PR-6 (D2): `fs tree` hint ---

#[test]
fn fs_help_mentions_tree_hint() {
    let out = Command::new(bin()).args(["fs", "--help"]).output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("rtools tree"),
        "fs --help should hint at `rtools tree`, got: {s}"
    );
    assert!(
        s.contains("Exit codes:"),
        "fs --help should include the exit-code legend, got: {s}"
    );
}

// --- PR-7 (D5): unified `-I/--exclude` on search files/symbols/references ---

#[test]
fn search_help_mentions_exclude_flag() {
    for sub in ["files", "symbols", "references"] {
        let out = Command::new(bin())
            .args(["search", sub, "--help"])
            .output()
            .unwrap();
        assert!(out.status.success(), "search {sub} --help failed");
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(
            s.contains("--exclude"),
            "search {sub} --help should mention --exclude, got: {s}"
        );
        assert!(
            s.contains("-I"),
            "search {sub} --help should mention -I short flag, got: {s}"
        );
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
fn exclude_help_documents_contract_for_all_filtered_commands() {
    for args in [
        &["search", "text", "--help"][..],
        &["search", "files", "--help"][..],
        &["search", "symbols", "--help"][..],
        &["search", "references", "--help"][..],
        &["tree", "--help"][..],
        &["fs", "list", "--help"][..],
    ] {
        let out = Command::new(bin()).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?} --help failed");
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(
            s.contains("EXCLUDE (`-I/--exclude <REGEX>`, repeatable)"),
            "{args:?} --help should document the EXCLUDE contract, got: {s}"
        );
        assert!(
            s.contains("case-sensitive") && s.contains("(?i)"),
            "{args:?} --help should document regex case semantics, got: {s}"
        );
        assert!(
            s.contains("Windows PowerShell"),
            "{args:?} --help should include Windows shell-escaping guidance, got: {s}"
        );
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
    for sub in [
        "status",
        "diff",
        "log",
        "blame",
        "branch",
        "commit",
        "github",
        "repo",
        "issue",
        "milestone",
        "label",
        "pr",
    ] {
        assert!(s.contains(sub), "sub {sub:?} missing in `git --help`");
    }
    assert!(
        s.contains("--repo <OWNER/REPO>"),
        "global --repo flag missing in `git --help`, got: {s}"
    );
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
    for flag in [
        "--name",
        "--workspace",
        "config",
        "create",
        "checkout",
        "rename",
        "delete",
        "track",
        "publish",
        "BRANCH MANAGEMENT",
    ] {
        assert!(s.contains(flag), "`{flag}` missing in `git branch --help`");
    }
}

#[test]
fn git_merge_help_ok() {
    let out = Command::new(bin())
        .args(["git", "merge", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--apply",
        "--commit",
        "--yes",
        "--dry-run",
        "--json",
        "--ci",
        "--ci-on-fail",
        "--abort",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag} missing in `git merge --help`"
        );
    }
}

#[test]
fn git_ci_help_ok() {
    let out = Command::new(bin())
        .args(["git", "ci", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for needle in [
        "list",
        "run",
        "plan",
        "history",
        "report",
        "init",
        "--yes",
        "--trust",
        "--format",
        "--json",
        "--workspace",
    ] {
        assert!(s.contains(needle), "{needle:?} missing in `git ci --help`");
    }
    let run_help = Command::new(bin())
        .args(["git", "ci", "run", "--help"])
        .output()
        .unwrap();
    assert!(run_help.status.success());
    let s = String::from_utf8_lossy(&run_help.stdout);
    for flag in [
        "--jobs",
        "--fail-fast",
        "--offline",
        "--verbose",
        "--dry-run",
        "--yes",
        "--trust",
        "--stage",
        "--stages",
        "--label",
        "--json",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag} missing in `git ci run --help`"
        );
    }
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

// --- FEATURE-01: `project symbols` (was a P3 stub in 0.1.7) ---

fn write_symbol_fixture(dir: &std::path::Path) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub fn alpha() -> u32 { 1 }\nstruct Beta;\nimpl Beta { fn gamma(&self) {} }\n",
    )
    .unwrap();
}

#[test]
fn project_symbols_lists_symbols() {
    let dir = tempfile::tempdir().unwrap();
    write_symbol_fixture(dir.path());
    let out = Command::new(bin())
        .args(["project", "symbols", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["symbols"]
        .as_array()
        .expect("symbols array")
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    for expected in ["alpha", "Beta", "gamma"] {
        assert!(names.contains(&expected), "missing {expected}: {names:?}");
    }
    assert_eq!(v["method"], "ast");
}

#[test]
fn project_symbols_filters_and_rejects_csv() {
    let dir = tempfile::tempdir().unwrap();
    write_symbol_fixture(dir.path());
    let out = Command::new(bin())
        .args(["project", "symbols", "alpha", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let syms = v["symbols"].as_array().unwrap();
    assert_eq!(syms.len(), 1, "exact-name filter: {syms:?}");
    assert_eq!(syms[0]["name"], "alpha");

    let out = Command::new(bin())
        .args(["project", "symbols", "--format", "csv"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "csv must be rejected for project symbols (text/json only)"
    );
}

#[test]
fn fs_search_delegates_to_search_text() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello world\n").unwrap();
    let out = Command::new(bin())
        .args(["fs", "search", "hello", "--format", "json", "--quiet"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let matches = v["matches"].as_array().expect("matches array");
    assert!(
        matches.iter().any(|r| r["path"] == "a.txt"),
        "fs search should return search text matches: {v}"
    );
    // --quiet suppresses the deprecation warning.
    assert!(
        out.stderr.is_empty(),
        "quiet should suppress warning: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn code_lint_help_documents_deny_warnings() {
    let out = Command::new(bin())
        .args(["code", "lint", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("--deny-warnings"),
        "flag --deny-warnings missing in `code lint --help`: {s}"
    );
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

// --- PR-1 regression tests (C4 / D1 / D3 / A4) ---

#[test]
fn top_level_help_documents_exit_codes() {
    let out = Command::new(bin()).arg("--help").output().unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Exit codes:"), "missing legend in --help:\n{s}");
    for line in ["  0 ", "  1 ", "  2 "] {
        assert!(s.contains(line), "missing {line:?} in --help:\n{s}");
    }
}

#[test]
fn fs_search_warns_and_exits_zero() {
    let out = Command::new(bin())
        .args(["fs", "search", "foo"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "expected exit 0, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("warning"), "expected warning, got: {s}");
    assert!(s.contains("deprecated"), "expected 'deprecated', got: {s}");
    assert!(
        s.contains("rtools search text"),
        "expected migration hint, got: {s}"
    );
}

#[test]
fn exec_command_help_documents_shell_policy() {
    let out = Command::new(bin())
        .args(["exec", "command", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for fragment in ["ShellPolicy", "allowlist", "denylist", "workspace"] {
        assert!(
            s.contains(fragment),
            "missing {fragment:?} in `exec command --help`:\n{s}"
        );
    }
    assert!(
        s.contains("Exit codes:"),
        "exec command --help missing exit codes:\n{s}"
    );
}

#[cfg(unix)]
#[test]
fn test_exec_propagates_exit_code() {
    // BUG-04: a non-zero child exit code must be reflected in the CLI exit
    // code (both text and JSON output), while the report is still printed.
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["exec", "command", "--allow-cmd", "sh"])
        .arg("--workspace")
        .arg(dir.path())
        .args(["--", "sh", "-c", "exit 3"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("exit: 3"), "stdout: {stdout}");

    let out = Command::new(bin())
        .args(["exec", "command", "--allow-cmd", "sh", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .args(["--", "sh", "-c", "exit 7"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["exit_code"], 7);

    // Timeout maps to 124.
    let out = Command::new(bin())
        .args([
            "exec",
            "command",
            "--allow-cmd",
            "sh",
            "--timeout-seconds",
            "1",
            "--format",
            "json",
        ])
        .arg("--workspace")
        .arg(dir.path())
        .args(["--", "sh", "-c", "sleep 10"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(124));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["timed_out"], true);
}

#[cfg(unix)]
#[test]
fn exec_command_csv_uses_specific_message() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["exec", "command", "--format", "csv", "--allow-cmd", "echo"])
        .arg("--workspace")
        .arg(dir.path())
        .args(["--", "echo", "hi"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(
        s.contains("--format csv is not supported for `exec command`"),
        "got: {s}"
    );
}

#[test]
fn fs_write_csv_uses_specific_message() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(bin())
        .args(["fs", "write", "a.txt", "--content", "x", "--format", "csv"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(
        s.contains("--format csv is not supported for `fs write`"),
        "got: {s}"
    );
}

// --- PR-4 regression tests (B1 / B2 / D4) ---

#[test]
fn search_help_documents_include_defaults() {
    // search text
    let out = Command::new(bin())
        .args(["search", "text", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("INCLUDE"), "search text --help missing INCLUDE");
    assert!(
        s.contains("no default"),
        "search text --help should note no default include"
    );

    // search symbols
    let out = Command::new(bin())
        .args(["search", "symbols", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("INCLUDE"));
    assert!(
        s.contains("*.rs"),
        "search symbols --help should mention *.rs"
    );
    assert!(s.contains("*.tsx"));

    // search references
    let out = Command::new(bin())
        .args(["search", "references", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("INCLUDE"));
    assert!(s.contains("no default"));
    assert!(s.contains("--include-strings"));

    // search files
    let out = Command::new(bin())
        .args(["search", "files", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("FILTERS") || s.contains("implicit"),
        "search files --help should document filter behavior, got: {s}"
    );
}

#[test]
fn search_symbols_json_is_deterministic_across_runs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn zeta() {}\nfn alpha() {}\n").unwrap();
    std::fs::write(dir.path().join("b.py"), "def beta():\n    pass\n").unwrap();
    let run = || {
        Command::new(bin())
            .args(["search", "symbols", "--format", "json"])
            .arg("--workspace")
            .arg(dir.path())
            .output()
            .unwrap()
    };
    let o1 = run();
    let o2 = run();
    assert!(o1.status.success());
    assert!(o2.status.success());
    assert_eq!(
        o1.stdout, o2.stdout,
        "search symbols JSON must be byte-identical across runs"
    );
}

#[test]
fn search_references_include_strings_flag_works() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.py"), "foo()\nmsg = \"foo is here\"\n").unwrap();

    let out = Command::new(bin())
        .args(["search", "references", "foo", "--format", "json"])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1, "default skips string matches");

    let out2 = Command::new(bin())
        .args([
            "search",
            "references",
            "foo",
            "--include-strings",
            "--format",
            "json",
        ])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out2.status.success());
    let v2: serde_json::Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(v2["count"], 2, "--include-strings keeps string matches");
}

// --- PR-3 regression tests (A1 / C1) ---

#[test]
fn search_symbols_help_mentions_positional_symbol() {
    let out = Command::new(bin())
        .args(["search", "symbols", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.contains("SYMBOL"),
        "help should mention SYMBOL positional, got: {s}"
    );
    assert!(
        s.contains("--name-pattern"),
        "help should mention --name-pattern, got: {s}"
    );
    assert!(
        s.contains("Exit codes:"),
        "help should include the exit-code legend, got: {s}"
    );
}

#[test]
fn search_symbols_positional_symbol_exact() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lib.rs"),
        "fn cmd_scan() {}\nfn cmd_scan_all() {}\nfn other() {}\n",
    )
    .unwrap();
    let out = Command::new(bin())
        .args(["search", "symbols", "cmd_scan", "--format", "json"])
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
    assert_eq!(syms.len(), 1, "exact match expected, got: {syms:?}");
    assert_eq!(syms[0]["name"], "cmd_scan");
}

#[test]
fn search_symbols_positional_symbol_with_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "fn target() {}\n").unwrap();
    std::fs::write(dir.path().join("b.rs"), "fn target() {}\n").unwrap();
    let out = Command::new(bin())
        .args(["search", "symbols", "target", "src", "--format", "json"])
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
    assert_eq!(syms.len(), 1);
    assert_eq!(syms[0]["path"], "src/a.rs");
}

#[test]
fn search_symbols_positional_ignored_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "fn foo() {}\nfn bar() {}\n").unwrap();
    let out = Command::new(bin())
        .args([
            "search",
            "symbols",
            "foo",
            "--name-pattern",
            "^b",
            "--format",
            "json",
        ])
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
    assert_eq!(syms.len(), 1);
    assert_eq!(syms[0]["name"], "bar");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning"),
        "expected warning, got: {stderr}"
    );
    assert!(
        stderr.contains("name-pattern"),
        "expected 'name-pattern' in warning, got: {stderr}"
    );
    assert!(
        stderr.contains("SYMBOL"),
        "expected 'SYMBOL' in warning, got: {stderr}"
    );
}

#[test]
fn search_symbols_quiet_silences_warning() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "fn foo() {}\n").unwrap();
    let out = Command::new(bin())
        .args([
            "search",
            "symbols",
            "foo",
            "--name-pattern",
            "^f",
            "--quiet",
            "--format",
            "json",
        ])
        .arg("--workspace")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("warning"),
        "expected no warning under --quiet, got: {stderr}"
    );
}

// --- PR-5 (B4/E1/E2): help snapshots + arg-parsing fuzz ---

/// Snapshot the `--help` output of a leaf subcommand.
///
/// - Missing file → bootstrap (create the snapshot and pass).
/// - File present, matches → pass.
/// - File present, differs → fail with the exact regen command.
///
/// Regenerate all snapshots with:
///
/// ```text
/// RTOOLS_UPDATE_SNAPSHOTS=1 cargo test -p rtools --test cli_dispatcher
/// ```
fn assert_help_snapshot(test_name: &str, args: &[&str]) {
    let out = Command::new(bin())
        .args(args)
        .arg("--help")
        .env("COLUMNS", "100")
        // Clap renders `[env: VAR=<value>]` in help output. Hosted CI runners
        // (GitHub Actions, GitLab) export GITHUB_API_URL pointing at their own
        // instance, which would leak into snapshots that were generated on a
        // developer machine. Strip it so the output is deterministic.
        .env_remove("GITHUB_API_URL")
        .output()
        .expect("spawn rtools --help");
    assert!(
        out.status.success(),
        "`rtools {} --help` exited non-zero\nstderr: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    let actual = String::from_utf8_lossy(&out.stdout).into_owned();

    let snapdir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots");
    let path = snapdir.join(format!("{test_name}.txt"));
    let update = std::env::var_os("RTOOLS_UPDATE_SNAPSHOTS").is_some();
    let existing = std::fs::read_to_string(&path).ok();

    match existing {
        Some(expected) if !update => {
            if expected != actual {
                panic!(
                    "help snapshot mismatch for `{test_name}` ({args:?})\n\
                     snapshot: {}\n\
                     regenerate with:\n  \
                     RTOOLS_UPDATE_SNAPSHOTS=1 cargo test -p rtools --test cli_dispatcher\n\n\
                     --- expected ---\n{expected}\n--- actual ---\n{actual}",
                    path.display(),
                );
            }
        }
        _ => {
            std::fs::create_dir_all(&snapdir).expect("create snapshots dir");
            std::fs::write(&path, &actual).expect("write snapshot");
            eprintln!("created help snapshot: {}", path.display());
        }
    }
}

macro_rules! snapshot_help {
    ($name:ident, [$($arg:expr),* $(,)?]) => {
        #[test]
        fn $name() {
            assert_help_snapshot(stringify!($name), &[$($arg),*]);
        }
    };
}

snapshot_help!(help_fs_read, ["fs", "read"]);
snapshot_help!(help_fs_list, ["fs", "list"]);
snapshot_help!(help_fs_write, ["fs", "write"]);
snapshot_help!(help_fs_patch, ["fs", "patch"]);
snapshot_help!(help_fs_delete, ["fs", "delete"]);
// FEATURE-02: deprecated alias delegating to `search text`.
snapshot_help!(help_fs_search, ["fs", "search"]);

snapshot_help!(help_search_text, ["search", "text"]);
snapshot_help!(help_search_files, ["search", "files"]);
snapshot_help!(help_search_symbols, ["search", "symbols"]);
snapshot_help!(help_search_references, ["search", "references"]);

snapshot_help!(help_tree, ["tree"]);

snapshot_help!(help_code_diff, ["code", "diff"]);
snapshot_help!(help_code_analyze, ["code", "analyze"]);
snapshot_help!(help_code_lint, ["code", "lint"]);
snapshot_help!(help_code_format, ["code", "format"]);

snapshot_help!(help_exec_command, ["exec", "command"]);
snapshot_help!(help_exec_build, ["exec", "build"]);
snapshot_help!(help_exec_test, ["exec", "test"]);
snapshot_help!(help_exec_check, ["exec", "check"]);

snapshot_help!(help_git, ["git"]);
snapshot_help!(help_git_status, ["git", "status"]);
snapshot_help!(help_git_diff, ["git", "diff"]);
snapshot_help!(help_git_log, ["git", "log"]);
snapshot_help!(help_git_blame, ["git", "blame"]);
snapshot_help!(help_git_branch, ["git", "branch"]);
snapshot_help!(help_git_branch_list, ["git", "branch", "list"]);
snapshot_help!(help_git_branch_view, ["git", "branch", "view"]);
snapshot_help!(help_git_branch_config, ["git", "branch", "config"]);
snapshot_help!(
    help_git_branch_config_discover,
    ["git", "branch", "config", "discover"]
);
snapshot_help!(
    help_git_branch_config_generate,
    ["git", "branch", "config", "generate"]
);
snapshot_help!(
    help_git_branch_config_import_legacy,
    ["git", "branch", "config", "import-legacy"]
);
snapshot_help!(
    help_git_branch_config_check,
    ["git", "branch", "config", "check"]
);
snapshot_help!(
    help_git_branch_config_show,
    ["git", "branch", "config", "show"]
);
snapshot_help!(help_git_branch_validate, ["git", "branch", "validate"]);
snapshot_help!(help_git_branch_diff, ["git", "branch", "diff"]);
snapshot_help!(help_git_branch_sync, ["git", "branch", "sync"]);
snapshot_help!(help_git_branch_restore, ["git", "branch", "restore"]);
snapshot_help!(help_git_branch_backups, ["git", "branch", "backups"]);
snapshot_help!(help_git_branch_create, ["git", "branch", "create"]);
snapshot_help!(help_git_branch_checkout, ["git", "branch", "checkout"]);
snapshot_help!(help_git_branch_rename, ["git", "branch", "rename"]);
snapshot_help!(help_git_branch_delete, ["git", "branch", "delete"]);
snapshot_help!(help_git_branch_track, ["git", "branch", "track"]);
snapshot_help!(help_git_branch_publish, ["git", "branch", "publish"]);
snapshot_help!(help_git_merge, ["git", "merge"]);
snapshot_help!(help_git_ci, ["git", "ci"]);
snapshot_help!(help_git_ci_list, ["git", "ci", "list"]);
snapshot_help!(help_git_ci_run, ["git", "ci", "run"]);
snapshot_help!(help_git_ci_plan, ["git", "ci", "plan"]);
snapshot_help!(help_git_ci_history, ["git", "ci", "history"]);
snapshot_help!(help_git_ci_report, ["git", "ci", "report"]);
snapshot_help!(help_git_ci_init, ["git", "ci", "init"]);
snapshot_help!(help_git_changes, ["git", "changes"]);
snapshot_help!(help_git_commit, ["git", "commit"]);
snapshot_help!(help_git_github, ["git", "github"]);
snapshot_help!(help_git_github_check, ["git", "github", "check"]);
snapshot_help!(help_git_repo, ["git", "repo"]);
snapshot_help!(help_git_repo_info, ["git", "repo", "info"]);
snapshot_help!(help_git_repo_url, ["git", "repo", "url"]);
snapshot_help!(help_git_issue, ["git", "issue"]);
snapshot_help!(help_git_issue_list, ["git", "issue", "list"]);
snapshot_help!(help_git_issue_view, ["git", "issue", "view"]);
snapshot_help!(help_git_issue_create, ["git", "issue", "create"]);
snapshot_help!(help_git_issue_edit, ["git", "issue", "edit"]);
snapshot_help!(help_git_issue_close, ["git", "issue", "close"]);
snapshot_help!(help_git_issue_reopen, ["git", "issue", "reopen"]);
snapshot_help!(help_git_issue_search, ["git", "issue", "search"]);
snapshot_help!(help_git_issue_comment, ["git", "issue", "comment"]);
snapshot_help!(help_git_issue_comments, ["git", "issue", "comments"]);
snapshot_help!(help_git_issue_label, ["git", "issue", "label"]);
snapshot_help!(help_git_issue_unlabel, ["git", "issue", "unlabel"]);
snapshot_help!(help_git_issue_assign, ["git", "issue", "assign"]);
snapshot_help!(help_git_issue_unassign, ["git", "issue", "unassign"]);
snapshot_help!(help_git_issue_labels, ["git", "issue", "labels"]);
snapshot_help!(help_git_milestone, ["git", "milestone"]);
snapshot_help!(help_git_milestone_list, ["git", "milestone", "list"]);
snapshot_help!(help_git_milestone_view, ["git", "milestone", "view"]);
snapshot_help!(help_git_milestone_create, ["git", "milestone", "create"]);
snapshot_help!(help_git_milestone_edit, ["git", "milestone", "edit"]);
snapshot_help!(help_git_milestone_delete, ["git", "milestone", "delete"]);
snapshot_help!(help_git_label, ["git", "label"]);
snapshot_help!(help_git_label_list, ["git", "label", "list"]);
snapshot_help!(help_git_label_view, ["git", "label", "view"]);
snapshot_help!(help_git_label_create, ["git", "label", "create"]);
snapshot_help!(help_git_label_edit, ["git", "label", "edit"]);
snapshot_help!(help_git_label_delete, ["git", "label", "delete"]);
snapshot_help!(help_git_pr, ["git", "pr"]);
snapshot_help!(help_git_pr_list, ["git", "pr", "list"]);
snapshot_help!(help_git_pr_view, ["git", "pr", "view"]);
snapshot_help!(help_git_pr_diff, ["git", "pr", "diff"]);
snapshot_help!(help_git_pr_commits, ["git", "pr", "commits"]);
snapshot_help!(help_git_pr_files, ["git", "pr", "files"]);
snapshot_help!(help_git_pr_create, ["git", "pr", "create"]);
snapshot_help!(help_git_pr_edit, ["git", "pr", "edit"]);
snapshot_help!(help_git_pr_close, ["git", "pr", "close"]);
snapshot_help!(help_git_pr_reopen, ["git", "pr", "reopen"]);
snapshot_help!(help_git_pr_ready, ["git", "pr", "ready"]);
snapshot_help!(help_git_pr_draft, ["git", "pr", "draft"]);
snapshot_help!(help_git_pr_reviews, ["git", "pr", "reviews"]);
snapshot_help!(help_git_pr_review, ["git", "pr", "review"]);
snapshot_help!(help_git_pr_checks, ["git", "pr", "checks"]);
snapshot_help!(help_git_pr_status, ["git", "pr", "status"]);
snapshot_help!(help_git_pr_merge, ["git", "pr", "merge"]);

snapshot_help!(help_git_actions, ["git", "actions"]);
snapshot_help!(help_git_actions_workflows, ["git", "actions", "workflows"]);
// FEATURE-03: `git actions list` is a short alias (same flags as `workflows`).
snapshot_help!(help_git_actions_list, ["git", "actions", "list"]);
snapshot_help!(help_git_actions_workflow, ["git", "actions", "workflow"]);
snapshot_help!(
    help_git_actions_workflow_list,
    ["git", "actions", "workflow", "list"]
);
snapshot_help!(
    help_git_actions_workflow_view,
    ["git", "actions", "workflow", "view"]
);
snapshot_help!(
    help_git_actions_workflow_enable,
    ["git", "actions", "workflow", "enable"]
);
snapshot_help!(
    help_git_actions_workflow_disable,
    ["git", "actions", "workflow", "disable"]
);
snapshot_help!(help_git_actions_runs, ["git", "actions", "runs"]);
snapshot_help!(help_git_actions_run, ["git", "actions", "run"]);
snapshot_help!(help_git_actions_run_view, ["git", "actions", "run", "view"]);
snapshot_help!(
    help_git_actions_run_rerun,
    ["git", "actions", "run", "rerun"]
);
snapshot_help!(
    help_git_actions_run_rerun_failed,
    ["git", "actions", "run", "rerun-failed"]
);
snapshot_help!(
    help_git_actions_run_cancel,
    ["git", "actions", "run", "cancel"]
);
snapshot_help!(
    help_git_actions_run_delete,
    ["git", "actions", "run", "delete"]
);
snapshot_help!(
    help_git_actions_run_trigger,
    ["git", "actions", "run", "trigger"]
);
snapshot_help!(help_git_actions_jobs, ["git", "actions", "jobs"]);
snapshot_help!(help_git_actions_job, ["git", "actions", "job"]);
snapshot_help!(help_git_actions_job_view, ["git", "actions", "job", "view"]);
snapshot_help!(help_git_actions_job_logs, ["git", "actions", "job", "logs"]);
snapshot_help!(help_git_actions_secrets, ["git", "actions", "secrets"]);
snapshot_help!(
    help_git_actions_secrets_list,
    ["git", "actions", "secrets", "list"]
);
snapshot_help!(
    help_git_actions_secrets_set,
    ["git", "actions", "secrets", "set"]
);
snapshot_help!(
    help_git_actions_secrets_delete,
    ["git", "actions", "secrets", "delete"]
);
snapshot_help!(help_git_actions_variables, ["git", "actions", "variables"]);
snapshot_help!(
    help_git_actions_variables_list,
    ["git", "actions", "variables", "list"]
);
snapshot_help!(
    help_git_actions_variables_set,
    ["git", "actions", "variables", "set"]
);
snapshot_help!(
    help_git_actions_variables_delete,
    ["git", "actions", "variables", "delete"]
);
snapshot_help!(help_git_actions_diagnose, ["git", "actions", "diagnose"]);

snapshot_help!(help_git_tag, ["git", "tag"]);
snapshot_help!(help_git_tag_list, ["git", "tag", "list"]);
snapshot_help!(help_git_tag_view, ["git", "tag", "view"]);
snapshot_help!(help_git_tag_create, ["git", "tag", "create"]);
snapshot_help!(help_git_tag_delete, ["git", "tag", "delete"]);

snapshot_help!(help_git_release, ["git", "release"]);
snapshot_help!(help_git_release_list, ["git", "release", "list"]);
snapshot_help!(help_git_release_latest, ["git", "release", "latest"]);
snapshot_help!(help_git_release_view, ["git", "release", "view"]);
snapshot_help!(help_git_release_create, ["git", "release", "create"]);
snapshot_help!(help_git_release_edit, ["git", "release", "edit"]);
snapshot_help!(help_git_release_delete, ["git", "release", "delete"]);
snapshot_help!(help_git_release_assets, ["git", "release", "assets"]);
snapshot_help!(help_git_release_upload, ["git", "release", "upload"]);
snapshot_help!(help_git_release_download, ["git", "release", "download"]);
snapshot_help!(help_git_release_asset, ["git", "release", "asset"]);
snapshot_help!(
    help_git_release_asset_delete,
    ["git", "release", "asset", "delete"]
);
snapshot_help!(help_git_release_notes, ["git", "release", "notes"]);
snapshot_help!(
    help_git_release_notes_generate,
    ["git", "release", "notes", "generate"]
);
snapshot_help!(help_git_release_validate, ["git", "release", "validate"]);

snapshot_help!(help_project_scan, ["project", "scan"]);
snapshot_help!(help_project_stats, ["project", "stats"]);
snapshot_help!(help_project_anomalies, ["project", "anomalies"]);
snapshot_help!(help_project_detect, ["project", "detect"]);
snapshot_help!(help_project_structure, ["project", "structure"]);
snapshot_help!(help_project_dependencies, ["project", "dependencies"]);
// FEATURE-01: symbol index wrapper (same flags as `search symbols`).
snapshot_help!(help_project_symbols, ["project", "symbols"]);

snapshot_help!(help_diagnostics_errors, ["diagnostics", "errors"]);
snapshot_help!(help_diagnostics_explain, ["diagnostics", "explain"]);
snapshot_help!(help_diagnostics_health, ["diagnostics", "health"]);

#[test]
fn arg_parsing_fuzz_usage_errors() {
    // E2: every case must be a usage error (exit 2) with the expected
    // fragment on stderr — never a panic, never a runtime exit 1.
    let cases: &[(&[&str], Option<&str>)] = &[
        (&["tree", ".", "--format", "yaml"], Some("invalid --format")),
        (&["tree", ".", "--format", ""], Some("invalid --format")),
        (&["tree", ".", "--pretty"], Some("--pretty")),
        (
            &["tree", ".", "--summary", "--depth", "1"],
            Some("--summary"),
        ),
        (&["tree", ".", "--nope"], Some("unexpected argument")),
        (&["fs", "read"], None),
        (
            &["fs", "read", "x", "--max-bytes", "not-a-size"],
            Some("--max-bytes"),
        ),
        (&["fs", "read", "x", "--pretty"], Some("--pretty")),
        (&["search", "references"], None),
        (&["git", "commit", "."], None),
        (&["git", "blame"], None),
        (
            &["project", "scan", ".", "--tokenizer", "bogus"],
            Some("--tokenizer"),
        ),
        (
            &["project", "dependencies", ".", "--kind", "bogus"],
            Some("invalid --kind"),
        ),
        (
            &["code", "diff", "x", "--max-bytes", "!!"],
            Some("--max-bytes"),
        ),
    ];
    for (args, frag) in cases {
        let out = Command::new(bin()).args(*args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "args={args:?} expected exit 2, got {:?}\nstderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        if let Some(f) = frag {
            let s = String::from_utf8_lossy(&out.stderr);
            assert!(
                s.contains(f),
                "args={args:?} expected {f:?} in stderr, got: {s}"
            );
        }
    }
}

#[test]
fn arg_parsing_fuzz_unsupported_format() {
    // E2: all `fs *` leaves must reject `--format csv|ndjson` with a
    // subcommand-specific message; the file must remain untouched.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hi\n").unwrap();
    let ws = dir.path().to_str().unwrap();
    let cases: &[(&[&str], &str)] = &[
        (&["fs", "read", "a.txt", "--format", "csv"], "fs read"),
        (&["fs", "read", "a.txt", "--format", "ndjson"], "fs read"),
        (&["fs", "list", "--format", "csv"], "fs list"),
        (&["fs", "list", "--format", "ndjson"], "fs list"),
        (
            &["fs", "write", "a.txt", "--content", "x", "--format", "csv"],
            "fs write",
        ),
        (
            &[
                "fs",
                "patch",
                "a.txt",
                "--old-string",
                "hi",
                "--new-string",
                "bye",
                "--format",
                "csv",
            ],
            "fs patch",
        ),
        (&["fs", "delete", "a.txt", "--format", "csv"], "fs delete"),
    ];
    for (args, sub) in cases {
        let out = Command::new(bin())
            .args(*args)
            .arg("--workspace")
            .arg(ws)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "args={args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(&format!("not supported for `{sub}`")),
            "args={args:?} expected subcommand-specific msg, got: {stderr}"
        );
    }
    // Ensure no `fs *` case touched the file.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "hi\n",
        "file must be untouched after --format rejection"
    );
}
