use super::filters::{split_includes, FileFilters};
use super::report::TreeOptions;
use super::scanner::scan;
use super::tokenizer::{Tokenizer, TokenizerKind};

#[test]
fn exclude_regex_matches_components() {
    let f = FileFilters::new(&[r"^(?:\.git|target|node_modules)$".into()], &[]).unwrap();
    assert!(f.is_excluded_path(std::path::Path::new("target")));
    assert!(f.is_excluded_path(std::path::Path::new("crates/x/target")));
    assert!(f.is_excluded_path(std::path::Path::new(".git/HEAD")));
    assert!(!f.is_excluded_path(std::path::Path::new("targets")));
    assert!(!f.is_excluded_path(std::path::Path::new("src/main.rs")));
}

#[test]
fn include_glob_filters_files_only() {
    let f = FileFilters::new(&[], &["*.rs".into(), "*.py".into()]).unwrap();
    assert!(f.is_included_path(std::path::Path::new("src/main.rs")));
    assert!(f.is_included_path(std::path::Path::new("deep/nested/x.py")));
    assert!(!f.is_included_path(std::path::Path::new("Cargo.toml")));
}

#[test]
fn split_includes_respects_braces() {
    assert_eq!(split_includes("*.rs,*.py"), vec!["*.rs", "*.py"]);
    assert_eq!(split_includes("*.{rs,py},*.ts"), vec!["*.{rs,py}", "*.ts"]);
    assert_eq!(split_includes(" , "), Vec::<String>::new());
    assert_eq!(split_includes(""), Vec::<String>::new());
}

#[test]
fn statistics_invariants_hold_for_fixture() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn main() {}\n// note\n\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "hello\n").unwrap();
    let opts = TreeOptions {
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    };
    let r = scan(dir.path(), opts).unwrap();
    let s = &r.statistics;
    assert_eq!(s.total_lines, s.non_empty_lines + s.blank_lines);
    assert_eq!(s.non_empty_lines, s.code_lines + s.comment_lines);
    assert!(s.total_bytes >= s.text_bytes);
    assert_eq!(r.skipped.total_files, s.skipped_files);
    assert_eq!(r.root_node.size_bytes, s.total_bytes);
}

fn scan_paths(dir: &std::path::Path, options: TreeOptions) -> Vec<String> {
    let report = scan(dir, options).unwrap();
    fn collect(node: &super::report::TreeNode, out: &mut Vec<String>) {
        for child in &node.children {
            if child.children.is_empty() {
                out.push(child.path.clone());
            }
            collect(child, out);
        }
    }
    let mut out = Vec::new();
    collect(&report.root_node, &mut out);
    out
}

fn tree_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "keep.txt",
        "target/out.txt",
        "src/target/nested.txt",
        "src/vendor/lib.txt",
        "vendor/lib.txt",
        "nested/vendor/lib.txt",
        "src/main.rs",
        "docs/readme.md",
        "target_debug/notes.txt",
        "src/targets/keep.txt",
        "dir with space/file.txt",
        "target/build/artifact.txt",
        "Target/upper.txt",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "content\n").unwrap();
    }
    dir
}

fn base_options() -> TreeOptions {
    TreeOptions {
        tokenizer: TokenizerKind::Approx,
        respect_gitignore: false,
        ..TreeOptions::default()
    }
}

