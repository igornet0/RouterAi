//! Integration tests for `git.commit` (mutating, requires GitWrite).

use git2::Repository;
use rtools::git::commit::{git_commit, GitCommitOptions};
use rtools::git::error::GitError;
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
fn commit_staged_file_succeeds() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("b.txt"), "new").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("b.txt")).unwrap();
    idx.write().unwrap();
    drop(idx);

    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitCommitOptions {
        message: "add b".to_string(),
        files: vec!["b.txt".to_string()],
        ..Default::default()
    };
    let report = git_commit(&ctx, opts).unwrap();
    assert!(report.hash.is_some(), "must produce a commit hash");
    assert_eq!(report.files_committed, vec!["b.txt".to_string()]);
    assert_eq!(report.message, "add b");
    assert!(!report.dry_run);

    // HEAD moved
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.message().unwrap_or(""), "add b");
}

#[test]
fn commit_empty_message_errors() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitCommitOptions {
        message: "   ".to_string(),
        ..Default::default()
    };
    match git_commit(&ctx, opts).unwrap_err() {
        GitError::InvalidArgument(msg) => assert!(msg.contains("message")),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn commit_unstaged_file_errors() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    // create file but DON'T add
    fs::write(dir.path().join("b.txt"), "new").unwrap();

    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitCommitOptions {
        message: "add b".to_string(),
        files: vec!["b.txt".to_string()],
        ..Default::default()
    };
    match git_commit(&ctx, opts).unwrap_err() {
        GitError::InvalidArgument(msg) => assert!(msg.contains("not staged"), "got: {msg}"),
        other => panic!("unexpected: {other:?}"),
    }
}

#[test]
fn commit_dry_run_does_not_commit() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");
    let head_before = repo.head().unwrap().target().unwrap();

    fs::write(dir.path().join("b.txt"), "new").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("b.txt")).unwrap();
    idx.write().unwrap();
    drop(idx);

    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitCommitOptions {
        message: "add b".to_string(),
        files: vec!["b.txt".to_string()],
        dry_run: true,
        ..Default::default()
    };
    let report = git_commit(&ctx, opts).unwrap();
    assert!(report.dry_run);
    assert!(report.hash.is_none());
    assert_eq!(report.files_committed, vec!["b.txt".to_string()]);

    // Repo unchanged
    let head_after = repo.head().unwrap().target().unwrap();
    assert_eq!(head_before, head_after);
}

#[test]
fn commit_empty_files_commits_full_index() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "initial");

    fs::write(dir.path().join("b.txt"), "new").unwrap();
    fs::write(dir.path().join("c.txt"), "more").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(std::path::Path::new("b.txt")).unwrap();
    idx.add_path(std::path::Path::new("c.txt")).unwrap();
    idx.write().unwrap();
    drop(idx);

    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitCommitOptions {
        message: "add b and c".to_string(),
        ..Default::default()
    };
    let report = git_commit(&ctx, opts).unwrap();
    assert!(report.hash.is_some());
    let mut files = report.files_committed.clone();
    files.sort();
    assert_eq!(files, vec!["b.txt".to_string(), "c.txt".to_string()]);
}

#[test]
fn commit_not_a_repo_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitCommitOptions {
        message: "x".to_string(),
        ..Default::default()
    };
    assert!(git_commit(&ctx, opts).is_err());
}
