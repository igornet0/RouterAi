//! Integration tests for `search.text`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["search", "text"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

#[test]
fn finds_pattern() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn main() {}\nfn helper() {}\n").unwrap();
    let out = run(dir.path(), &["fn\\s+\\w+", "--format", "json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
    assert!(v["matches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["content"].as_str().unwrap().contains("main")));
}

#[test]
fn case_insensitive_matches() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "Hello\nHELLO\n").unwrap();
    let out = run(dir.path(), &["hello", "-i", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
}

#[test]
fn context_lines_included() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "before\nMATCH\nafter\n").unwrap();
    let out = run(
        dir.path(),
        &[
            "MATCH",
            "--context-before",
            "1",
            "--context-after",
            "1",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let m = &v["matches"][0];
    assert_eq!(m["context_before"].as_array().unwrap().len(), 1);
    assert_eq!(m["context_after"].as_array().unwrap().len(), 1);
    assert_eq!(m["context_before"][0], "before");
    assert_eq!(m["context_after"][0], "after");
}

#[test]
fn max_results_truncates() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x\nx\nx\nx\nx\n").unwrap();
    let out = run(dir.path(), &["x", "--max-results", "3", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 3);
    assert_eq!(v["truncated"], true);
}

#[test]
fn invalid_regex_is_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["(["]);
    assert_eq!(out.status.code(), Some(1));
}

// --- PR-2 (A2): `path` may be a file ---

#[test]
fn accepts_file_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hit\nmiss\nhit\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "hit\n").unwrap();
    let out = run(dir.path(), &["hit", "a.txt", "--format", "json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2, "only a.txt should be searched");
    for m in v["matches"].as_array().unwrap() {
        assert_eq!(m["path"], "a.txt");
    }
}

#[test]
fn file_path_ignores_include_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hit\n").unwrap();
    let out = run(dir.path(), &["hit", "a.txt", "--include", "*.rs"]);
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning"),
        "expected warning, got: {stderr}"
    );
    assert!(
        stderr.contains("--include"),
        "expected --include in warning, got: {stderr}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("a.txt:1:1:hit"),
        "expected match in a.txt, got: {stdout}"
    );
}

#[test]
fn file_path_outside_workspace_errors() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["hit", "../escape.txt"]);
    assert_eq!(out.status.code(), Some(1));
}
