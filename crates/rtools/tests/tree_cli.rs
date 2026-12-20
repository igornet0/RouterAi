//! CLI integration tests.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

#[test]
fn tree_dot_returns_zero_and_stdout() {
    let out = Command::new(bin())
        .args(["tree", "."])
        .output()
        .expect("spawn rtools");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.stdout.is_empty(), "stdout is empty");
}

#[test]
fn pretty_without_json_is_usage_error() {
    let out = Command::new(bin())
        .args(["tree", ".", "--pretty"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn summary_with_depth_is_usage_error() {
    let out = Command::new(bin())
        .args(["tree", ".", "--summary", "--depth", "1"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn invalid_regex_is_usage_error() {
    let out = Command::new(bin())
        .args(["tree", ".", "-I", "(["])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_format_is_valid_json() {
    let out = Command::new(bin())
        .args(["tree", ".", "--format", "json"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stdout is valid JSON");
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["root_node"]["path"], ".");
}

#[test]
fn csv_format_has_expected_header() {
    let out = Command::new(bin())
        .args(["tree", ".", "--format", "csv"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    let first = s.lines().next().unwrap_or("");
    assert_eq!(
        first,
        "path,depth,type,size_bytes,lines,non_empty_lines,code_lines,comment_lines,blank_lines,tokens,skipped_reason"
    );
}

#[test]
fn ndjson_starts_with_meta_ends_with_summary() {
    let out = Command::new(bin())
        .args(["tree", ".", "--format", "ndjson"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    let mut lines = s.lines();
    let first = lines.next().expect("first line");
    assert!(first.contains("\"type\":\"meta\""), "got: {first}");
    let last = s.lines().last().unwrap_or("");
    assert!(last.contains("\"type\":\"summary\""), "got: {last}");
}

#[test]
fn summary_text_has_no_tree_connectors() {
    let out = Command::new(bin())
        .args(["tree", ".", "--summary"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(!s.contains("├──"));
    assert!(!s.contains("└──"));
}

#[test]
fn missing_path_is_runtime_error() {
    let out = Command::new(bin())
        .args(["tree", "__definitely_not_here__"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(1));
}

// --- exclude semantics (same contract as `search text`) ---

/// Runs `tree` in `dir` with `--no-default-excludes --no-ignore --format
/// ndjson` plus `extra`, and returns every emitted node path.
fn tree_paths(dir: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut cmd = Command::new(bin());
    cmd.args([
        "tree",
        ".",
        "--no-default-excludes",
        "--no-ignore",
        "--format",
        "ndjson",
    ])
    .args(extra)
    .current_dir(dir);
    let out = cmd.output().expect("spawn rtools");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["type"] == "node")
        .filter_map(|v| v["path"].as_str().map(str::to_string))
        .collect()
}

fn has_path(paths: &[String], needle: &str) -> bool {
    paths.iter().any(|p| p == needle)
}

fn tree_filter_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "keep.txt",
        "target/out.txt",
        "target/build/artifact.txt",
        "src/main.txt",
        "src/target/nested.txt",
        "src/target/build/nested-build.txt",
        "src/targets/keep.txt",
        "target_debug/notes.txt",
        "vendor/lib.txt",
        "src/vendor/lib.txt",
        "nested/vendor/lib.txt",
        "dir with space/file.txt",
        "café/naïve.txt",
        "a/keep.txt",
        "a/vendor/keep.txt",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "HIT\n").unwrap();
    }
    dir
}

#[test]
fn exclude_target_and_trailing_slash_matrix() {
    let dir = tree_filter_fixture();
    for expr in ["target", "target/", "^target/"] {
        let paths = tree_paths(dir.path(), &["-I", expr]);
        assert!(has_path(&paths, "keep.txt"), "{expr}: keep.txt");
        assert!(!has_path(&paths, "target"), "{expr}: target dir");
        assert!(
            !has_path(&paths, "target/out.txt"),
            "{expr}: target/out.txt"
        );
        assert!(
            !has_path(&paths, "src/target/nested.txt"),
            "{expr}: src/target"
        );
        assert!(
            has_path(&paths, "src/targets/keep.txt"),
            "{expr}: src/targets"
        );
        assert!(
            has_path(&paths, "target_debug/notes.txt"),
            "{expr}: target_debug"
        );
    }
}

#[test]
fn exclude_alternation_and_vendor_at_any_depth() {
    let dir = tree_filter_fixture();
    let paths = tree_paths(dir.path(), &["-I", r"target/|\.git/|vendor/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(!has_path(&paths, "vendor/lib.txt"));
    assert!(!has_path(&paths, "src/vendor/lib.txt"));
    assert!(!has_path(&paths, "nested/vendor/lib.txt"));
    assert!(!has_path(&paths, "a/vendor/keep.txt"));
}

#[test]
fn exclude_nested_build_path_and_same_name_depths() {
    let dir = tree_filter_fixture();
    // `target/build` matches the `target/build` directory at any depth.
    let paths = tree_paths(dir.path(), &["-I", "target/build"]);
    assert!(!has_path(&paths, "target/build/artifact.txt"));
    assert!(has_path(&paths, "src/target/build/nested-build.txt"));
    assert!(has_path(&paths, "target/out.txt"));

    // `build` / `build/` exclude any `build` directory.
    for expr in ["build", "build/"] {
        let paths = tree_paths(dir.path(), &["-I", expr]);
        assert!(!has_path(&paths, "target/build/artifact.txt"));
        assert!(!has_path(&paths, "src/target/build/nested-build.txt"));
    }

    // `^src/target/` pins the path.
    let paths = tree_paths(dir.path(), &["-I", "^src/target/"]);
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "src/main.txt"));
}

#[test]
fn exclude_unicode_space_case_and_regular_file() {
    let dir = tree_filter_fixture();
    let paths = tree_paths(dir.path(), &["-I", "café/"]);
    assert!(!has_path(&paths, "café/naïve.txt"));
    assert!(has_path(&paths, "keep.txt"));

    let paths = tree_paths(dir.path(), &["-I", "dir with space"]);
    assert!(!has_path(&paths, "dir with space/file.txt"));

    // Only `Target/` exists (no lowercase `target/` in the same directory).
    let cased = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(cased.path().join("src/Target")).unwrap();
    std::fs::write(cased.path().join("src/Target/upper.txt"), "HIT\n").unwrap();
    std::fs::write(cased.path().join("keep.txt"), "HIT\n").unwrap();

    let paths = tree_paths(cased.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "src/Target/upper.txt"));
    let paths = tree_paths(cased.path(), &["-I", "Target/"]);
    assert!(!has_path(&paths, "src/Target/upper.txt"));
    let paths = tree_paths(cased.path(), &["-I", "(?i)target/"]);
    assert!(!has_path(&paths, "src/Target/upper.txt"));

    // `^target/$` matches directories only, never a regular file named
    // `target`.
    let files = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("target"), "HIT\n").unwrap();
    std::fs::create_dir_all(files.path().join("real/target")).unwrap();
    std::fs::write(files.path().join("real/target/file.txt"), "HIT\n").unwrap();
    let paths = tree_paths(files.path(), &["-I", r"^target/$"]);
    assert!(has_path(&paths, "target"));
    assert!(!has_path(&paths, "real/target/file.txt"));
}

#[test]
fn exclude_empty_regex_matches_nothing_and_invalid_is_usage_error() {
    let dir = tree_filter_fixture();
    let paths = tree_paths(dir.path(), &["-I", ""]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "vendor/lib.txt"));

    let out = Command::new(bin())
        .args(["tree", ".", "-I", "(["])
        .current_dir(dir.path())
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn exclude_dot_git_with_hidden_walk() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    std::fs::write(dir.path().join(".git/config.txt"), "HIT\n").unwrap();
    std::fs::write(dir.path().join("keep.txt"), "HIT\n").unwrap();

    // `--hidden` alone would reveal `.git`; the escaped regex hides it.
    let paths = tree_paths(dir.path(), &["--hidden", "-I", r"\.git"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!paths.iter().any(|p| p == ".git" || p.starts_with(".git/")));

    // The unescaped `.git` expression also matches `.git` (`.` is any char).
    let paths = tree_paths(dir.path(), &["--hidden", "-I", ".git"]);
    assert!(!paths.iter().any(|p| p == ".git" || p.starts_with(".git/")));
}

#[test]
fn exclude_many_files_alternation() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..60 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "HIT\n").unwrap();
    }
    let paths = tree_paths(
        dir.path(),
        &["-I", r"^f0[0-9]\.txt$|^f1[0-9]\.txt$|^f2[0-9]\.txt$"],
    );
    assert!(has_path(&paths, "f30.txt"));
    assert!(has_path(&paths, "f59.txt"));
    assert!(!has_path(&paths, "f00.txt"));
    assert!(!has_path(&paths, "f29.txt"));
}
