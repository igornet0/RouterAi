//! Integration tests for `code.lint` (P8).

use rtools::code::lint::{code_lint, CodeLintOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

#[test]
fn lint_no_manifest_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(code_lint(&ctx, CodeLintOptions::default()).is_err());
}

#[test]
fn lint_unsupported_kind_errors() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeLintOptions {
        kind: "bogus".into(),
        ..Default::default()
    };
    let err = code_lint(&ctx, opts).unwrap_err();
    assert!(err.to_string().contains("unsupported"), "got: {err}");
}
