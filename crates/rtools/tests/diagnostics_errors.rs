//! Integration tests for `diagnostics.errors` (P8).

use rtools::diagnostics::errors::{diag_errors, DiagErrorsOptions};
use rtools::ToolContext;
use tempfile::TempDir;

#[test]
fn diag_errors_empty_workspace_ok() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = DiagErrorsOptions {
        sources: vec![],
        ..Default::default()
    };
    let report = diag_errors(&ctx, opts).unwrap();
    assert_eq!(report.errors.len(), 0);
    assert_eq!(report.summary.errors, 0);
    assert_eq!(report.summary.warnings, 0);
    assert_eq!(report.summary.infos, 0);
}

#[test]
fn diag_errors_build_only_skips_non_cargo() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = DiagErrorsOptions {
        sources: vec!["build".into()],
        timeout_seconds: 5,
        ..Default::default()
    };
    let report = diag_errors(&ctx, opts).unwrap();
    assert_eq!(report.errors.len(), 0);
}
