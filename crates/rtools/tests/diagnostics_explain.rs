//! Integration tests for `diagnostics.explain` (P8).

use rtools::diagnostics::explain::{diag_explain, DiagExplainOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

#[test]
fn diag_explain_finds_context() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "fn main() {\n    let x = 1;\n    let y = 2;\n    println!(\"{}\", x + y);\n}\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = DiagExplainOptions {
        path: "main.rs".into(),
        line: 3,
        context_lines: 1,
    };
    let report = diag_explain(&ctx, opts).unwrap();
    assert_eq!(report.path, "main.rs");
    assert_eq!(report.line, 3);
    assert_eq!(report.context_before.len(), 1);
    assert_eq!(report.context_after.len(), 1);
    let sym = report.containing_symbol.expect("symbol");
    assert_eq!(sym.name, "main");
    assert_eq!(sym.kind, "fn");
    assert_eq!(sym.method, "regex");
}

#[test]
fn diag_explain_out_of_range_errors() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.rs"), "fn main() {}\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = DiagExplainOptions {
        path: "a.rs".into(),
        line: 100,
        context_lines: 5,
    };
    assert!(diag_explain(&ctx, opts).is_err());
}

#[test]
fn diag_explain_missing_path_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = DiagExplainOptions {
        path: String::new(),
        line: 1,
        context_lines: 0,
    };
    assert!(diag_explain(&ctx, opts).is_err());
}
