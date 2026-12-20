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

// --- FEATURE-06: `code lint --deny-warnings` exit semantics ---

fn have_bin(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}

/// A crate whose `src/lib.rs` triggers a rustc warning (unused variable) but
/// compiles without errors (clippy emits the same warning).
fn make_warning_crate(dir: &TempDir) {
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"w\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "pub fn f() { let x = 1; }\n").unwrap();
}

#[test]
fn lint_with_warnings_default_exits_zero_cli_and_deny_warnings_exits_one() {
    if !have_bin("cargo") || !have_bin("clippy-driver") {
        eprintln!("skipping: cargo/clippy-driver not installed");
        return;
    }
    let dir = TempDir::new().unwrap();
    make_warning_crate(&dir);
    // Use the CLI binary (not the library) because the exit code is computed
    // in `cli::code::lint_cmd`. A separate CARGO_TARGET_DIR keeps the test
    // fast and isolated from the workspace target directory.
    let target = TempDir::new().unwrap();
    let bin = env!("CARGO_BIN_EXE_rtools");

    let run = |extra: &[&str]| {
        std::process::Command::new(bin)
            .args(["code", "lint", "--kind", "clippy", "--format", "json"])
            .args(extra)
            .arg("--workspace")
            .arg(dir.path())
            .env("CARGO_TARGET_DIR", target.path())
            .output()
            .unwrap()
    };

    // Sanity check the fixture produces at least one warning and no errors.
    let out = run(&[]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let warnings = v["summary"]["warnings"].as_u64().unwrap_or(0);
    let errors = v["summary"]["errors"].as_u64().unwrap_or(0);
    assert_eq!(
        errors,
        0,
        "fixture should not have errors: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    if warnings == 0 {
        eprintln!("skipping: fixture produced no warnings (toolchain output changed)");
        return;
    }
    assert_eq!(
        out.status.code(),
        Some(0),
        "default: warnings only must exit 0, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = run(&["--deny-warnings"]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "--deny-warnings: warnings must exit 1, stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["summary"]["errors"].as_u64(), Some(0));
    assert!(v["summary"]["warnings"].as_u64().unwrap_or(0) > 0);
}
