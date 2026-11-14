//! Filesystem edge cases. See Tree-TZ §11 P1 (S-01…S-20).

#![cfg(unix)]

use std::os::unix::fs::symlink;

use rtools::project::tree::{scan, TokenizerKind, TreeOptions};

fn opts() -> TreeOptions {
    TreeOptions {
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    }
}

#[test]
fn symlink_to_dir_respects_depth() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("real/a/b")).unwrap();
    std::fs::write(dir.path().join("real/a/b/deep.rs"), "").unwrap();
    symlink(dir.path().join("real"), dir.path().join("link")).unwrap();

    let o = TreeOptions {
        max_depth: Some(1),
        follow_symlinks: true,
        ..opts()
    };
    let r = scan(dir.path(), o).unwrap();
    // link/ is at depth 1 and must be truncated; its inner "a" must not appear.
    let link = r
        .root_node
        .children
        .iter()
        .find(|c| c.name == "link")
        .expect("link");
    assert!(link.truncated, "symlink at --depth 1 must be truncated");
}

#[test]
fn gitignore_whitelist_unignores_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".gitignore"), "*.log\n").unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/.gitignore"), "!important.log\n").unwrap();
    std::fs::write(dir.path().join("sub/important.log"), "x").unwrap();
    std::fs::write(dir.path().join("sub/noisy.log"), "x").unwrap();

    let r = scan(dir.path(), opts()).unwrap();
    let sub = r
        .root_node
        .children
        .iter()
        .find(|c| c.name == "sub")
        .expect("sub");
    let names: Vec<&str> = sub.children.iter().map(|c| c.name.as_str()).collect();
    assert!(
        names.contains(&"important.log"),
        "whitelist failed: {names:?}"
    );
    assert!(!names.contains(&"noisy.log"), "ignore failed: {names:?}");
}

#[test]
fn max_nodes_keeps_statistics() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..20 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "x\n").unwrap();
    }
    let o = TreeOptions {
        max_nodes: 10,
        ..opts()
    };
    let r = scan(dir.path(), o).unwrap();
    assert!(r.truncated);
    assert!(r.omitted_nodes >= 10, "omitted: {}", r.omitted_nodes);
    assert_eq!(r.statistics.files, 20, "stats must be complete");
}

#[test]
fn include_pruning_keeps_root_in_directory_count() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("a")).unwrap();
    std::fs::write(dir.path().join("a/keep.rs"), "x").unwrap();
    std::fs::write(dir.path().join("a/drop.txt"), "x").unwrap();

    let o = TreeOptions {
        includes: vec!["*.rs".into()],
        ..opts()
    };
    let r = scan(dir.path(), o).unwrap();
    // root + a = 2 directories survive; a/drop.txt is filtered out.
    assert_eq!(r.statistics.directories, 2);
    assert_eq!(r.statistics.files, 1);
}
