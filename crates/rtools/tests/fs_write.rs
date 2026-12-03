//! Integration tests for `fs.write`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["fs", "write"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

fn read(dir: &std::path::Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_default()
}

#[test]
fn write_create() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["a.txt", "--content", "hello"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "a.txt"), "hello");
}

#[test]
fn write_create_existing_fails() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "old").unwrap();
    let out = run(dir.path(), &["a.txt", "--content", "new"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.path(), "a.txt"), "old");
}

#[test]
fn write_overwrite_is_atomic() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "old").unwrap();
    let out = run(
        dir.path(),
        &["a.txt", "--content", "new", "--mode", "overwrite"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "a.txt"), "new");
    // Atomic: no .tmp.* files left behind.
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
}

#[test]
fn write_append() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "old\n").unwrap();
    let out = run(
        dir.path(),
        &["a.txt", "--content", "new\n", "--mode", "append"],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "a.txt"), "old\nnew\n");
}

#[test]
fn write_create_dirs() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(
        dir.path(),
        &["sub/deep/a.txt", "--content", "x", "--create-dirs"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "sub/deep/a.txt"), "x");
}

#[test]
fn write_outside_workspace_fails() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["../escape.txt", "--content", "x"]);
    assert!(!out.status.success());
}

#[test]
fn write_missing_content_is_usage_error() {
    let out = Command::new(bin())
        .args(["fs", "write", "a.txt"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
