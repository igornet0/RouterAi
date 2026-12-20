use rtools::search::symbols::{search_symbols, SearchSymbolsOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

fn ctx_for(dir: &TempDir) -> ToolContext {
    ToolContext::new(dir.path()).unwrap()
}

#[test]
fn symbols_finds_rust_fn_struct_enum() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        r"fn main() {}
pub struct Foo;
enum Bar {}
",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert_eq!(report.method, "ast");
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "main" && s.kind == "fn"));
    assert!(report.symbols.iter().any(|s| s.name == "Foo"
        && s.kind == "struct"
        && s.visibility.as_deref() == Some("public")));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Bar" && s.kind == "enum"));
}

#[test]
fn symbols_finds_python_def_class() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("app.py"),
        r"def hello():
    pass

class Foo:
    pass
",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "hello" && s.kind == "def"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Foo" && s.kind == "class"));
}

#[test]
fn symbols_finds_ts_function_class_interface() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("app.ts"),
        r"export function main() {}
export class Foo {}
interface Bar {}
",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "main" && s.kind == "function"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Foo" && s.kind == "class"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Bar" && s.kind == "interface"));
}

#[test]
fn symbols_kind_filter() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        r"fn f() {}
struct S;
",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        kind: Some("struct".to_string()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.iter().all(|s| s.kind == "struct"));
    assert!(report.symbols.iter().any(|s| s.name == "S"));
}

#[test]
fn symbols_name_pattern_filter() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        r"fn foo() {}
fn bar() {}
",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        name_pattern: Some("^f".to_string()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "foo"));
    assert!(!report.symbols.iter().any(|s| s.name == "bar"));
}

#[test]
fn symbols_max_symbols_truncates() {
    let dir = TempDir::new().unwrap();
    let mut content = String::new();
    for i in 0..10 {
        content.push_str(&format!("fn f{i}() {{}}\n"));
    }
    fs::write(dir.path().join("lib.rs"), content).unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        max_symbols: 3,
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 3);
    assert!(report.truncated);
}

#[test]
fn symbols_finds_methods_inside_impl() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "struct Foo;\n\nimpl Foo {\n    pub fn new() -> Self { Foo }\n    fn private_method(&self) {}\n}\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Foo" && s.kind == "struct"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Foo" && s.kind == "impl"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "new" && s.kind == "fn" && s.visibility.as_deref() == Some("public")));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "private_method" && s.kind == "fn"));
}

#[test]
fn symbols_impl_captures_type_not_trait() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "impl Display for Foo {\n}\n").unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Foo" && s.kind == "impl"));
    assert!(!report
        .symbols
        .iter()
        .any(|s| s.name == "Display" && s.kind == "impl"));
}

#[test]
fn symbols_finds_trait_type_const_mod() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "pub trait MyTrait {}\npub type Alias = u32;\npub const MAX: u32 = 10;\npub mod helpers;\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "MyTrait" && s.kind == "trait"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "Alias" && s.kind == "type"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "MAX" && s.kind == "const"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "helpers" && s.kind == "mod"));
}

#[test]
fn symbols_restricted_visibility_forms() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "pub(crate) fn helper() {}\npub(super) fn above() {}\npub(in crate::utils) fn scoped() {}\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    for name in ["helper", "above", "scoped"] {
        let sym = report
            .symbols
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(sym.kind, "fn", "{name}");
        assert_eq!(sym.visibility.as_deref(), Some("public"), "{name}");
    }
}

#[test]
fn symbols_modifiers_async_unsafe_const() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "pub async fn async_fn() {}\npub unsafe fn unsafe_fn() {}\npub const fn const_fn() {}\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    for name in ["async_fn", "unsafe_fn", "const_fn"] {
        assert!(
            report
                .symbols
                .iter()
                .any(|s| s.name == name && s.kind == "fn"),
            "missing {name}"
        );
    }
}

