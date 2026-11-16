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
    for domain in ["tree", "fs", "search", "code", "exec", "git", "project"] {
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
    for sub in ["text", "files"] {
        assert!(s.contains(sub), "sub {sub:?} missing in `search --help`");
    }
}

#[test]
fn code_help_ok() {
    let out = Command::new(bin()).args(["code", "--help"]).output().unwrap();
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
        assert!(s.contains(flag), "flag {flag:?} missing in `code diff --help`");
    }
}

#[test]
fn exec_help_ok() {
    let out = Command::new(bin()).args(["exec", "--help"]).output().unwrap();
    assert!(out.status.success());
}

#[test]
fn git_help_ok() {
    let out = Command::new(bin()).args(["git", "--help"]).output().unwrap();
    assert!(out.status.success());
}

#[test]
fn project_help_ok() {
    let out = Command::new(bin()).args(["project", "--help"]).output().unwrap();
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
        assert!(s.contains(flag), "flag {flag:?} missing in `fs write --help`");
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
    for flag in ["--mode", "--old-string", "--new-string", "--expected-content"] {
        assert!(s.contains(flag), "flag {flag:?} missing in `fs patch --help`");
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
        assert!(s.contains(flag), "flag {flag:?} missing in `fs delete --help`");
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
fn code_analyze_is_stub_in_p2() {
    let out = Command::new(bin())
        .args(["code", "analyze"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn code_lint_is_stub_in_p2() {
    let out = Command::new(bin()).args(["code", "lint"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn code_format_is_stub_in_p2() {
    let out = Command::new(bin()).args(["code", "format"]).output().unwrap();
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
