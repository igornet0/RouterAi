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

// --- exclude semantics (same contract as `search text` / `tree`) ---

/// Entries created for the exclude-semantics fixture: directory paths and
/// file paths, all listed recursively.
const FILTER_ENTRIES: &[&str] = &[
    "keep.txt",
    "target/out.txt",
    "src/target/nested.txt",
    "src/targets/keep.txt",
    "target_debug/notes.txt",
    "vendor/lib.txt",
    "src/vendor/lib.txt",
    "nested/vendor/lib.txt",
    "dir with space/file.txt",
    "café/naïve.txt",
];

fn filter_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in FILTER_ENTRIES {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
    }
    dir
}

fn listed_paths(dir: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        ".",
        "--recursive",
        "--no-default-excludes",
        "--format",
        "json",
    ];
    args.extend_from_slice(extra);
    let out = run(dir, &args);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_string())
        .collect()
}

fn has_path(paths: &[String], needle: &str) -> bool {
    paths.iter().any(|p| p == needle)
}

#[test]
fn exclude_trailing_slash_preserves_regex_semantics() {
    let dir = filter_fixture();
    let paths = listed_paths(dir.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "src/target"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(has_path(&paths, "src/targets/keep.txt"));
    assert!(has_path(&paths, "target_debug/notes.txt"));
}

#[test]
fn exclude_alternation_multiple_and_empty() {
    let dir = filter_fixture();
    let paths = listed_paths(dir.path(), &["-I", r"target/|vendor/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(!has_path(&paths, "vendor/lib.txt"));
    assert!(!has_path(&paths, "src/vendor/lib.txt"));
    assert!(!has_path(&paths, "nested/vendor/lib.txt"));

    let paths = listed_paths(dir.path(), &["-I", "target/", "-I", "vendor/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "vendor/lib.txt"));

    let paths = listed_paths(dir.path(), &["-I", ""]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "vendor/lib.txt"));
}

#[test]
fn exclude_unicode_space_and_invalid_regex() {
    let dir = filter_fixture();
    let paths = listed_paths(dir.path(), &["-I", "café/"]);
    assert!(!has_path(&paths, "café"));
    assert!(!has_path(&paths, "café/naïve.txt"));
    assert!(has_path(&paths, "keep.txt"));

    let paths = listed_paths(dir.path(), &["-I", "dir with space"]);
    assert!(!has_path(&paths, "dir with space/file.txt"));
    assert!(has_path(&paths, "keep.txt"));

    let out = run(dir.path(), &[".", "-I", "([", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn exclude_case_sensitive_by_default_and_opt_in() {
    // Only `Target/` exists: on a case-insensitive filesystem a lowercase
    // `target/` in the same directory would collide.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keep.txt"), "").unwrap();
    std::fs::create_dir_all(dir.path().join("src/Target")).unwrap();
    std::fs::write(dir.path().join("src/Target/upper.txt"), "").unwrap();

    let paths = listed_paths(dir.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "src/Target/upper.txt"));

    let paths = listed_paths(dir.path(), &["-I", "Target/"]);
    assert!(!has_path(&paths, "src/Target/upper.txt"));

    let paths = listed_paths(dir.path(), &["-I", "(?i)target/"]);
    assert!(!has_path(&paths, "src/Target/upper.txt"));
}

#[test]
fn exclude_same_name_directories_at_different_depths() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "keep.txt",
        "x/vendor/a.txt",
        "x/y/vendor/b.txt",
        "x/y/z/vendor/c.txt",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
    }

    let paths = listed_paths(dir.path(), &["-I", "^x/vendor/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "x/vendor/a.txt"));
    assert!(has_path(&paths, "x/y/vendor/b.txt"));
    assert!(has_path(&paths, "x/y/z/vendor/c.txt"));
}

#[test]
fn exclude_directory_expression_keeps_regular_file_of_same_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("target"), "").unwrap();
    std::fs::create_dir_all(dir.path().join("real/target")).unwrap();
    std::fs::write(dir.path().join("real/target/file.txt"), "").unwrap();

    let paths = listed_paths(dir.path(), &["-I", r"^target/$"]);
    assert!(
        has_path(&paths, "target"),
        "regular file named target stays"
    );
    assert!(!has_path(&paths, "real/target/file.txt"));
}

#[test]
fn default_excludes_skip_git_target_node_modules_unless_disabled() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        ".git/HEAD",
        "target/out.bin",
        "node_modules/x.js",
        "keep.txt",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
    }
    // Default excludes apply for fs.list.
    let out = run(
        dir.path(),
        &[
            ".",
            "--recursive",
            "--hidden",
            "--no-ignore",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert!(paths.contains(&"keep.txt"));
    assert!(!paths.iter().any(|p| p.starts_with("target")
        || p.starts_with("node_modules")
        || p.starts_with(".git")));

    // `--no-default-excludes` exposes them; user regex still applies.
    let out = run(
        dir.path(),
        &[
            ".",
            "--recursive",
            "--hidden",
            "--no-ignore",
            "--no-default-excludes",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = v["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert!(paths.contains(&"target/out.bin"));
    assert!(paths.contains(&".git/HEAD"));
    assert!(paths.contains(&"node_modules/x.js"));
}
