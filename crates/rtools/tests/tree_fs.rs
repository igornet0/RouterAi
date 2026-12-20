//! Filesystem edge cases.

#![cfg(unix)]

use std::os::unix::fs::symlink;

use rtools::filesystem::tree::{scan, TokenizerKind, TreeOptions};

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

fn names(report: &rtools::filesystem::tree::TreeReport) -> Vec<String> {
    report
        .root_node
        .children
        .iter()
        .map(|c| c.name.clone())
        .collect()
}

#[test]
fn test_tree_respects_dot_ignore_and_git_exclude() {
    // FUNC-01: `.ignore` and `.git/info/exclude` must be honoured, not only
    // `.gitignore`.
    let outer = tempfile::tempdir().unwrap();
    let dir = outer.path().join("work");
    std::fs::create_dir_all(dir.join(".git/info")).unwrap();
    std::fs::write(dir.join(".git/info/exclude"), "*.excluded\n").unwrap();
    std::fs::write(dir.join(".ignore"), "*.ignored\n").unwrap();
    std::fs::write(dir.join("keep.txt"), "x").unwrap();
    std::fs::write(dir.join("a.ignored"), "x").unwrap();
    std::fs::write(dir.join("b.excluded"), "x").unwrap();

    let r = scan(&dir, opts()).unwrap();
    let got = names(&r);
    assert_eq!(got, vec!["keep.txt"], "children: {got:?}");
}

#[test]
fn test_tree_respects_parent_gitignore_inside_repo() {
    // FUNC-01: a `.gitignore` in a parent directory of the scan root applies
    // when the scan root is inside the repository; anchored patterns keep
    // their meaning relative to the directory holding the ignore file.
    //
    // The ignore file is created in a nested directory (not directly in the
    // tempdir root): `tempdir()` lives under the OS temp directory, and
    // parent ignore files above the repository root are not applied.
    let outer = tempfile::tempdir().unwrap();
    let repo = outer.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::write(
        repo.join(".gitignore"),
        "*.parentignored\n/sub/anchored.txt\n",
    )
    .unwrap();
    std::fs::write(repo.join("sub/x.parentignored"), "x").unwrap();
    std::fs::write(repo.join("sub/anchored.txt"), "x").unwrap();
    std::fs::write(repo.join("sub/visible.txt"), "x").unwrap();

    // From the repository root the `.gitignore` applies: the bare pattern
    // `*.parentignored` hides `sub/x.parentignored` at any depth and the
    // anchored `/sub/anchored.txt` hides that exact path.
    let from_repo = scan(&repo, opts()).unwrap();
    let sub = from_repo
        .root_node
        .children
        .iter()
        .find(|c| c.name == "sub")
        .unwrap();
    let got: Vec<&str> = sub.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(got, vec!["visible.txt"], "children: {got:?}");

    // Scanning the subdirectory directly also honours the parent
    // `.gitignore`; the anchored `/sub/anchored.txt` keeps its meaning
    // relative to the directory holding the ignore file.
    let r = scan(repo.join("sub"), opts()).unwrap();
    let got = names(&r);
    assert!(
        !got.contains(&"anchored.txt".to_string()),
        "children: {got:?}"
    );
    assert!(
        got.contains(&"visible.txt".to_string()),
        "children: {got:?}"
    );
}

#[test]
fn test_tree_respects_global_gitignore() {
    // FUNC-01: the global gitignore (`core.excludesFile` in
    // `$GIT_CONFIG_GLOBAL`, or `$XDG_CONFIG_HOME/git/ignore`) applies.
    let home = tempfile::tempdir().unwrap();
    let work_outer = tempfile::tempdir().unwrap();
    let work = work_outer.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(home.path().join("global-ignore"), "*.globignored\n").unwrap();
    std::fs::write(
        home.path().join("gitconfig"),
        format!(
            "[core]\n\texcludesFile = {}\n",
            home.path().join("global-ignore").display()
        ),
    )
    .unwrap();
    std::fs::write(work.join("keep.txt"), "x").unwrap();
    std::fs::write(work.join("x.globignored"), "x").unwrap();

    // `scan` reads the env at call time; serialise env changes in this
    // process with a mutex so parallel tests are not affected.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old_cfg = std::env::var_os("GIT_CONFIG_GLOBAL");
    let old_home = std::env::var_os("HOME");
    std::env::set_var("GIT_CONFIG_GLOBAL", home.path().join("gitconfig"));
    std::env::set_var("HOME", home.path());
    let r = scan(&work, opts());
    match old_cfg {
        Some(v) => std::env::set_var("GIT_CONFIG_GLOBAL", v),
        None => std::env::remove_var("GIT_CONFIG_GLOBAL"),
    }
    match old_home {
        Some(v) => std::env::set_var("HOME", v),
        None => std::env::remove_var("HOME"),
    }
    let r = r.unwrap();
    let got = names(&r);
    assert_eq!(got, vec!["keep.txt"], "children: {got:?}");
}

#[test]
fn test_tree_no_ignore_disables_dot_ignore_and_parent_gitignore() {
    let outer = tempfile::tempdir().unwrap();
    let repo = outer.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    std::fs::write(repo.join(".gitignore"), "*.ignored\n").unwrap();
    std::fs::write(repo.join("sub/.ignore"), "*.dotignored\n").unwrap();
    std::fs::write(repo.join("sub/x.ignored"), "x").unwrap();
    std::fs::write(repo.join("sub/y.dotignored"), "x").unwrap();

    let o = TreeOptions {
        respect_gitignore: false,
        ..opts()
    };
    let r = scan(repo.join("sub"), o).unwrap();
    let got = names(&r);
    assert_eq!(got, vec!["x.ignored", "y.dotignored"], "children: {got:?}");
}
