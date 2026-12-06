//! Integration tests for `fs.read`. See Rtools-TZ §11 P1.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["fs", "read"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

#[test]
fn reads_full_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "line1\nline2\nline3\n").unwrap();
    let out = run(dir.path(), &["a.txt"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("line1") && s.contains("line3"));
}

#[test]
fn reads_line_range() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "L1\nL2\nL3\nL4\nL5\n").unwrap();
    let out = run(
        dir.path(),
        &[
            "a.txt",
            "--start-line",
            "2",
            "--end-line",
            "4",
            "--format",
            "json",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["start_line"], 2);
    assert_eq!(v["end_line"], 4);
    assert_eq!(v["total_lines"], 5);
    let content = v["content"].as_str().unwrap();
    assert!(content.contains("L2") && content.contains("L4"));
    assert!(!content.contains("L1"));
    assert!(!content.contains("L5"));
}

#[test]
fn reads_byte_range() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "0123456789").unwrap();
    let out = run(
        dir.path(),
        &["a.txt", "--offset", "2", "--limit", "3", "--format", "json"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["content"], "234");
}

#[test]
fn too_large_is_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big.txt"), "x".repeat(1024)).unwrap();
    let out = run(dir.path(), &["big.txt", "--max-bytes", "10"]);
    assert_eq!(out.status.code(), Some(1));
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("too large"), "unexpected: {s}");
}

#[test]
fn outside_workspace_is_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["../etc/passwd"]);
    // Outside-workspace or unresolvable path: both are fatal runtime errors.
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn missing_path_is_usage_error() {
    let out = Command::new(bin())
        .args(["fs", "read"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

/// E3 regression: `ENOENT` errors must mention the workspace so agents
/// can infer the fix (pass --workspace <root>).
#[test]
fn missing_path_error_mentions_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["does_not_exist.txt"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(
        s.contains("workspace"),
        "expected --workspace hint in error, got: {s}"
    );
    assert!(
        s.contains("not found"),
        "expected 'not found' in error, got: {s}"
    );
}
