//! Integration tests for `search.text`.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(["search", "text"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

#[test]
fn finds_pattern() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn main() {}\nfn helper() {}\n").unwrap();
    let out = run(dir.path(), &["fn\\s+\\w+", "--format", "json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
    assert!(v["matches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["content"].as_str().unwrap().contains("main")));
}

#[test]
fn case_insensitive_matches() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "Hello\nHELLO\n").unwrap();
    let out = run(dir.path(), &["hello", "-i", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
}

#[test]
fn context_lines_included() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "before\nMATCH\nafter\n").unwrap();
    let out = run(
        dir.path(),
        &[
            "MATCH",
            "--context-before",
            "1",
            "--context-after",
            "1",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let m = &v["matches"][0];
    assert_eq!(m["context_before"].as_array().unwrap().len(), 1);
    assert_eq!(m["context_after"].as_array().unwrap().len(), 1);
    assert_eq!(m["context_before"][0], "before");
    assert_eq!(m["context_after"][0], "after");
}

#[test]
fn max_results_truncates() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "x\nx\nx\nx\nx\n").unwrap();
    let out = run(dir.path(), &["x", "--max-results", "3", "--format", "json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 3);
    assert_eq!(v["truncated"], true);
}

#[test]
fn invalid_regex_is_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["(["]);
    assert_eq!(out.status.code(), Some(1));
}

// --- PR-2 (A2): `path` may be a file ---

#[test]
fn accepts_file_path() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hit\nmiss\nhit\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "hit\n").unwrap();
    let out = run(dir.path(), &["hit", "a.txt", "--format", "json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2, "only a.txt should be searched");
    for m in v["matches"].as_array().unwrap() {
        assert_eq!(m["path"], "a.txt");
    }
}

#[test]
fn file_path_ignores_include_with_warning() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hit\n").unwrap();
    let out = run(dir.path(), &["hit", "a.txt", "--include", "*.rs"]);
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("warning"),
        "expected warning, got: {stderr}"
    );
    assert!(
        stderr.contains("--include"),
        "expected --include in warning, got: {stderr}"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("a.txt:1:1:hit"),
        "expected match in a.txt, got: {stdout}"
    );
}

#[test]
fn file_path_outside_workspace_errors() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(dir.path(), &["hit", "../escape.txt"]);
    assert_eq!(out.status.code(), Some(1));
}

// --- Filter semantics (exclude / include) ---

/// Files created for the filter-semantics fixture. Every file contains `HIT`.
const FILTER_FILES: &[&str] = &[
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
    "target-file.txt",
    "targetish.txt",
    "dir with space/file.txt",
    "a/keep.txt",
    "a/b/keep.txt",
    "a/b/c/keep.txt",
    "a/vendor/keep.txt",
    "café/naïve.txt",
];

fn filter_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in FILTER_FILES {
        let path = dir.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, "HIT\n").unwrap();
    }
    dir
}

fn matched_paths(dir: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["HIT", "--format", "json"];
    args.extend_from_slice(extra);
    let out = run(dir, &args);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["path"].as_str().unwrap().to_string())
        .collect()
}

fn has_path(paths: &[String], needle: &str) -> bool {
    paths.iter().any(|p| p == needle)
}

#[test]
fn exclude_target_matches_every_target_component() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "target"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(has_path(&paths, "target-file.txt"));
    assert!(has_path(&paths, "targetish.txt"));
    assert!(has_path(&paths, "src/targets/keep.txt"));
    assert!(has_path(&paths, "target_debug/notes.txt"));
}

#[test]
fn exclude_target_with_trailing_slash_preserves_user_regex() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(has_path(&paths, "target-file.txt"));
    assert!(has_path(&paths, "target_debug/notes.txt"));
    assert!(has_path(&paths, "src/targets/keep.txt"));
}

#[test]
fn exclude_multiple_patterns_accumulate() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "target/", "-I", "vendor/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(!has_path(&paths, "vendor/lib.txt"));
    assert!(!has_path(&paths, "src/vendor/lib.txt"));
    assert!(has_path(&paths, "src/main.txt"));
}

#[test]
fn exclude_alternation_target_or_git() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", r"target|\.git"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "target-file.txt"));
    assert!(has_path(&paths, "target_debug/notes.txt"));
}

#[test]
fn exclude_alternation_with_trailing_slashes() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", r"target/|\.git/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "target-file.txt"));
    assert!(has_path(&paths, "target_debug/notes.txt"));
}

