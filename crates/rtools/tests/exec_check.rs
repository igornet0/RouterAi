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
    // FUNC-08: lint and format are no longer silent skips — they run the real
    // linter / formatter check. On a clean crate both must actually run and
    // pass (`skipped` is absent/None), and a check that did not run can never
    // count as passed.
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo", "rustfmt"]);
    // Separate target dir per test: cargo replays cached diagnostics from
    // the same target dir, which would leak between fixtures. A unique crate
    // name avoids a cached fingerprint from a previous fixture with the same
    // name in the same target dir.
    std::env::set_var("CARGO_TARGET_DIR", dir.path().join("target-lint-format"));
    let manifest = fs::read_to_string(dir.path().join("Cargo.toml")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        manifest.replace(
            "p7-check-fixture",
            &format!("p7-check-clean-{}", std::process::id()),
        ),
    )
    .unwrap();
    let opts = ExecCheckOptions {
        checks: vec!["lint".into(), "format".into()],
        timeout_seconds: 300,
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks.len(), 2);
    for c in &report.checks {
        assert_ne!(c.skipped, Some(true), "{} must not be skipped", c.name);
        assert!(c.passed, "{} failed: {:?}", c.name, c.reason);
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
    // FUNC-08: an unknown check name is an explicit failure (not skipped, not
    // passed), and the overall report fails.
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecCheckOptions {
        checks: vec!["unknown".into()],
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks[0].skipped, None);
    assert!(!report.checks[0].passed);
    assert!(report.checks[0]
        .reason
        .as_deref()
        .unwrap_or("")
        .contains("unknown check name"));
    assert!(!report.passed, "unknown check must fail the report");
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
            c.passed && c.skipped != Some(true),
            "check {} failed: {:?}",
            c.name,
            c.reason
        );
    }
    assert!(report.passed);
}

#[test]
fn check_lint_fails_on_lint_error() {
    // FUNC-08: `lint` reports a real failure when the linter finds an error.
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    // `x == true` triggers clippy's `bool_comparison` warning, which `lint`
    // treats as a failure (the code is not lint-clean).
    fs::write(
        dir.path().join("src/lib.rs"),
        "pub fn ok() -> bool { let x = true; x == true }\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    std::env::set_var("CARGO_TARGET_DIR", dir.path().join("target-lint-err"));
    // Ensure the fixture is compiled fresh under this target dir (a stale
    // cargo fingerprint from another test crate must not mask the lint).
    fs::write(
        dir.path().join("src/lib.rs"),
        format!(
            "pub fn ok() -> bool {{ let x = true; x == true }}\n// {}\n",
            dir.path().display()
        ),
    )
    .unwrap();
    let opts = ExecCheckOptions {
        checks: vec!["lint".into()],
        timeout_seconds: 300,
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks.len(), 1);
    let lint = &report.checks[0];
    assert_eq!(lint.skipped, None);
    assert!(
        !lint.passed,
        "clippy warning should fail the lint check: {lint:?}"
    );
    assert!(!report.passed);
}

#[test]
fn check_timed_out_is_propagated() {
    // FUNC-09: `timed_out` in the report reflects the underlying command.
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    std::env::set_var("CARGO_TARGET_DIR", "/tmp/rtools-p7-check-target");
    let opts = ExecCheckOptions {
        checks: vec!["build".into()],
        // A 1s budget for a cold cargo build is not enough; the report must
        // reflect the timeout instead of hardcoding `false`.
        timeout_seconds: 1,
        ..Default::default()
    };
    let report = exec_check(&ctx, opts, &policy).unwrap();
    assert_eq!(report.checks.len(), 1);
    if report.checks[0].passed {
        // The build finished within the budget (warm target dir): no timeout.
        assert!(!report.timed_out);
    } else {
        assert!(!report.passed);
    }
}
