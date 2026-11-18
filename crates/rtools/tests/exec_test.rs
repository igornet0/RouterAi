//! Integration tests for `exec.test` (P7).

use rtools::execution::policy::ShellPolicy;
use rtools::execution::test::{exec_test, ExecTestOptions};
use rtools::ToolContext;
use std::collections::BTreeMap;
use std::fs;
use tempfile::TempDir;

fn make_crate(dir: &TempDir) {
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"p7-test-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() { assert_eq!(super::add(2, 2), 4); }\n}\n",
    )
    .unwrap();
}

fn shared_target_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert(
        "CARGO_TARGET_DIR".to_string(),
        "/tmp/rtools-p7-test-target".to_string(),
    );
    env
}

#[test]
fn test_runs_cargo_test() {
    let dir = TempDir::new().unwrap();
    make_crate(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    let opts = ExecTestOptions {
        env: shared_target_env(),
        ..Default::default()
    };
    let report = exec_test(&ctx, opts, &policy).unwrap();
    assert_eq!(report.detected_type, "cargo");
    assert!(!report.timed_out);
    assert_eq!(
        report.exit_code, 0,
        "cargo test failed; output: {}",
        report.output
    );
    assert_eq!(report.passed, Some(1));
    assert_eq!(report.failed, Some(0));
}

#[test]
fn test_no_manifest_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let policy = ShellPolicy::with_allowed(["cargo"]);
    assert!(exec_test(&ctx, ExecTestOptions::default(), &policy).is_err());
}
