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

// ---- BUG-11: real git status in diagnostics.health ----

fn init_git_repo(dir: &TempDir) {
    let repo = git2::Repository::init(dir.path()).unwrap();
    {
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Test User").unwrap();
        cfg.set_str("user.email", "test@example.com").unwrap();
    }
    fs::write(dir.path().join("README.md"), "hello\n").unwrap();
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = git2::Signature::now("Test User", "test@example.com").unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .unwrap();
}

#[test]
fn test_diagnostics_health_git_clean() {
    // BUG-11: `git.clean` must reflect the real repository state, not
    // `!is_repo` (which reported a clean repo as dirty and a dirty repo as
    // clean with zero dirty files).
    let dir = TempDir::new().unwrap();
    init_git_repo(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    assert!(report.git.is_repo, "expected is_repo=true");
    assert!(
        report.git.clean,
        "clean repository must report clean=true, got {report:?}"
    );
    assert_eq!(report.git.dirty_files, 0);

    // Modify a tracked file → dirty.
    fs::write(dir.path().join("README.md"), "changed\n").unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    assert!(report.git.is_repo);
    assert!(!report.git.clean, "modified tracked file must be dirty");
    assert_eq!(report.git.dirty_files, 1);

    // Add an untracked file on top → both count as dirty.
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let report = diag_health(&ctx, DiagHealthOptions::default()).unwrap();
    assert!(!report.git.clean);
    assert!(
        report.git.dirty_files >= 2,
        "expected >= 2 dirty files, got {}",
        report.git.dirty_files
    );

    // Non-repository: is_repo=false and clean=false (not a "clean" repo).
    let plain = TempDir::new().unwrap();
    let ctx_plain = ToolContext::new(plain.path()).unwrap();
    let report = diag_health(&ctx_plain, DiagHealthOptions::default()).unwrap();
    assert!(!report.git.is_repo);
    assert!(
        !report.git.clean,
        "non-repository must not be reported as clean"
    );
    assert_eq!(report.git.dirty_files, 0);
}

#[test]
fn test_diagnostics_health_git_subdir_of_repo() {
    // A sub-directory of a repository is still reported as a repository with
    // the real status (discovered upward).
    let dir = TempDir::new().unwrap();
    init_git_repo(&dir);
    let sub = dir.path().join("sub");
    fs::create_dir_all(&sub).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = diag_health(
        &ctx,
        DiagHealthOptions {
            path: "sub".to_string(),
        },
    )
    .unwrap();
    assert!(report.git.is_repo, "subdir of repo must be is_repo=true");
    assert!(report.git.clean, "subdir of clean repo must be clean");
}
