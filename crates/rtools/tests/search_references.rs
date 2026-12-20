use rtools::search::references::{search_references, SearchReferencesOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

#[test]
fn references_finds_use_call_other() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        r"use crate::foo;
fn bar() { foo(); }
fn baz() {
    let _ = foo + 1;
}
",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.method, "ast");
    assert_eq!(report.count, report.references.len() as u64);
    assert!(report.references.iter().any(|r| r.kind == "use"));
    assert!(report.references.iter().any(|r| r.kind == "call"));
    assert!(report.references.iter().any(|r| r.kind == "other"));
}

#[test]
fn references_ast_ignores_string_literals() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        r#"fn foo() {}
fn main() {
    let _ = "foo is great";
    foo();
    let _ = "./foo";
}
"#,
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.method, "ast");
    let lines: Vec<u64> = report.references.iter().map(|r| r.line).collect();
    assert_eq!(
        lines,
        vec![1, 4],
        "string literals (lines 3, 5) excluded; got: {:?}",
        report
            .references
            .iter()
            .map(|r| (r.line, r.content.clone()))
            .collect::<Vec<_>>()
    );
    assert_eq!(report.references[0].kind, "other");
    assert_eq!(report.references[1].kind, "call");
}

#[test]
fn references_ast_finds_multiple_calls() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        "fn main() {\n    foo();\n    foo();\n}\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.method, "ast");
    assert_eq!(report.count, 2);
    assert!(report.references.iter().all(|r| r.kind == "call"));
}

#[test]
fn references_empty_symbol_is_invalid() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "".to_string(),
        ..SearchReferencesOptions::default()
    };
    assert!(search_references(&ctx, opts).is_err());
}

#[test]
fn references_max_results_truncates() {
    let dir = TempDir::new().unwrap();
    let content = "foo();\n".repeat(20);
    fs::write(dir.path().join("main.rs"), content).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        max_results: 3,
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 3);
    assert_eq!(report.references.len(), 3);
    assert!(report.truncated);
}

#[test]
fn references_does_not_match_substrings() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        "foo();\nfoobar();\nmy_foo();\nfoo1();\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(
        report.count,
        1,
        "only `foo()` should match, got: {:?}",
        report
            .references
            .iter()
            .map(|r| r.content.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(report.references[0].content, "foo();");
    assert_eq!(report.references[0].kind, "call");
}

#[test]
fn references_multiple_occurrences_per_line() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "foo(foo, foo);\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 3, "all three occurrences must be reported");
    let columns: Vec<u64> = report.references.iter().map(|r| r.column).collect();
    assert_eq!(columns, vec![1, 5, 10]);
}

#[test]
fn references_special_regex_chars_in_symbol() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "a.b();\naXb();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "a.b".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].content, "a.b();");
}

#[test]
fn references_classifies_import() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.ts"), "import foo from './foo';\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].kind, "import");
}

#[test]
fn references_classifies_impl() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "impl foo {\n}\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].kind, "impl");
}

