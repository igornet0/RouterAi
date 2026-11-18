//! Integration tests for `code.format` (P8).

use rtools::code::format::{code_format, CodeFormatOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

#[test]
fn format_no_manifest_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(code_format(&ctx, CodeFormatOptions::default()).is_err());
}

#[test]
fn format_rustfmt_requires_explicit_paths() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"f\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "fn a(){}\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeFormatOptions {
        kind: "rustfmt".into(),
        ..Default::default()
    };
    assert!(code_format(&ctx, opts).is_err());
}

#[test]
fn format_unsupported_kind_errors() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"f\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeFormatOptions {
        kind: "bogus".into(),
        ..Default::default()
    };
    let err = code_format(&ctx, opts).unwrap_err();
    assert!(err.to_string().contains("unsupported"), "got: {err}");
}
