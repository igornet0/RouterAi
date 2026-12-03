//! Integration tests for `git.changes`.

use git2::Repository;
use rtools::git::changes::{git_changes, GitChangesOptions};
use rtools::ToolContext;
use std::fs;
use tempfile::TempDir;

fn init_repo(dir: &TempDir) -> Repository {
    let repo = Repository::init(dir.path()).unwrap();
    {
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Test User").unwrap();
        cfg.set_str("user.email", "test@example.com").unwrap();
    }
    repo
}

fn commit_all(repo: &Repository, msg: &str) {
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = repo.signature().unwrap();
    let parents: Vec<git2::Commit> = match repo.head() {
        Ok(h) => vec![h.peel_to_commit().unwrap()],
        Err(_) => vec![],
    };
    let parent_refs: Vec<&git2::Commit> = parents.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &parent_refs)
        .unwrap();
}

#[test]
fn changes_clean_repo() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_changes(&ctx, GitChangesOptions::default()).unwrap();
    assert!(report.clean);
    assert!(report.files.is_empty());
    assert!(report.staged_patch.is_empty());
    assert!(report.unstaged_patch.is_empty());
    assert!(report.branch.is_some());
    assert!(!report.truncated);
}

#[test]
fn changes_unstaged_file() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "line1\nline2\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "line1\nmodified\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_changes(&ctx, GitChangesOptions::default()).unwrap();
    assert!(!report.clean);
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].path, "a.txt");
    assert_eq!(report.files[0].status, "M");
    assert!(!report.files[0].staged);
    assert_eq!(report.unstaged_paths, vec!["a.txt".to_string()]);
    assert!(report.staged_paths.is_empty());
    assert!(report.staged_patch.is_empty());
    assert!(report.unstaged_patch.contains("-line2"));
    assert!(report.unstaged_patch.contains("+modified"));
}

#[test]
fn changes_staged_file() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "line1\nline2\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "line1\nstaged\n").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("a.txt")).unwrap();
    idx.write().unwrap();
    drop(idx);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_changes(&ctx, GitChangesOptions::default()).unwrap();
    assert!(!report.clean);
    assert_eq!(report.staged_paths, vec!["a.txt".to_string()]);
    assert!(report.staged_patch.contains("+staged"));
    assert!(report.files.iter().any(|f| f.path == "a.txt" && f.staged));
}

#[test]
fn changes_untracked_file_listed() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("new.txt"), "new\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_changes(&ctx, GitChangesOptions::default()).unwrap();
    assert!(!report.clean);
    assert_eq!(report.untracked_paths, vec!["new.txt".to_string()]);
    let entry = report.files.iter().find(|f| f.path == "new.txt").unwrap();
    assert_eq!(entry.status, "A");
    assert!(!entry.staged);
}

#[test]
fn changes_summary_only_skips_patches() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "changed\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitChangesOptions {
        summary_only: true,
        ..GitChangesOptions::default()
    };
    let report = git_changes(&ctx, opts).unwrap();
    assert_eq!(report.files.len(), 1);
    assert!(report.staged_patch.is_empty());
    assert!(report.unstaged_patch.is_empty());
}

#[test]
fn changes_max_bytes_truncates_patch() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    let big = (0..200).map(|i| format!("line{i}\n")).collect::<String>();
    fs::write(dir.path().join("a.txt"), big).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitChangesOptions {
        max_bytes: 64,
        ..GitChangesOptions::default()
    };
    let report = git_changes(&ctx, opts).unwrap();
    assert!(report.truncated);
    assert!(report.unstaged_patch.len() <= 64);
}

#[test]
fn changes_not_a_repo_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(git_changes(&ctx, GitChangesOptions::default()).is_err());
}
