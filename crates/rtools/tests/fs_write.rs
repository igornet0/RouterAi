//! Integration tests for `fs.write`.

use std::process::Command;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::Arc;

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

#[cfg(unix)]
#[test]
fn test_write_rejects_symlink_escape() {
    // SEC-01 / BUG-01: a symlink component in --create-dirs must never create
    // directories (or files) outside the workspace.
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), ws.path().join("link")).unwrap();

    let out = run(
        ws.path(),
        &["link/a/b/c.txt", "--content", "hi", "--create-dirs"],
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("outside workspace"), "stderr: {stderr}");
    // Nothing was created outside the workspace (outside dir stays empty).
    let entries: Vec<_> = std::fs::read_dir(outside.path())
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(entries.is_empty(), "leaked: {entries:?}");
    assert!(!outside.path().join("a").exists());
}

#[cfg(unix)]
#[test]
fn test_write_rejects_nested_symlink_escape() {
    // A symlink deeper in the path (after a legitimate directory) must be
    // caught before creating any further directories.
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("real")).unwrap();
    std::os::unix::fs::symlink(outside.path(), ws.path().join("real/escape")).unwrap();

    let out = run(
        ws.path(),
        &["real/escape/x/y.txt", "--content", "hi", "--create-dirs"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(!outside.path().join("x").exists());
    assert!(!outside.path().join("y.txt").exists());
}

#[cfg(unix)]
#[test]
fn test_write_symlink_inside_workspace_is_allowed() {
    // A symlink that stays inside the workspace is legitimate.
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("target")).unwrap();
    std::os::unix::fs::symlink(ws.path().join("target"), ws.path().join("link")).unwrap();
    let out = run(
        ws.path(),
        &["link/sub/a.txt", "--content", "ok", "--create-dirs"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(ws.path().join("target/sub/a.txt")).unwrap(),
        "ok"
    );
}

#[test]
fn test_write_rejects_dotdot_with_create_dirs() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    // `../sub/a.txt` contains a `..` component, which `--create-dirs` rejects.
    let out = run(
        ws.path(),
        &["../sub/a.txt", "--content", "x", "--create-dirs"],
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("'..'"), "stderr: {stderr}");
    assert!(!outside.path().join("sub").exists());
    assert!(!ws.path().join("sub").exists());
}

#[test]
fn test_write_rejects_absolute_path_outside_workspace() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("abs.txt");
    let out = run(
        ws.path(),
        &[target.to_str().unwrap(), "--content", "x", "--create-dirs"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(!target.exists());
}

#[test]
fn test_write_create_dirs_missing_parent_without_flag_fails() {
    let ws = tempfile::tempdir().unwrap();
    let out = run(ws.path(), &["missing/a.txt", "--content", "x"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!ws.path().join("missing").exists());
}

#[cfg(unix)]
#[test]
fn test_write_rejects_symlink_swap_during_create_dirs() {
    // Best-effort race: repeatedly replace a directory component with a
    // symlink to an outside dir while `fs write --create-dirs` runs. No
    // attempt may create anything outside the workspace.
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_canon = std::fs::canonicalize(outside.path()).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let ws_path = ws.path().to_path_buf();
    let handle = std::thread::spawn(move || {
        let mut n = 0u32;
        while !stop2.load(Ordering::Relaxed) {
            let dir = ws_path.join("race");
            let _ = std::fs::remove_file(&dir);
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::os::unix::fs::symlink(ws_path.join("inside"), &dir);
            let _ = std::fs::remove_file(&dir);
            let _ = std::fs::create_dir(&dir);
            n += 1;
            if n > 5000 {
                break;
            }
        }
    });
    for i in 0..40 {
        let rel = format!("race/a{i}/b{i}/f.txt");
        let _ = run(
            ws.path(),
            &[rel.as_str(), "--content", "x", "--create-dirs"],
        );
    }
    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    // The outside directory must still be empty.
    let leaked: Vec<_> = std::fs::read_dir(&outside_canon)
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(leaked.is_empty(), "leaked outside workspace: {leaked:?}");
}
