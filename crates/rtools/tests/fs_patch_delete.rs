//! Integration tests for `fs.patch` and `fs.delete`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, sub: &str, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["fs", sub])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

fn read(dir: &std::path::Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_default()
}

// ---- fs.patch: replace ----

#[test]
fn patch_replace_one_match() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello world").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &["a.txt", "--old-string", "world", "--new-string", "rust"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "a.txt"), "hello rust");
}

#[test]
fn patch_replace_multi_match_without_all_fails() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x x x").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &["a.txt", "--old-string", "x", "--new-string", "y"],
    );
    assert_eq!(out.status.code(), Some(1));
    let s = String::from_utf8_lossy(&out.stderr);
    assert!(s.contains("matches 3 times"), "unexpected: {s}");
}

#[test]
fn patch_replace_all() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x x x").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--old-string",
            "x",
            "--new-string",
            "y",
            "--replace-all",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "a.txt"), "y y y");
}

// ---- fs.patch: line_range ----

#[test]
fn patch_line_range() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "L1\nL2\nL3\nL4\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "line-range",
            "--start-line",
            "2",
            "--end-line",
            "3",
            "--new-content",
            "X",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "a.txt"), "L1\nX\nL4\n");
}

// ---- fs.patch: insert ----

#[test]
fn patch_insert_before_anchor() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "A\nB\nC\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "insert",
            "--anchor",
            "B",
            "--position",
            "before",
            "--new-content",
            "X",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "a.txt"), "A\nX\nB\nC\n");
}

#[test]
fn patch_insert_after_line() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "A\nB\nC\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "insert",
            "--line",
            "1",
            "--position",
            "after",
            "--new-content",
            "X",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "a.txt"), "A\nX\nB\nC\n");
}

// ---- fs.patch: delete rows ----

#[test]
fn patch_delete_range() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "A\nB\nC\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "delete",
            "--start-line",
            "2",
            "--end-line",
            "2",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "a.txt"), "A\nC\n");
}

// ---- fs.patch: expected_content ----

#[test]
fn patch_expected_content_mismatch_fails() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--old-string",
            "hello",
            "--new-string",
            "bye",
            "--expected-content",
            "wrong",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.path(), "a.txt"), "hello");
}

// ---- fs.delete ----

#[test]
fn delete_preview_does_not_delete() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    let out = run(
        dir.path(),
        "delete",
        &["a.txt", "--preview", "--format", "json"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["deleted"], false);
    assert_eq!(v["preview"]["total_entries"], 1);
    assert!(dir.path().join("a.txt").exists());
}

#[test]
fn delete_recursive_dir() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/a.txt"), "x").unwrap();
    let out = run(dir.path(), "delete", &["sub", "--recursive"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!dir.path().join("sub").exists());
}

#[test]
fn delete_nonempty_without_recursive_fails() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/a.txt"), "x").unwrap();
    let out = run(dir.path(), "delete", &["sub"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(dir.path().join("sub").exists());
}

// ---- BUG-02: insert bounds ----

#[test]
fn test_patch_insert_after_empty_file() {
    // BUG-02: inserting after line 1 of an empty file used to panic with a
    // slice out-of-bounds (exit 101).
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("empty.txt"), "").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "empty.txt",
            "--mode",
            "insert",
            "--line",
            "1",
            "--position",
            "after",
            "--new-content",
            "X",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "empty.txt"), "X");
}

#[test]
fn test_patch_insert_line_bounds() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "A\nB\n").unwrap();
    // line 0 -> error, no panic.
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "insert",
            "--line",
            "0",
            "--position",
            "after",
            "--new-content",
            "X",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    // line total+1 with `after` -> appends at end.
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "insert",
            "--line",
            "3",
            "--position",
            "after",
            "--new-content",
            "Z",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(read(dir.path(), "a.txt"), "A\nB\nZ\n");
    // line total+2 -> out of range.
    let out = run(
        dir.path(),
        "patch",
        &[
            "a.txt",
            "--mode",
            "insert",
            "--line",
            "9",
            "--position",
            "after",
            "--new-content",
            "Q",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(read(dir.path(), "a.txt"), "A\nB\nZ\n");
}

// ---- BUG-05: CRLF preservation ----

#[test]
fn test_patch_preserves_crlf() {
    // BUG-05: line_range / insert / delete must not normalize CRLF to LF.
    let dir = tempfile::tempdir().unwrap();

    // delete line 1 of a CRLF file.
    std::fs::write(dir.path().join("d.txt"), "x\r\ny\r\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "d.txt",
            "--mode",
            "delete",
            "--start-line",
            "1",
            "--end-line",
            "1",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "d.txt"), "y\r\n");

    // line-range replacement of a CRLF file (new content uses LF in the arg).
    std::fs::write(dir.path().join("r.txt"), "x\r\ny\r\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "r.txt",
            "--mode",
            "line-range",
            "--start-line",
            "2",
            "--end-line",
            "2",
            "--new-content",
            "Y1\nY2",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "r.txt"), "x\r\nY1\r\nY2\r\n");

    // insert after line 1 of a CRLF file.
    std::fs::write(dir.path().join("i.txt"), "x\r\ny\r\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "i.txt",
            "--mode",
            "insert",
            "--line",
            "1",
            "--position",
            "after",
            "--new-content",
            "M",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "i.txt"), "x\r\nM\r\ny\r\n");

    // No trailing newline: stays without one.
    std::fs::write(dir.path().join("n.txt"), "x\r\ny").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "n.txt",
            "--mode",
            "insert",
            "--line",
            "2",
            "--position",
            "after",
            "--new-content",
            "Z",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "n.txt"), "x\r\ny\r\nZ");

    // LF files stay LF.
    std::fs::write(dir.path().join("lf.txt"), "x\ny\n").unwrap();
    let out = run(
        dir.path(),
        "patch",
        &[
            "lf.txt",
            "--mode",
            "delete",
            "--start-line",
            "1",
            "--end-line",
            "1",
        ],
    );
    assert!(out.status.success());
    assert_eq!(read(dir.path(), "lf.txt"), "y\n");
}
