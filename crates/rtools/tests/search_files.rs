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

// --- PR-2 (A2): `path` may be a file ---

#[test]
fn accepts_file_path_with_matching_filter() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "").unwrap();
    let out = run(
        dir.path(),
        &["lib.rs", "--extension", "rs", "--format", "json"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["files"][0]["path"], "lib.rs");
}

#[test]
fn file_path_with_non_matching_filter_returns_empty() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), "").unwrap();
    let out = run(
        dir.path(),
        &["lib.rs", "--extension", "py", "--format", "json"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 0);
}

// --- PR-7 (D5): `--exclude` ---

#[test]
fn exclude_filters_files() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("vendor")).unwrap();
    std::fs::write(dir.path().join("vendor/lib.rs"), "").unwrap();
    std::fs::write(dir.path().join("main.rs"), "").unwrap();
    let out = run(dir.path(), &["--exclude", "vendor", "--format", "json"]);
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
    assert!(paths.contains(&"main.rs"));
    assert!(!paths.iter().any(|p| p.starts_with("vendor")));
}

/// Files created for the exclude-semantics fixture.
const FILTER_FILES: &[&str] = &[
    "keep.rs",
    "target/out.rs",
    "src/target/nested.rs",
    "src/targets/keep.rs",
    "target_debug/notes.rs",
    "vendor/lib.rs",
    "src/vendor/lib.rs",
    "nested/vendor/lib.rs",
    "dir with space/file.rs",
    "café/naïve.rs",
];

fn filter_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in FILTER_FILES {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
    }
    dir
}

fn listed_paths(dir: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["--format", "json"];
    args.extend_from_slice(extra);
    let out = run(dir, &args);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_string())
        .collect()
}

fn has_path(paths: &[String], needle: &str) -> bool {
    paths.iter().any(|p| p == needle)
}

#[test]
fn exclude_trailing_slash_preserves_regex_semantics() {
    let dir = filter_fixture();
    let paths = listed_paths(dir.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "keep.rs"));
    assert!(!has_path(&paths, "target/out.rs"));
    assert!(!has_path(&paths, "src/target/nested.rs"));
    assert!(has_path(&paths, "src/targets/keep.rs"));
    assert!(has_path(&paths, "target_debug/notes.rs"));
}

#[test]
fn exclude_alternation_and_multiple_patterns() {
    let dir = filter_fixture();
    let paths = listed_paths(dir.path(), &["-I", r"target/|vendor/"]);
    assert!(has_path(&paths, "keep.rs"));
    assert!(!has_path(&paths, "target/out.rs"));
    assert!(!has_path(&paths, "src/target/nested.rs"));
    assert!(!has_path(&paths, "vendor/lib.rs"));
    assert!(!has_path(&paths, "src/vendor/lib.rs"));
    assert!(!has_path(&paths, "nested/vendor/lib.rs"));
    assert!(has_path(&paths, "src/targets/keep.rs"));

    let paths = listed_paths(dir.path(), &["-I", "vendor/", "-I", "target/"]);
    assert!(has_path(&paths, "keep.rs"));
    assert!(!has_path(&paths, "vendor/lib.rs"));
    assert!(!has_path(&paths, "target/out.rs"));
}

#[test]
fn exclude_unicode_and_space_paths() {
    let dir = filter_fixture();
    let paths = listed_paths(dir.path(), &["-I", "café/"]);
    assert!(!has_path(&paths, "café/naïve.rs"));
    assert!(has_path(&paths, "keep.rs"));

    let paths = listed_paths(dir.path(), &["-I", "dir with space"]);
    assert!(!has_path(&paths, "dir with space/file.rs"));
    assert!(has_path(&paths, "keep.rs"));
}

#[test]
fn exclude_invalid_and_empty_regex() {
    let dir = filter_fixture();
    let out = run(dir.path(), &["-I", "([", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1));

    let paths = listed_paths(dir.path(), &["-I", ""]);
    assert_eq!(paths.len(), FILTER_FILES.len());
    assert!(has_path(&paths, "keep.rs"));
}

#[test]
fn exclude_case_sensitive_by_default_and_opt_in() {
    // Only `Target/` exists (no lowercase `target/` in the same directory):
    // case-insensitive filesystems collide the names.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keep.rs"), "").unwrap();
    std::fs::create_dir_all(dir.path().join("src/Target")).unwrap();
    std::fs::write(dir.path().join("src/Target/upper.rs"), "").unwrap();

    let paths = listed_paths(dir.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "src/Target/upper.rs"));

    let paths = listed_paths(dir.path(), &["-I", "Target/"]);
    assert!(!has_path(&paths, "src/Target/upper.rs"));

    let paths = listed_paths(dir.path(), &["-I", "(?i)target/"]);
    assert!(!has_path(&paths, "src/Target/upper.rs"));
}

#[test]
fn exclude_same_name_directories_at_different_depths() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "keep.rs",
        "x/vendor/a.rs",
        "x/y/vendor/b.rs",
        "x/y/z/vendor/c.rs",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
    }

    let paths = listed_paths(dir.path(), &["-I", "^x/vendor/"]);
    assert!(has_path(&paths, "keep.rs"));
    assert!(!has_path(&paths, "x/vendor/a.rs"));
    assert!(has_path(&paths, "x/y/vendor/b.rs"));
    assert!(has_path(&paths, "x/y/z/vendor/c.rs"));
}

#[test]
fn exclude_does_not_match_regular_file_with_directory_expression() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("target"), "").unwrap();
    std::fs::create_dir_all(dir.path().join("real/target")).unwrap();
    std::fs::write(dir.path().join("real/target/file.rs"), "").unwrap();

    let paths = listed_paths(dir.path(), &["-I", r"^target/$"]);
    assert!(has_path(&paths, "target"));
    assert!(!has_path(&paths, "real/target/file.rs"));
}

#[test]
fn exclude_ignored_with_warning_when_path_is_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.rs"), "").unwrap();
    let out = run(
        dir.path(),
        &["main.rs", "--exclude", "vendor", "--format", "json"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning"),
        "expected warning, got: {stderr}"
    );
    assert!(
        stderr.contains("--exclude"),
        "expected --exclude in warning, got: {stderr}"
    );
}

#[test]
fn short_form_exclude_works() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("skip.rs"), "").unwrap();
    std::fs::write(dir.path().join("keep.rs"), "").unwrap();
    let out = run(dir.path(), &["-I", "skip\\.rs", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["path"].as_str())
        .collect();
    assert!(paths.contains(&"keep.rs"));
    assert!(!paths.contains(&"skip.rs"));
}
