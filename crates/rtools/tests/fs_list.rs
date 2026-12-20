//! Integration tests for `fs.list`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["fs", "list"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

#[test]
fn list_flat() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "").unwrap();
    std::fs::write(dir.path().join("b.py"), "").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let out = run(dir.path(), &["."]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("a.rs"));
    assert!(s.contains("b.py"));
    assert!(s.contains("sub/"));
}

#[test]
fn list_recursive() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/leaf.rs"), "").unwrap();
    let out = run(dir.path(), &[".", "--recursive", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<String> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_string())
        .collect();
    assert!(paths.iter().any(|p| p == "sub"));
    assert!(paths.iter().any(|p| p == "sub/leaf.rs"));
}

#[test]
fn list_include_filters() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "").unwrap();
    std::fs::write(dir.path().join("b.txt"), "").unwrap();
    let out = run(dir.path(), &[".", "--include", "*.rs", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert!(names.contains(&"a.rs"));
    assert!(!names.contains(&"b.txt"));
}

#[test]
fn list_exclude_filters() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "").unwrap();
    std::fs::write(dir.path().join("skipme.rs"), "").unwrap();
    let out = run(
        dir.path(),
        &[".", "-I", "^skipme\\.rs$", "--format", "json"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert!(names.contains(&"a.rs"));
    assert!(!names.contains(&"skipme.rs"));
}

#[test]
fn list_with_metadata() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "hello").unwrap();
    let out = run(dir.path(), &[".", "--with-metadata", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let entry = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == "a.rs")
        .expect("a.rs entry");
    assert_eq!(entry["size"], 5);
    assert!(entry["mtime_ms"].is_number());
}

#[test]
fn list_max_entries_truncates() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..20 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "").unwrap();
    }
    let out = run(dir.path(), &[".", "--max-entries", "5", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 5);
    assert_eq!(v["truncated"], true);
}
