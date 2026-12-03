//! Integration tests for `git.branch`.

use git2::Repository;
use rtools::git::branch::{git_branch, GitBranchOptions};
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
fn branch_lists_local() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "x").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_branch(&ctx, GitBranchOptions::default()).unwrap();
    let local_count = report.branches.iter().filter(|b| !b.is_remote).count();
    assert!(local_count >= 1, "expected at least one local branch");
    assert!(report.current.is_some());
    assert!(report.branches.iter().any(|b| b.current));
}

#[test]
fn branch_current_marked() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "x").unwrap();
    commit_all(&repo, "initial");
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_branch(&ctx, GitBranchOptions::default()).unwrap();
    let current = report.current.as_ref().expect("current branch");
    let marked: Vec<&str> = report
        .branches
        .iter()
        .filter(|b| b.current)
        .map(|b| b.name.as_str())
        .collect();
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0], current);
}

#[test]
fn branch_name_filter() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "x").unwrap();
    commit_all(&repo, "initial");
    let head_commit = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("feature/x", &head_commit, false).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let opts = GitBranchOptions {
        name: Some("feature/x".to_string()),
        ..GitBranchOptions::default()
    };
    let report = git_branch(&ctx, opts).unwrap();
    assert_eq!(report.branches.len(), 1);
    assert_eq!(report.branches[0].name, "feature/x");
}

#[test]
fn branch_multiple_branches() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("a.txt"), "x").unwrap();
    commit_all(&repo, "initial");
    let head_commit = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("feat-a", &head_commit, false).unwrap();
    repo.branch("feat-b", &head_commit, false).unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_branch(&ctx, GitBranchOptions::default()).unwrap();
    let names: Vec<&str> = report.branches.iter().map(|b| b.name.as_str()).collect();
    assert!(names.contains(&"feat-a"));
    assert!(names.contains(&"feat-b"));
}

#[test]
fn branch_not_a_repo_errors() {
    let dir = TempDir::new().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(git_branch(&ctx, GitBranchOptions::default()).is_err());
}
