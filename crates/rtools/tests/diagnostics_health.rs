//! Integration tests for `diagnostics.health` (P8).

use rtools::diagnostics::health::{diag_health, DiagHealthOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

#[test]
fn health_rust_crate() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nserde = \"1\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "").unwrap();

    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    assert!(report.structure_ok);
    assert!(report
        .config_files
        .get("Cargo.toml")
        .and_then(|v| v.as_bool())
        .unwrap_or(false));
    assert_eq!(report.dependencies.count, 1);
    assert!(!report.has_ci);
    assert!(!report.has_tests);
    assert!(!report.git.is_repo);
}

#[test]
fn health_empty_workspace_structure_not_ok() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    assert!(!report.structure_ok);
    assert!(!report.has_ci);
    assert!(!report.has_tests);
    assert_eq!(report.dependencies.count, 0);
}
