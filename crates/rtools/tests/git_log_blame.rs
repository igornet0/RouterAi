//! Integration tests for `git.log` and `git.blame`.

use git2::Repository;
use rtools::git::blame::{git_blame, GitBlameOptions};
use rtools::git::error::GitError;
use rtools::git::log::{git_log, GitLogOptions};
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
fn log_single_commit() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    commit_all(&repo, "first commit");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_log(&ctx, GitLogOptions::default()).unwrap();
    assert_eq!(report.count, 1);
    assert_eq!(report.commits[0].author, "Test User");
    assert_eq!(report.commits[0].email, "test@example.com");
    assert!(report.commits[0].message.contains("first commit"));
    assert!(report.commits[0].parents.is_empty());
}

#[test]
fn log_multiple_commits_order() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "1").unwrap();
    commit_all(&repo, "one");
    fs::write(dir.path().join("a.txt"), "2").unwrap();
    commit_all(&repo, "two");
    fs::write(dir.path().join("a.txt"), "3").unwrap();
    commit_all(&repo, "three");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_log(&ctx, GitLogOptions::default()).unwrap();
    assert_eq!(report.count, 3);
    assert!(report.commits[0].message.contains("three"));
    assert!(report.commits[2].message.contains("one"));
}

#[test]
fn log_limit_applied() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    for i in 0..5 {
        fs::write(dir.path().join("a.txt"), i.to_string()).unwrap();
        commit_all(&repo, &format!("c{i}"));
    }
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitLogOptions {
        limit: 2,
        ..GitLogOptions::default()
    };
    let report = git_log(&ctx, opts).unwrap();
    assert_eq!(report.count, 2);
}

#[test]
fn log_message_pattern_filter() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "1").unwrap();
    commit_all(&repo, "feat: add thing");
    fs::write(dir.path().join("a.txt"), "2").unwrap();
    commit_all(&repo, "fix: correct bug");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitLogOptions {
        message_pattern: Some("^feat:".to_string()),
        ..GitLogOptions::default()
    };
    let report = git_log(&ctx, opts).unwrap();
    assert_eq!(report.count, 1);
    assert!(report.commits[0].message.contains("feat"));
}

#[test]
fn log_invalid_message_pattern_errors() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "1").unwrap();
    commit_all(&repo, "feat: add thing");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitLogOptions {
        message_pattern: Some("([".to_string()),
        ..GitLogOptions::default()
    };
    let err = git_log(&ctx, opts).unwrap_err();
    assert!(matches!(err, GitError::Regex(_)), "got {err:?}");
}

#[test]
fn log_empty_repo_returns_empty() {
    let dir = TempDir::new().unwrap();
    let _repo = init_repo(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_log(&ctx, GitLogOptions::default()).unwrap();
    assert_eq!(report.count, 0);
}

#[test]
fn log_not_a_repo_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(git_log(&ctx, GitLogOptions::default()).is_err());
}

#[test]
fn blame_full_file() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "alpha\nbeta\ngamma\n").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitBlameOptions {
        path: "a.txt".to_string(),
        ..GitBlameOptions::default()
    };
    let report = git_blame(&ctx, opts).unwrap();
    assert_eq!(report.lines.len(), 3);
    assert_eq!(report.lines[0].line, 1);
    assert_eq!(report.lines[0].content, "alpha");
    assert_eq!(report.lines[2].content, "gamma");
    assert!(report.lines.iter().all(|l| l.author == "Test User"));
}

#[test]
fn blame_line_range() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "alpha\nbeta\ngamma\ndelta\n").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitBlameOptions {
        path: "a.txt".to_string(),
        start_line: Some(2),
        end_line: Some(3),
    };
    let report = git_blame(&ctx, opts).unwrap();
    assert_eq!(report.lines.len(), 2);
    assert_eq!(report.lines[0].line, 2);
    assert_eq!(report.lines[0].content, "beta");
    assert_eq!(report.lines[1].line, 3);
    assert_eq!(report.lines[1].content, "gamma");
}

#[test]
fn blame_empty_path_errors() {
    let dir = TempDir::new().unwrap();
    let _repo = init_repo(&dir);
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(git_blame(&ctx, GitBlameOptions::default()).is_err());
}