#[test]
fn exclude_directory_semantics_matrix() {
    let dir = tree_fixture();
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "target",
            &[
                "src/target/nested.txt",
                "target/build/artifact.txt",
                "target/out.txt",
            ],
            &["keep.txt", "src/targets/keep.txt", "target_debug/notes.txt"],
        ),
        (
            "target/",
            &[
                "src/target/nested.txt",
                "target/build/artifact.txt",
                "target/out.txt",
            ],
            &["keep.txt", "src/targets/keep.txt", "target_debug/notes.txt"],
        ),
        (
            r"^target/",
            &[
                "src/target/nested.txt",
                "target/build/artifact.txt",
                "target/out.txt",
            ],
            &["keep.txt", "src/targets/keep.txt", "target_debug/notes.txt"],
        ),
        (
            r"^target/$",
            &[
                "src/target/nested.txt",
                "target/build/artifact.txt",
                "target/out.txt",
            ],
            &["keep.txt", "src/targets/keep.txt"],
        ),
        (
            r"^src/target$",
            &["src/target/nested.txt"],
            &["target/out.txt", "keep.txt"],
        ),
        (
            r"^nested/vendor/",
            &["nested/vendor/lib.txt"],
            &["src/vendor/lib.txt", "vendor/lib.txt", "keep.txt"],
        ),
        (
            "vendor/",
            &[
                "src/vendor/lib.txt",
                "nested/vendor/lib.txt",
                "vendor/lib.txt",
            ],
            &["keep.txt", "src/main.rs"],
        ),
        (
            r"target/|\.git/",
            &[
                "src/target/nested.txt",
                "target/build/artifact.txt",
                "target/out.txt",
            ],
            &["keep.txt"],
        ),
        (
            "target/build",
            &["target/build/artifact.txt"],
            &["target/out.txt", "src/target/nested.txt", "keep.txt"],
        ),
        (
            r"(?i)TARGET/",
            &[
                "src/target/nested.txt",
                "target/build/artifact.txt",
                "target/out.txt",
                "Target/upper.txt",
            ],
            &["keep.txt"],
        ),
        (
            r"^Target/",
            &["Target/upper.txt"],
            &["target/out.txt", "src/target/nested.txt", "keep.txt"],
        ),
        (
            r"dir with space",
            &["dir with space/file.txt"],
            &["keep.txt"],
        ),
    ];

    for (pattern, excluded, preserved) in cases {
        let opts = TreeOptions {
            excludes: vec![(*pattern).to_string()],
            ..base_options()
        };
        let paths = scan_paths(dir.path(), opts);
        for p in *excluded {
            assert!(
                !paths.iter().any(|x| x == p),
                "pattern {pattern:?}: {p} should be excluded, got {paths:?}"
            );
        }
        for p in *preserved {
            assert!(
                paths.iter().any(|x| x == p),
                "pattern {pattern:?}: {p} should be preserved, got {paths:?}"
            );
        }
    }
}