#[test]
fn references_include_glob_filters() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/a.rs"), "foo();\n").unwrap();
    fs::write(dir.path().join("b.rs"), "foo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        include: vec!["src/*.rs".to_string()],
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].path, "src/a.rs");
}

#[test]
fn references_hidden_files_skipped() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "foo();\n").unwrap();
    fs::write(dir.path().join(".hidden.rs"), "foo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].path, "a.rs");
}

#[test]
fn references_gitignored_files_skipped() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join(".gitignore"), "vendor/\n").unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("vendor/lib.rs"), "foo();\n").unwrap();
    fs::write(dir.path().join("main.rs"), "foo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].path, "main.rs");
}

#[test]
fn references_file_path_works() {
    // PR-2: `path` may be a file.
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("file.txt"), "foo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        path: "file.txt".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].path, "file.txt");
    assert_eq!(report.references[0].kind, "call");
}

#[test]
fn references_rust_file_path_works() {
    let dir = TempDir::new().unwrap();
    // `foo();` must live inside a function body — a module-scope expression
    // is not valid Rust and would force the regex fallback path.
    fs::write(
        dir.path().join("main.rs"),
        "fn foo() {}\nfn main() { foo(); }\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        path: "main.rs".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.method, "ast");
    assert!(report.references.iter().any(|r| r.kind == "call"));
}

#[test]
fn references_file_path_ignores_include_with_warning() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "foo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        path: "a.rs".to_string(),
        include: vec!["*.py".to_string()],
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert!(report.count >= 1);
    assert!(!report.warnings.is_empty());
    assert!(report.warnings.iter().any(|w| w.contains("--include")));
}

#[test]
fn references_outside_workspace_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        path: "../".to_string(),
        ..SearchReferencesOptions::default()
    };
    assert!(search_references(&ctx, opts).is_err());
}

#[test]
fn references_max_results_zero_is_unlimited() {
    let dir = TempDir::new().unwrap();
    let content = "foo();\n".repeat(20);
    fs::write(dir.path().join("a.rs"), content).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        max_results: 0,
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 20);
    assert!(!report.truncated);
}

#[test]
fn references_exact_limit_not_truncated() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "foo();\nfoo();\nfoo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        max_results: 3,
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 3);
    assert!(!report.truncated, "exact-limit must not be truncated");
}

#[test]
fn references_truncated_when_more_available() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "foo();\n".repeat(5)).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        max_results: 3,
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 3);
    assert!(report.truncated);
}

#[test]
fn references_multiple_files_aggregate() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "foo();\n").unwrap();
    fs::write(dir.path().join("b.rs"), "foo();\nfoo();\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 3);
    assert!(report.references.iter().any(|r| r.path == "a.rs"));
    assert!(report.references.iter().any(|r| r.path == "b.rs"));
}

#[test]
fn references_empty_workspace_returns_empty() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 0);
    assert!(!report.truncated);
    assert_eq!(report.method, "regex");
}

#[test]
fn references_ignores_matches_inside_string_literals() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        "fn foo() {}\nlet msg = \"foo is great\";\nfoo();\nlet path = \"./foo\";\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    // Real-world expectation: declarations and calls are references;
    // string-literal contents are NOT. Lines 2 and 4 must be excluded.
    let lines: Vec<u64> = report.references.iter().map(|r| r.line).collect();
    assert_eq!(
        lines,
        vec![1, 3],
        "expected decl (line 1) + call (line 3), string literals (2, 4) excluded; got: {:?}",
        report
            .references
            .iter()
            .map(|r| (r.line, r.content.clone()))
            .collect::<Vec<_>>()
    );
    let decl = &report.references[0];
    assert_eq!(decl.content, "fn foo() {}");
    assert_eq!(decl.kind, "other");
    let call = &report.references[1];
    assert_eq!(call.content, "foo();");
    assert_eq!(call.kind, "call");
}

#[test]
fn references_handles_escaped_quotes_in_strings() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        "let s = \"esc \\\" foo still in string\";\nfoo();\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].line, 2);
}

// --- PR-7 (D5): `--exclude` ---

#[test]
fn references_exclude_filters() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("vendor/lib.rs"), "fn main() { foo(); }\n").unwrap();
    fs::write(dir.path().join("main.rs"), "fn main() { foo(); }\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        exclude: vec!["vendor".to_string()],
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.references[0].path, "main.rs");
}

#[test]
fn references_file_path_ignores_exclude_with_warning() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("a.rs"),
        "fn foo() {}\nfn main() { foo(); }\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = SearchReferencesOptions {
        symbol: "foo".to_string(),
        path: "a.rs".to_string(),
        exclude: vec!["a\\.rs".to_string()],
        ..SearchReferencesOptions::default()
    };
    let report = search_references(&ctx, opts).unwrap();
    assert!(report.count >= 1);
    assert!(!report.warnings.is_empty());
    assert!(report.warnings.iter().any(|w| w.contains("--exclude")));
}

// --- PR-4 (D4): `--include-strings` ---

#[test]
fn references_include_strings_regex_path_keeps_string_matches() {
    let dir = TempDir::new().unwrap();
    // Non-Rust file → regex path (AST only applies to `.rs`).
    fs::write(dir.path().join("a.py"), "foo()\nmsg = \"foo is here\"\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();

    let r_default = search_references(
        &ctx,
        SearchReferencesOptions {
            symbol: "foo".to_string(),
            ..SearchReferencesOptions::default()
        },
    )
    .unwrap();
    assert_eq!(r_default.count, 1, "default skips string matches");

    let r_strings = search_references(
        &ctx,
        SearchReferencesOptions {
            symbol: "foo".to_string(),
            include_strings: true,
            ..SearchReferencesOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        r_strings.count, 2,
        "--include-strings keeps matches inside string literals"
    );
}

// --- `--exclude` CLI filter semantics (same contract as `search text`) ---

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run_cli(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new(bin());
    cmd.args(["search", "references"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

/// Python files (regex fallback path) that all call `foo()`.
const REFERENCE_FILES: &[&str] = &[
    "keep.py",
    "target/out.py",
    "src/target/nested.py",
    "src/targets/keep.py",
    "vendor/lib.py",
    "src/vendor/lib.py",
    "nested/vendor/lib.py",
    "dir with space/file.py",
    "café/naïve.py",
];

fn reference_fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    for rel in REFERENCE_FILES {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "foo()\n").unwrap();
    }
    dir
}

fn cli_reference_paths(dir: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["foo", "--format", "json"];
    args.extend_from_slice(extra);
    let out = run_cli(dir, &args);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut paths: Vec<String> = v["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap().to_string())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

#[test]
fn cli_exclude_trailing_slash_alternation_unicode_and_invalid() {
    let dir = reference_fixture();
    let paths = cli_reference_paths(dir.path(), &["-I", "target/"]);
    assert!(paths.contains(&"keep.py".to_string()));
    assert!(!paths.contains(&"target/out.py".to_string()));
    assert!(!paths.contains(&"src/target/nested.py".to_string()));
    assert!(paths.contains(&"src/targets/keep.py".to_string()));

    let paths = cli_reference_paths(dir.path(), &["-I", r"target/|vendor/"]);
    assert!(paths.contains(&"keep.py".to_string()));
    assert!(!paths
        .iter()
        .any(|p| p.starts_with("target/") || p.starts_with("vendor/")));
    assert!(!paths.iter().any(|p| p.starts_with("src/vendor/")));

    let paths = cli_reference_paths(dir.path(), &["-I", "café/"]);
    assert!(!paths.contains(&"café/naïve.py".to_string()));

    let out = run_cli(dir.path(), &["foo", "-I", "([", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1));

    let all = cli_reference_paths(dir.path(), &["-I", ""]);
    assert_eq!(all.len(), REFERENCE_FILES.len());
}

#[test]
fn cli_exclude_same_name_directories_at_different_depths() {
    let dir = TempDir::new().unwrap();
    for rel in [
        "x/vendor/a.py",
        "x/y/vendor/b.py",
        "x/y/z/vendor/c.py",
        "keep.py",
    ] {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "foo()\n").unwrap();
    }
    let paths = cli_reference_paths(dir.path(), &["-I", "^x/vendor/"]);
    assert!(paths.contains(&"keep.py".to_string()));
    assert!(!paths.contains(&"x/vendor/a.py".to_string()));
    assert!(paths.contains(&"x/y/vendor/b.py".to_string()));
    assert!(paths.contains(&"x/y/z/vendor/c.py".to_string()));
}
