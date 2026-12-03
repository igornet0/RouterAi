//! Integration tests for `exec.build` (P7).

use rtools::execution::build::{exec_build, ExecBuildOptions};
use rtools::execution::policy::ShellPolicy;
use rtools::ToolContext;
use std::collections::BTreeMap;
use std::fs;
use tempfile::TempDir;

fn make_crate(dir: &TempDir) {
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"p7-build-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
}

fn shared_target_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "CARGO_TARGET_DIR".to_string(),
        "/tmp/rtools-p7-build-target".to_string(),
    );
    env
}

#[test]
fn build_detects_cargo_and_runs() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecBuildOptions {
        env: shared_target_env(),
        ..Default::default()
    };
    let report = exec_build(&ctx, opts, &policy).unwrap();
    assert_eq!(report.detected_type, "cargo");
    assert!(!report.result.timed_out);
    assert_eq!(
        report.result.exit_code, 0,
        "cargo build failed; stderr: {}",
        report.result.stderr
    );
}

#[test]
fn build_no_manifest_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecBuildOptions::default();
    assert!(exec_build(&ctx, opts, &policy).is_err());
}

#[test]
fn build_without_allowlist_is_denied() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(Vec::<String>::new());
    let opts = ExecBuildOptions {
        env: shared_target_env(),
        ..Default::default()
    };
    assert!(exec_build(&ctx, opts, &policy).is_err());
}
