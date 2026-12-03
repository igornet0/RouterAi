//! Integration tests for `code.analyze` (P8).

use rtools::code::analyze::{code_analyze, CodeAnalyzeOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

#[test]
fn analyze_rust_file() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "use std::io;\n\nfn main() {\n    if true {\n        println!(\"hi\");\n    }\n}\n\npub struct Foo;\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = code_analyze(&ctx, CodeAnalyzeOptions::default()).unwrap();
    assert_eq!(report.method, "ast");
    assert_eq!(report.files.len(), 1);
    let f = &report.files[0];
    assert_eq!(f.language, "rust");
    assert!(f.functions.iter().any(|x| x.name == "main"));
    assert!(f.structs.iter().any(|s| s.name == "Foo"));
    assert!(f.imports.iter().any(|i| i.path.contains("std::io")));
    assert!(f.public_exports.iter().any(|e| e.name == "Foo"));
}

#[test]
fn analyze_python_file() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("app.py"),
        "import os\n\ndef run():\n    for i in range(3):\n        print(i)\n\nclass Widget:\n    pass\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = code_analyze(&ctx, CodeAnalyzeOptions::default()).unwrap();
    assert_eq!(report.files.len(), 1);
    let f = &report.files[0];
    assert_eq!(f.language, "python");
    assert!(f.functions.iter().any(|x| x.name == "run"));
    assert!(f.structs.iter().any(|s| s.name == "Widget"));
    assert!(f.imports.iter().any(|i| i.path == "os"));
}

#[test]
fn analyze_empty_workspace_returns_empty() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = code_analyze(&ctx, CodeAnalyzeOptions::default()).unwrap();
    assert_eq!(report.files.len(), 0);
    assert_eq!(report.method, "regex");
}

#[test]
fn analyze_complexity_heuristic() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("f.rs"),
        "fn a() {\n    if true { }\n    for x in 0..3 { }\n}\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = code_analyze(&ctx, CodeAnalyzeOptions::default()).unwrap();
    let f = &report.files[0];
    let func = f.functions.iter().find(|x| x.name == "a").unwrap();
    assert!(func.complexity.unwrap_or(0) >= 3);
}
