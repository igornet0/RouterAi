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
fn symbols_non_directory_path_errors() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("file.txt"), "fn a() {}\n").unwrap();
    let ctx = ctx_for(&dir);
    let opts = SearchSymbolsOptions {
        path: "file.txt".to_string(),
        ..SearchSymbolsOptions::default()
    };
    assert!(search_symbols(&ctx, opts).is_err());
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