#[test]
fn exclude_alternation_and_empty_expression_handling() {
    let dir = tree_fixture();
    let opts = TreeOptions {
        excludes: vec![r"target/|\.git|vendor/".into()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert!(!paths.iter().any(|p| p.starts_with("target/")));
    assert!(!paths.iter().any(|p| p.starts_with("vendor/")));
    assert!(!paths.iter().any(|p| p.starts_with("nested/vendor/")));
    assert!(paths.iter().any(|p| p == "keep.txt"));

    // An empty regex compiles and is anchored as `^(?:)$`, which matches only
    // the empty path; every real path is preserved.
    let opts = TreeOptions {
        excludes: vec![String::new()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert!(
        paths.iter().any(|p| p == "keep.txt"),
        "empty regex should not exclude real paths, got {paths:?}"
    );
}

#[test]
fn exclude_invalid_regex_is_rejected() {
    let err = match FileFilters::new(&["(".into()], &[]) {
        Ok(_) => panic!("invalid regex should fail to compile"),
        Err(e) => e,
    };
    assert!(
        matches!(err, super::report::TreeError::InvalidExclude { .. }),
        "expected InvalidExclude, got {err:?}"
    );
}

#[test]
fn exclude_and_include_interact() {
    let dir = tree_fixture();
    let opts = TreeOptions {
        excludes: vec!["vendor/".into()],
        includes: vec!["*.rs".into()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert_eq!(paths, vec!["src/main.rs".to_string()]);

    // Directories are traversed even when the include glob matches only files.
    let opts = TreeOptions {
        excludes: vec!["src/target/".into()],
        includes: vec!["*.rs".into()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert_eq!(paths, vec!["src/main.rs".to_string()]);
}

#[test]
fn exclude_does_not_match_windows_separator_expression_on_unix() {
    // Expressions use `/`. A Windows-style `target\\` expression is not
    // normalized into `target/`; it simply doesn't match Unix-style paths.
    let dir = tree_fixture();
    let opts = TreeOptions {
        excludes: vec![r"target\\".into()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert!(paths.iter().any(|p| p == "target/out.txt"));
}

#[test]
fn exclude_nested_same_name_directories_at_different_depths() {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "a/vendor/v.txt",
        "a/b/vendor/v.txt",
        "a/b/c/vendor/v.txt",
        "a/b/c/keep.txt",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }
    let opts = TreeOptions {
        excludes: vec!["vendor/".into()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert_eq!(paths, vec!["a/b/c/keep.txt".to_string()]);

    // Anchoring by full path is depth-precise.
    let opts = TreeOptions {
        excludes: vec![r"^a/vendor/$".into()],
        ..base_options()
    };
    let paths = scan_paths(dir.path(), opts);
    assert!(!paths.iter().any(|p| p.starts_with("a/vendor/")));
    assert!(paths.iter().any(|p| p == "a/b/vendor/v.txt"));
    assert!(paths.iter().any(|p| p == "a/b/c/vendor/v.txt"));
}

#[test]
fn filter_matched_counts_excludes_and_includes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("skipme")).unwrap();
    std::fs::write(dir.path().join("keep.rs"), "").unwrap();
    let opts = TreeOptions {
        excludes: vec![r"^(?:skipme)$".into()],
        includes: vec!["*.rs".into()],
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    };
    let r = scan(dir.path(), opts).unwrap();
    assert_eq!(r.filter_matches.excluded_paths, 1);
    assert_eq!(r.filter_matches.included_files, 1);
}

#[test]
fn hidden_excluded_entry_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(dir.path().join("keep.rs"), "").unwrap();
    let opts = TreeOptions {
        excludes: vec![r"\.git".into()],
        include_hidden: false,
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    };
    let r = scan(dir.path(), opts).unwrap();
    assert_eq!(
        r.filter_matches.excluded_paths, 1,
        "excluded hidden entry should be counted"
    );
    assert!(!r.root_node.children.iter().any(|c| c.name == ".git"));
}

#[test]
fn exclude_default_directory_patterns() {
    let dir = tempfile::tempdir().unwrap();
    for (name, rel) in [
        (".git", ".git/HEAD"),
        ("target", "target/out"),
        ("node_modules", "node_modules/x.js"),
    ] {
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
        std::fs::write(dir.path().join(rel), "x").unwrap();
    }
    std::fs::write(dir.path().join("keep.txt"), "x").unwrap();
    let opts = TreeOptions {
        tokenizer: TokenizerKind::Approx,
        include_hidden: true,
        respect_gitignore: false,
        ..TreeOptions::default()
    };
    let paths = scan_paths(dir.path(), opts);
    assert_eq!(paths, vec!["keep.txt".to_string()]);
}

#[test]
fn exclude_path_kind_distinguishes_files_and_directories() {
    let f = FileFilters::new(&[r"^foo/$".into()], &[]).unwrap();
    // A file named `foo` is not directory-shaped.
    assert!(!f.is_excluded_path_kind(std::path::Path::new("foo"), false));
    // A directory named `foo` is.
    assert!(f.is_excluded_path_kind(std::path::Path::new("foo"), true));
    // A file underneath the directory is excluded via its directory prefix.
    assert!(f.is_excluded_path_kind(std::path::Path::new("foo/bar.txt"), false));
    // A file directly named `foo` at root is not excluded by `^foo/$`.
    assert!(!f.is_excluded_path(std::path::Path::new("foo")));
}

#[test]
fn exclude_entry_exact_is_conservative_for_anchored_dir_patterns() {
    let f = FileFilters::new(&[r"^target/".into()], &[]).unwrap();
    assert!(!f.is_excluded_entry_exact(std::path::Path::new("target")));
    assert!(f.is_excluded_path_kind(std::path::Path::new("target"), true));
    assert!(f.is_excluded_path_kind(std::path::Path::new("src/target"), true));
    assert!(!f.is_excluded_entry_exact(std::path::Path::new("src/target")));

    let f = FileFilters::new(&[r"^src/target/".into()], &[]).unwrap();
    assert!(f.is_excluded_path_kind(std::path::Path::new("src/target"), true));
    assert!(!f.is_excluded_path_kind(std::path::Path::new("src/other/src/target"), true));
}

#[test]
fn test_approx_tokenizer() {
    let tokenizer = Tokenizer::new(TokenizerKind::Approx).expect("approx tokenizer builds");

    assert_eq!(tokenizer.count(""), 0);
    assert_eq!(tokenizer.count("1234"), 1);
    assert_eq!(tokenizer.count("12345678"), 2);
}

#[test]
fn test_tokenizer_kinds() {
    assert!(Tokenizer::new(TokenizerKind::Cl100kBase).is_ok());
    assert!(Tokenizer::new(TokenizerKind::O200kBase).is_ok());
}

#[test]
fn test_default_options() {
    let options = TreeOptions::default();

    assert_eq!(options.tokenizer, TokenizerKind::Cl100kBase);
    assert!(options.max_depth.is_none());
    assert!(!options.follow_symlinks);
    assert!(!options.include_hidden);
    assert!(options.respect_gitignore);
    assert_eq!(options.max_file_size, 2 * 1024 * 1024);
    assert_eq!(options.max_nodes, 100_000);
    assert!(!options.summary);
}
