//! Integration tests for `code.diff`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["code", "diff"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

fn json(out: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout).expect("valid JSON")
}

#[test]
fn diff_added() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "").unwrap();
    std::fs::write(dir.path().join("b.txt"), "line1\nline2\n").unwrap();
    let out = run(
        dir.path(),
        &[
            "a.txt", "--base", "a.txt", "--head", "b.txt", "--format", "json",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json(&out);
    assert_eq!(v["files"][0]["status"], "added");
    assert!(v["files"][0]["additions"].as_u64().unwrap() > 0);
    assert_eq!(v["files"][0]["deletions"], 0);
    assert!(v["patch"].as_str().unwrap().contains("+line1"));
}

#[test]
fn diff_deleted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "line1\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "").unwrap();
    let out = run(
        dir.path(),
        &[
            "a.txt", "--base", "a.txt", "--head", "b.txt", "--format", "json",
        ],
    );
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["files"][0]["status"], "deleted");
    assert_eq!(v["files"][0]["additions"], 0);
    assert!(v["files"][0]["deletions"].as_u64().unwrap() > 0);
}

#[test]
fn diff_modified() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "old\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "new\n").unwrap();
    let out = run(
        dir.path(),
        &[
            "a.txt", "--base", "a.txt", "--head", "b.txt", "--format", "json",
        ],
    );
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["files"][0]["status"], "modified");
    assert!(v["files"][0]["additions"].as_u64().unwrap() > 0);
    assert!(v["files"][0]["deletions"].as_u64().unwrap() > 0);
}

#[test]
fn diff_identical_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "same\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "same\n").unwrap();
    let out = run(
        dir.path(),
        &[
            "a.txt", "--base", "a.txt", "--head", "b.txt", "--format", "json",
        ],
    );
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["patch"], "");
    assert_eq!(v["files"].as_array().unwrap().len(), 0);
    assert_eq!(v["truncated"], false);
}

#[test]
fn diff_truncated_by_max_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let big_a: String = (0..200).map(|i| format!("old-line-{i}\n")).collect();
    let big_b: String = (0..200).map(|i| format!("new-line-{i}\n")).collect();
    std::fs::write(dir.path().join("a.txt"), &big_a).unwrap();
    std::fs::write(dir.path().join("b.txt"), &big_b).unwrap();
    let out = run(
        dir.path(),
        &[
            "a.txt",
            "--base",
            "a.txt",
            "--head",
            "b.txt",
            "--max-bytes",
            "100",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v = json(&out);
    assert_eq!(v["truncated"], true);
    assert!(v["patch"].as_str().unwrap().len() <= 100);
}
