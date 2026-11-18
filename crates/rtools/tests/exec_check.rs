//! Integration tests for `exec.check` (P7).

use rtools::execution::check::{exec_check, ExecCheckOptions};
use rtools::execution::policy::ShellPolicy;
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

fn make_crate(dir: &TempDir) {
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"p7-check-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
}

#[test]
fn check_skips_lint_and_format_in_p7() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecCheckOptions {
        checks: vec!["lint".into(), "format".into()],
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks.len(), 2);
    for c in &report.checks {
        assert_eq!(c.skipped, Some(true), "{}", c.name);
    }
    assert!(report.passed);
}

#[test]
fn check_deps_passes_for_valid_manifest() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecCheckOptions {
        checks: vec!["deps".into()],
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks.len(), 1);
    assert!(report.checks[0].passed);
    assert!(report.passed);
}

#[test]
fn check_unknown_name_marks_skipped() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecCheckOptions {
        checks: vec!["unknown".into()],
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks[0].skipped, Some(true));
    assert!(report.passed);
}

#[test]
fn check_full_pipeline_passes_on_clean_crate() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    std::env::set_var("CARGO_TARGET_DIR", "/tmp/rtools-p7-check-target");
    let opts = ExecCheckOptions {
        checks: vec!["build".into(), "deps".into()],
        timeout_seconds: 300,
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks.len(), 2);
    for c in &report.checks {
        assert!(
            c.passed || c.skipped == Some(true),
            "check {} failed: {:?}",
            c.name,
            c.reason
        );
    }
    assert!(report.passed);
}
