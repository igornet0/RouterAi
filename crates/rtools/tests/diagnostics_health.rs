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

// --- PR-6 (C3): `setup.py` + `formats` map ---

#[test]
fn health_setup_py_marks_structure_ok() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("setup.py"),
        "from setuptools import setup\nsetup(name='x', version='0.1')\n",
    )
    .unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    assert!(
        report.structure_ok,
        "setup.py-only project should be structure_ok"
    );
    assert_eq!(
        report.config_files["setup.py"].as_bool(),
        Some(true),
        "setup.py should appear in config_files"
    );
}

#[test]
fn health_formats_map_present() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    let formats = report
        .formats
        .as_object()
        .expect("formats must be an object");
    assert!(!formats.is_empty(), "formats map must not be empty");

    for key in ["tree", "search text", "fs read", "diagnostics health"] {
        assert!(formats.contains_key(key), "formats missing {key:?}");
    }

    let tree: Vec<&str> = formats["tree"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(tree.contains(&"csv"), "tree should support csv");
    assert!(tree.contains(&"ndjson"), "tree should support ndjson");

    let fs_read: Vec<&str> = formats["fs read"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(!fs_read.contains(&"csv"), "fs read should NOT support csv");
}
