//! Integration tests for `code.format` (P8).

use rtools::code::format::{code_format, CodeFormatOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

fn make_crate(dir: &TempDir, files: &[(&str, &str)]) {
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"f\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    for (name, content) in files {
        let path = dir.path().join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }
}

fn have_bin(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}

#[test]
fn format_no_manifest_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(code_format(&ctx, CodeFormatOptions::default()).is_err());
}

#[test]
fn format_rustfmt_auto_discovers_files() {
    // BUG-03 / FEATURE-07: rustfmt must not be invoked with a directory; auto
    // mode collects `*.rs` files under the manifest root.
    if !have_bin("rustfmt") {
        eprintln!("skipping: rustfmt not installed");
        return;
    }
    let dir = TempDir::new().unwrap();
    make_crate(&dir, &[("src/lib.rs", "fn a(){}\n")]);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeFormatOptions {
        kind: "rustfmt".into(),
        ..Default::default()
    };
    let report = code_format(&ctx, opts).unwrap();
    assert!(!report.formatted, "unformatted file must fail check");
    assert_eq!(report.files.len(), 1, "files: {:?}", report.files);
    assert_eq!(report.files[0].path, "src/lib.rs");
    assert!(report.files[0].changed);
    assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
    // Check mode must not modify the file.
    assert_eq!(
        fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
        "fn a(){}\n"
    );
}

#[test]
fn format_rustfmt_check_detects_diff_and_write_applies() {
    if !have_bin("rustfmt") {
        eprintln!("skipping: rustfmt not installed");
        return;
    }
    let dir = TempDir::new().unwrap();
    make_crate(&dir, &[("src/main.rs", "fn main(){println!(\"hi\");}\n")]);
    let ctx = ToolContext::new(dir.path()).unwrap();

    // Explicit file path + `--kind rust` alias.
    let check_opts = CodeFormatOptions {
        paths: vec!["src/main.rs".into()],
        kind: "rust".into(),
        check: true,
        ..Default::default()
    };
    let report = code_format(&ctx, check_opts).unwrap();
    assert!(!report.formatted);
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].path, "src/main.rs");
    assert!(report.errors.is_empty(), "errors: {:?}", report.errors);

    // Write mode rewrites the file and reports success.
    let write_opts = CodeFormatOptions {
        paths: vec!["src/main.rs".into()],
        kind: "rust".into(),
        check: false,
        ..Default::default()
    };
    let report = code_format(&ctx, write_opts).unwrap();
    assert!(report.formatted, "errors: {:?}", report.errors);
    assert!(report.errors.is_empty());
    let formatted = fs::read_to_string(dir.path().join("src/main.rs")).unwrap();
    assert_ne!(formatted, "fn main(){println!(\"hi\");}\n");

    // A second check passes.
    let report = code_format(&ctx, CodeFormatOptions::default()).unwrap();
    assert!(report.formatted, "errors: {:?}", report.errors);
    assert!(report.files.is_empty(), "files: {:?}", report.files);
}

#[test]
fn format_rustfmt_multiple_paths_from_subdir() {
    if !have_bin("rustfmt") {
        eprintln!("skipping: rustfmt not installed");
        return;
    }
    let dir = TempDir::new().unwrap();
    make_crate(
        &dir,
        &[
            ("src/a.rs", "fn a(){}\n"),
            ("src/nested/b.rs", "fn b( ) { }\n"),
        ],
    );
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeFormatOptions {
        paths: vec!["src/a.rs".into(), "src/nested/b.rs".into()],
        kind: "auto".into(),
        check: true,
        ..Default::default()
    };
    let report = code_format(&ctx, opts).unwrap();
    assert!(!report.formatted);
    assert_eq!(report.files.len(), 2, "files: {:?}", report.files);
    assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
}

#[test]
fn format_unsupported_kind_errors() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir, &[("src/lib.rs", "fn a(){}\n")]);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeFormatOptions {
        kind: "bogus".into(),
        ..Default::default()
    };
    let err = code_format(&ctx, opts).unwrap_err();
    assert!(
        err.to_string().contains("unsupported format type"),
        "got: {err}"
    );
}

#[test]
fn format_missing_formatter_binary_has_clear_error() {
    // COMPAT-01: a missing ruff/prettier binary must produce a clear
    // "not found" error rather than a raw io error.
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("pyproject.toml"), "[project]\nname='x'\n").unwrap();
    fs::write(dir.path().join("x.py"), "x=1\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = CodeFormatOptions {
        kind: "python".into(),
        ..Default::default()
    };
    match code_format(&ctx, opts) {
        Ok(report) => {
            // Formatter is installed: accept a successful check result.
            assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
        }
        Err(e) => {
            let msg = e.to_string();
            assert!(
                msg.contains("not found in PATH"),
                "expected clear not-found error, got: {msg}"
            );
        }
    }
}