#[test]
fn exclude_dot_git_is_regex_escaped() {
    let dir = filter_fixture();
    let git = dir.path().join(".git/config.txt");
    std::fs::create_dir_all(git.parent().unwrap()).unwrap();
    std::fs::write(&git, "HIT\n").unwrap();

    // `\.git` excludes a literal `.git` directory in `search text`…
    let paths = matched_paths(dir.path(), &["-I", r"\.git"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, ".git/config.txt"));

    // …and in `tree --hidden` (hidden walkers only expose `.git` when hidden
    // files are enabled), where the default tree excludes are dropped so the
    // user expression alone decides.
    let out = Command::new(bin())
        .args([
            "tree",
            "--hidden",
            "--no-default-excludes",
            "--no-ignore",
            "--format",
            "ndjson",
            "-I",
            r"\.git",
        ])
        .arg(dir.path())
        .output()
        .expect("spawn rtools");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("keep.txt"));
    let paths: Vec<String> = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["type"] == "node")
        .filter_map(|v| v["path"].as_str().map(str::to_string))
        .collect();
    assert!(
        !paths.iter().any(|p| p == ".git" || p.starts_with(".git/")),
        "escaped `\\.git` should exclude .git, got: {paths:?}"
    );
    assert!(paths.iter().any(|p| p == "keep.txt"));
}

#[test]
fn exclude_rooted_target_matches_target_at_any_depth() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "^target/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "target/out.txt"));
    assert!(
        !has_path(&paths, "src/target/nested.txt"),
        "`^target/` matches the trailing-slash component `target/` at any depth"
    );
    assert!(has_path(&paths, "target-file.txt"));
    assert!(has_path(&paths, "target_debug/notes.txt"));
    assert!(has_path(&paths, "src/targets/keep.txt"));
}

#[test]
fn exclude_specific_path_when_rooted_with_path() {
    let dir = filter_fixture();
    // The `^` anchors the whole expression to the full normalized path:
    // `src/target/` excludes only the `src/target` directory and its
    // contents. (On a case-insensitive filesystem a top-level `Target/`
    // cannot coexist with `target/`, so use `src/other/target` to show a
    // same-named directory at another depth stays.)
    let other = dir.path().join("src/other/target");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("keep.txt"), "HIT\n").unwrap();

    let paths = matched_paths(dir.path(), &["-I", "^src/target/"]);
    assert!(has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "src/other/target/keep.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
    assert!(!has_path(&paths, "src/target/build/nested-build.txt"));
    assert!(has_path(&paths, "src/main.txt"));
}

#[test]
fn exclude_nested_build_path() {
    let dir = filter_fixture();
    // `target/build` matches the `target/build` directory (full-path candidate)
    // at any depth, so `src/target/build/` stays untouched, as do the other
    // `target/` directories.
    let paths = matched_paths(dir.path(), &["-I", "target/build"]);
    assert!(!has_path(&paths, "target/build/artifact.txt"));
    assert!(has_path(&paths, "src/target/build/nested-build.txt"));
    assert!(has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "src/target/nested.txt"));

    // `build` / `build/` exclude any `build` directory.
    for expr in ["build", "build/"] {
        let paths = matched_paths(dir.path(), &["-I", expr]);
        assert!(!has_path(&paths, "src/target/build/nested-build.txt"));
        assert!(!has_path(&paths, "target/build/artifact.txt"));
    }
    // `target/build/` matches the trailing-slash full-path candidate for the
    // `target/build` directory (and its `target/` component), so the nested
    // `src/target/build/` stays.
    let paths = matched_paths(dir.path(), &["-I", "target/build/"]);
    assert!(!has_path(&paths, "target/build/artifact.txt"));
    assert!(has_path(&paths, "src/target/build/nested-build.txt"));
    assert!(has_path(&paths, "target/out.txt"));
    assert!(has_path(&paths, "src/target/nested.txt"));

    // `build` / `build/` exclude any `build` directory at any depth.
    for expr in ["build", "build/"] {
        let paths = matched_paths(dir.path(), &["-I", expr]);
        assert!(!has_path(&paths, "src/target/build/nested-build.txt"));
        assert!(!has_path(&paths, "target/build/artifact.txt"));
    }
}

#[test]
fn exclude_vendor_at_any_depth() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "vendor/"]);
    assert!(!has_path(&paths, "nested/vendor/lib.txt"));
    assert!(!has_path(&paths, "src/vendor/lib.txt"));
    assert!(!has_path(&paths, "vendor/lib.txt"));
    assert!(!has_path(&paths, "a/vendor/keep.txt"));
    assert!(has_path(&paths, "keep.txt"));
}

#[test]
fn exclude_with_spaces_in_path() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "dir with space"]);
    assert!(!has_path(&paths, "dir with space/file.txt"));
    assert!(has_path(&paths, "keep.txt"));
}

#[test]
fn include_and_exclude_combine() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["--include", "src/**", "-I", "target"]);
    assert!(has_path(&paths, "src/main.txt"));
    assert!(has_path(&paths, "src/targets/keep.txt"));
    assert!(!has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "src/target/nested.txt"));
}

#[test]
fn exclude_many_files_alternation() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..60 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "HIT\n").unwrap();
    }
    let paths = matched_paths(
        dir.path(),
        &["-I", r"^f0[0-9]\.txt$|^f1[0-9]\.txt$|^f2[0-9]\.txt$"],
    );
    assert!(has_path(&paths, "f30.txt"));
    assert!(has_path(&paths, "f59.txt"));
    assert!(!has_path(&paths, "f00.txt"));
    assert!(!has_path(&paths, "f29.txt"));
}

