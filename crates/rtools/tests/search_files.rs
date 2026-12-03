//! Integration tests for `search.files`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["search", "files"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

#[test]
fn by_extension() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "").unwrap();
    std::fs::write(dir.path().join("b.txt"), "").unwrap();
    let out = run(dir.path(), &["--extension", "rs", "--format", "json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert_eq!(paths, vec!["a.rs"]);
}

#[test]
fn by_name_glob() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.rs"), "").unwrap();
    std::fs::write(dir.path().join("lib.rs"), "").unwrap();
    std::fs::write(dir.path().join("readme.md"), "").unwrap();
    let out = run(dir.path(), &["--name", "*ma*", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert!(names.contains(&"main.rs"));
    assert!(!names.contains(&"lib.rs"));
    assert!(!names.contains(&"readme.md"));
}

#[test]
fn by_size_range() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("small.txt"), "a").unwrap();
    std::fs::write(dir.path().join("big.txt"), "a".repeat(100)).unwrap();
    let out = run(dir.path(), &["--min-size", "10", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert_eq!(names, vec!["big.txt"]);
}

#[test]
fn max_results_truncates() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..10 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "").unwrap();
    }
    let out = run(dir.path(), &["--max-results", "3", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 3);
    assert_eq!(v["truncated"], true);
}