#[test]
fn symbols_mixed_language_workspace() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("main.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.path().join("app.py"), "def run():\n    pass\n").unwrap();
    fs::write(dir.path().join("boot.ts"), "export function boot() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "main" && s.kind == "fn" && s.path == "main.rs"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "run" && s.kind == "def" && s.path == "app.py"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "boot" && s.kind == "function" && s.path == "boot.ts"));
}

#[test]
fn symbols_hidden_files_skipped() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("main.rs"), "fn visible() {}\n").unwrap();
    fs::write(dir.path().join(".hidden.rs"), "fn hidden() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "visible"));
    assert!(!report.symbols.iter().any(|s| s.name == "hidden"));
}

#[test]
fn symbols_gitignored_files_skipped() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join(".gitignore"), "build/\n").unwrap();
    fs::write(dir.path().join("main.rs"), "fn visible() {}\n").unwrap();
    fs::create_dir(dir.path().join("build")).unwrap();
    fs::write(dir.path().join("build/generated.rs"), "fn generated() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "visible"));
    assert!(!report.symbols.iter().any(|s| s.name == "generated"));
}

#[test]
fn symbols_include_glob_filters() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "fn in_src() {}\n").unwrap();
    fs::write(dir.path().join("vendor/lib.rs"), "fn in_vendor() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        include: vec!["src/*.rs".to_string()],
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "in_src"));
    assert!(!report.symbols.iter().any(|s| s.name == "in_vendor"));
}

#[test]
fn symbols_empty_workspace_returns_empty() {
    let dir = TempDir::new().unwrap();
    let ctx = ctx_for(&dir);
    let report = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    assert!(report.symbols.is_empty());
    assert!(!report.truncated);
    assert_eq!(report.method, "regex");
}

#[test]
fn symbols_max_symbols_zero_is_unlimited() {
    let dir = TempDir::new().unwrap();
    let content: String = (0..20).map(|i| format!("fn f{i}() {{}}\n")).collect();
    fs::write(dir.path().join("lib.rs"), content).unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        max_symbols: 0,
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 20);
    assert!(!report.truncated);
}

#[test]
fn symbols_exact_limit_not_truncated() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        max_symbols: 3,
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 3);
    assert!(
        !report.truncated,
        "exactly-limit result must not be marked truncated"
    );
}

#[test]
fn symbols_invalid_glob_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        include: vec!["[invalid".to_string()],
        ..SearchSymbolsOptions::default()
    };
    assert!(search_symbols(&ctx, opts).is_err());
}

#[test]
fn symbols_invalid_name_pattern_errors() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn a() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        name_pattern: Some("([".to_string()),
        ..SearchSymbolsOptions::default()
    };
    assert!(search_symbols(&ctx, opts).is_err());
}

#[test]
fn symbols_path_outside_workspace_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        path: "../".to_string(),
        ..SearchSymbolsOptions::default()
    };
    assert!(search_symbols(&ctx, opts).is_err());
}

#[test]
fn symbols_file_path_with_unsupported_ext_returns_empty() {
    // PR-2: `path` may be a file. A `.txt` file yields no symbols
    // (unsupported extension), not an error.
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("file.txt"), "fn a() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        path: "file.txt".to_string(),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.is_empty());
}

#[test]
fn symbols_rust_file_path_finds_symbols() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn alpha() {}\nfn beta() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        path: "lib.rs".to_string(),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.method, "ast");
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "alpha" && s.path == "lib.rs"));
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "beta" && s.path == "lib.rs"));
}

#[test]
fn symbols_file_path_ignores_include_with_warning() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn inside() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        path: "lib.rs".to_string(),
        include: vec!["*.py".to_string()], // would exclude lib.rs
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "inside"));
    assert!(!report.warnings.is_empty(), "expected warning");
    assert!(report.warnings.iter().any(|w| w.contains("--include")));
}

#[test]
fn symbols_kind_filter_is_per_language() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("app.py"),
        "def foo():\n    pass\nclass Bar:\n    pass\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        kind: Some("def".to_string()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report
        .symbols
        .iter()
        .any(|s| s.name == "foo" && s.kind == "def"));
    assert!(!report.symbols.iter().any(|s| s.name == "Bar"));
}

#[test]
fn symbols_empty_name_pattern_means_no_filter() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        name_pattern: Some(String::new()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 2);
}

// --- PR-3 (A1): optional positional SYMBOL ---

#[test]
fn symbols_symbol_exact_match() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "fn cmd_scan() {}\nfn cmd_scan_all() {}\nfn other() {}\n",
    )
    .unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        symbol: Some("cmd_scan".to_string()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 1);
    assert_eq!(report.symbols[0].name, "cmd_scan");
}

#[test]
fn symbols_symbol_treats_regex_metachars_literally() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn a() {}\nfn aXb() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        symbol: Some("a.b".to_string()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    // No symbol is literally named `a.b`; and `a.b` must not be
    // interpreted as a regex (which would match `aXb`).
    assert!(report.symbols.is_empty());
}

#[test]
fn symbols_symbol_ignored_when_name_pattern_present() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn foo() {}\nfn bar() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        symbol: Some("foo".to_string()),
        name_pattern: Some("^b".to_string()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 1);
    assert_eq!(report.symbols[0].name, "bar");
}

#[test]
fn symbols_empty_symbol_means_no_filter() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        symbol: Some(String::new()),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 2);
}

#[test]
fn symbols_symbol_with_restricted_path() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/a.rs"), "fn target() {}\n").unwrap();
    fs::write(dir.path().join("b.rs"), "fn target() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        symbol: Some("target".to_string()),
        path: "src".to_string(),
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert_eq!(report.symbols.len(), 1);
    assert_eq!(report.symbols[0].path, "src/a.rs");
}

// --- PR-4 (B2): deterministic sort ---

// --- PR-7 (D5): `--exclude` ---

#[test]
fn symbols_exclude_filters() {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(dir.path().join("vendor/lib.rs"), "fn in_vendor() {}\n").unwrap();
    fs::write(dir.path().join("src.rs"), "fn in_src() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        exclude: vec!["vendor".to_string()],
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "in_src"));
    assert!(!report.symbols.iter().any(|s| s.name == "in_vendor"));
}

#[test]
fn symbols_file_path_ignores_exclude_with_warning() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("lib.rs"), "fn inside() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        path: "lib.rs".to_string(),
        exclude: vec!["lib\\.rs".to_string()],
        ..SearchSymbolsOptions::default()
    };
    let report = search_symbols(&ctx, opts).unwrap();
    assert!(report.symbols.iter().any(|s| s.name == "inside"));
    assert!(!report.warnings.is_empty(), "expected warning");
    assert!(report.warnings.iter().any(|w| w.contains("--exclude")));
}

#[test]
fn symbols_deterministic_across_runs() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("a")).unwrap();
    fs::create_dir_all(dir.path().join("b")).unwrap();
    fs::write(dir.path().join("a/one.rs"), "fn zeta() {}\nfn alpha() {}\n").unwrap();
    fs::write(dir.path().join("b/two.rs"), "struct Beta;\nstruct Gamma;\n").unwrap();
    fs::write(dir.path().join("root.py"), "def delta():\n    pass\n").unwrap();
    let ctx = ctx_for(&dir);
    let r1 = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    let r2 = search_symbols(&ctx, SearchSymbolsOptions::default()).unwrap();
    let keys1: Vec<_> = r1
        .symbols
        .iter()
        .map(|s| {
            (
                s.path.clone(),
                s.line,
                s.column,
                s.kind.clone(),
                s.name.clone(),
            )
        })
        .collect();
    let keys2: Vec<_> = r2
        .symbols
        .iter()
        .map(|s| {
            (
                s.path.clone(),
                s.line,
                s.column,
                s.kind.clone(),
                s.name.clone(),
            )
        })
        .collect();
    assert_eq!(keys1, keys2, "two runs must return the same order");
    let mut sorted = keys1.clone();
    sorted.sort();
    assert_eq!(
        keys1, sorted,
        "symbols must be sorted by (path, line, column, kind, name)"
    );
}

// --- `--exclude` CLI filter semantics (same contract as `search text`) ---

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run_cli(dir: &std::path::Path, extra: &[&str]) -> std::process::Output {
    let mut cmd = std::process::Command::new(bin());
    cmd.args(["search", "symbols"])
        .args(extra)
        .arg("--workspace")
        .arg(dir);
    cmd.output().expect("spawn rtools")
}

/// Rust files with one uniquely named function each.
const SYMBOL_FILES: &[&str] = &[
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

fn symbol_fixture() -> TempDir {
    let dir = TempDir::new().unwrap();
    let files: Vec<String> = SYMBOL_FILES.iter().map(|s| s.to_string()).collect();
    fs::create_dir_all(dir.path().join("src/target")).unwrap();
    for rel in files {
        let path = dir.path().join(&rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let name = rel.replace(|c: char| !c.is_alphanumeric(), "_");
        fs::write(&path, format!("fn {name}() {{}}\n")).unwrap();
    }
    dir
}

fn cli_symbol_paths(dir: &std::path::Path, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["--format", "json"];
    args.extend_from_slice(extra);
    let out = run_cli(dir, &args);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut paths: Vec<String> = v["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["path"].as_str().unwrap().to_string())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

#[test]
fn cli_exclude_trailing_slash_and_alternation() {
    let dir = symbol_fixture();
    let paths = cli_symbol_paths(dir.path(), &["", "-I", "target/"]);
    assert!(paths.contains(&"keep.rs".to_string()));
    assert!(!paths.contains(&"target/out.rs".to_string()));
    assert!(!paths.contains(&"src/target/nested.rs".to_string()));
    assert!(paths.contains(&"src/targets/keep.rs".to_string()));

    let paths = cli_symbol_paths(dir.path(), &["", "-I", r"target/|vendor/"]);
    assert!(paths.contains(&"keep.rs".to_string()));
    assert!(!paths
        .iter()
        .any(|p| p.starts_with("target/") || p.starts_with("vendor/")));
    assert!(!paths.iter().any(|p| p.starts_with("src/vendor/")));
}

#[test]
fn cli_exclude_unicode_space_case_and_invalid() {
    let dir = symbol_fixture();
    let paths = cli_symbol_paths(dir.path(), &["", "-I", "café/"]);
    assert!(!paths.contains(&"café/naïve.rs".to_string()));

    let paths = cli_symbol_paths(dir.path(), &["", "-I", "dir with space"]);
    assert!(!paths.contains(&"dir with space/file.rs".to_string()));

    // Invalid regex is a runtime error (exit 1), same as `search text`.
    let out = run_cli(dir.path(), &["", "-I", "([", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1));

    // Empty regex matches nothing.
    let all = cli_symbol_paths(dir.path(), &["", "-I", ""]);
    assert_eq!(all.len(), SYMBOL_FILES.len());
}

#[test]
fn cli_exclude_same_name_directories_and_case_opt_in() {
    let dir = TempDir::new().unwrap();
    for rel in ["x/vendor/a.rs", "x/y/vendor/b.rs", "keep.rs"] {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "fn f() {}\n").unwrap();
    }
    let paths = cli_symbol_paths(dir.path(), &["", "-I", "^x/vendor/"]);
    assert!(paths.contains(&"keep.rs".to_string()));
    assert!(!paths.contains(&"x/vendor/a.rs".to_string()));
    assert!(paths.contains(&"x/y/vendor/b.rs".to_string()));

    // Only `Target/` exists (no lowercase `target/` in the same directory).
    let cased = TempDir::new().unwrap();
    fs::create_dir_all(cased.path().join("src/Target")).unwrap();
    fs::write(cased.path().join("src/Target/upper.rs"), "fn f() {}\n").unwrap();
    fs::write(cased.path().join("keep.rs"), "fn g() {}\n").unwrap();

    let paths = cli_symbol_paths(cased.path(), &["", "-I", "target/"]);
    assert!(paths.contains(&"src/Target/upper.rs".to_string()));
    let paths = cli_symbol_paths(cased.path(), &["", "-I", "(?i)target/"]);
    assert!(!paths.contains(&"src/Target/upper.rs".to_string()));
}