#[test]
fn exclude_invalid_regex_is_reported() {
    let dir = filter_fixture();
    let out = run(dir.path(), &["HIT", "-I", "([", "--format", "json"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "expected regex error, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("invalid") || stderr.contains("regex"),
        "expected regex error, got: {stderr}"
    );
}

#[test]
fn exclude_empty_regex_matches_nothing() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", ""]);
    assert_eq!(paths.len(), FILTER_FILES.len());
    assert!(has_path(&paths, "keep.txt"));
    assert!(has_path(&paths, "target/out.txt"));
}

#[test]
fn exclude_unicode_paths() {
    let dir = filter_fixture();
    let paths = matched_paths(dir.path(), &["-I", "café/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "café/naïve.txt"));

    // Escaped file-name regex.
    let paths = matched_paths(dir.path(), &["-I", r"naïve\.txt"]);
    assert!(!has_path(&paths, "café/naïve.txt"));
    assert!(has_path(&paths, "keep.txt"));

    // A bare file basename is not a candidate; it must be part of a component
    // or the full path.
    let paths = matched_paths(dir.path(), &["-I", "naïve"]);
    assert!(has_path(&paths, "café/naïve.txt"));
}

#[test]
fn exclude_case_sensitive_by_default_and_opt_in() {
    // Use only `Target/` (no lowercase `target/` in the same directory):
    // case-insensitive filesystems (e.g. default APFS temp dirs) would collide
    // the two names.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keep.txt"), "HIT\n").unwrap();
    std::fs::create_dir_all(dir.path().join("src/Target")).unwrap();
    std::fs::write(dir.path().join("src/Target/upper.txt"), "HIT\n").unwrap();

    // Case-sensitive by default: `target/` does not match `Target/`.
    let paths = matched_paths(dir.path(), &["-I", "target/"]);
    assert!(has_path(&paths, "src/Target/upper.txt"));
    assert!(has_path(&paths, "keep.txt"));

    // `Target/` matches the directory at any depth.
    let paths = matched_paths(dir.path(), &["-I", "Target/"]);
    assert!(!has_path(&paths, "src/Target/upper.txt"));

    // `(?i)` opts into case-insensitive matching.
    let paths = matched_paths(dir.path(), &["-I", "(?i)target/"]);
    assert!(!has_path(&paths, "src/Target/upper.txt"));
}

#[test]
fn exclude_same_name_directories_at_different_depths() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "keep.txt",
        "x/vendor/keep.txt",
        "x/y/vendor/keep.txt",
        "x/y/z/vendor/keep.txt",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "HIT\n").unwrap();
    }

    // Component expression `vendor/` excludes every depth.
    let paths = matched_paths(dir.path(), &["-I", "vendor/"]);
    assert!(has_path(&paths, "keep.txt"));
    assert!(!has_path(&paths, "x/vendor/keep.txt"));
    assert!(!has_path(&paths, "x/y/vendor/keep.txt"));
    assert!(!has_path(&paths, "x/y/z/vendor/keep.txt"));

    // A path-anchored directory prefix (`^x/vendor/`) pins the directory at
    // its depth: the same-named directory nested deeper stays.
    let paths = matched_paths(dir.path(), &["-I", "^x/vendor/"]);
    assert!(!has_path(&paths, "x/vendor/keep.txt"));
    assert!(has_path(&paths, "x/y/vendor/keep.txt"));
}

#[test]
fn exclude_backslash_expression_does_not_match_unix_slash_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("target/out.txt");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "HIT\n").unwrap();

    // A backslash is never a separator: candidates use `/` on every platform,
    // and expressions are never rewritten. `target\\out\.txt` matches the
    // literal characters `target` + `\` + `out` + `.` + `txt` (because `\.`
    // is an escaped dot), which is not the path `target/out.txt`.
    let paths = matched_paths(dir.path(), &["-I", r"target\\out\.txt"]);
    assert!(has_path(&paths, "target/out.txt"));

    // The `/` form does match the normalized path.
    let paths = matched_paths(dir.path(), &["-I", r"target/out\.txt"]);
    assert!(!has_path(&paths, "target/out.txt"));
}

#[test]
fn exclude_directory_expression_does_not_match_regular_file_of_same_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("target"), "HIT\n").unwrap();
    let nested = dir.path().join("nested/target");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    std::fs::write(&nested, "HIT\n").unwrap();
    let real = dir.path().join("real/target");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("file.txt"), "HIT\n").unwrap();

    let paths = matched_paths(dir.path(), &["-I", r"^target/$"]);
    // Regular files named `target` are not directories: they stay.
    assert!(has_path(&paths, "target"));
    assert!(has_path(&paths, "nested/target"));
    // The directory `real/target/` matches at any depth via its `target/`
    // component candidate.
    assert!(!has_path(&paths, "real/target/file.txt"));
}
