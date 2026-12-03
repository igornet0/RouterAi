//! Integration tests for `git.status` and `git.diff`.

use git2::Repository;
use rtools::git::diff::{git_diff, GitDiffOptions};
use rtools::git::status::{git_status, GitStatusOptions};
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
fn status_clean_repo() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_status(&ctx, GitStatusOptions::default()).unwrap();
    assert!(report.clean);
    assert!(report.staged.is_empty());
    assert!(report.unstaged.is_empty());
    assert!(report.untracked.is_empty());
    assert!(report.branch.is_some());
}

#[test]
fn status_untracked_file() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("new.txt"), "new").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_status(&ctx, GitStatusOptions::default()).unwrap();
    assert!(!report.clean);
    assert_eq!(report.untracked.len(), 1);
    assert_eq!(report.untracked[0].path, "new.txt");
    assert_eq!(report.untracked[0].status, "added");
}

#[test]
fn status_unstaged_modification() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "modified").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_status(&ctx, GitStatusOptions::default()).unwrap();
    assert!(!report.clean);
    assert_eq!(report.unstaged.len(), 1);
    assert_eq!(report.unstaged[0].path, "a.txt");
    assert_eq!(report.unstaged[0].status, "modified");
}

#[test]
fn status_staged_modification() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "modified").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("a.txt")).unwrap();
    idx.write().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_status(&ctx, GitStatusOptions::default()).unwrap();
    assert!(!report.clean);
    assert_eq!(report.staged.len(), 1);
    assert_eq!(report.staged[0].status, "modified");
}

#[test]
fn status_not_a_repo_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(git_status(&ctx, GitStatusOptions::default()).is_err());
}

#[test]
fn diff_unstaged_shows_changes() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "line1\nline2\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "line1\nmodified\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_diff(&ctx, GitDiffOptions::default()).unwrap();
    assert!(report.patch.contains("-line2"), "patch: {:?}", report.patch);
    assert!(
        report.patch.contains("+modified"),
        "patch: {:?}",
        report.patch
    );
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].path, "a.txt");
    assert_eq!(report.files[0].status, "M");
    assert!(!report.truncated);
}

#[test]
fn diff_staged_shows_changes() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "line1\nline2\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "line1\nstaged\n").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("a.txt")).unwrap();
    idx.write().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitDiffOptions {
        staged: true,
        ..GitDiffOptions::default()
    };
    let report = git_diff(&ctx, opts).unwrap();
    assert!(report.patch.contains("+staged"));
}

#[test]
fn diff_clean_is_empty() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_diff(&ctx, GitDiffOptions::default()).unwrap();
    assert!(report.patch.is_empty());
    assert!(report.files.is_empty());
}

#[test]
fn diff_max_bytes_truncates() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    let big = (0..100).map(|i| format!("line{i}\n")).collect::<String>();
    fs::write(dir.path().join("a.txt"), big).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitDiffOptions {
        max_bytes: 50,
        ..GitDiffOptions::default()
    };
    let report = git_diff(&ctx, opts).unwrap();
    assert!(report.truncated);
    assert!(report.patch.len() <= 50);
}
