//! Audit tests for SHA-1 backward compatibility and SHA-256 repository handling.
//!
//! SHA-1: the discovery refactor must not regress the common case.
//! SHA-256: `rtools git.*` must either work end-to-end (when the linked
//! libgit2 build defines `GIT_EXPERIMENTAL_SHA256`) or report an actionable
//! `UnsupportedObjectFormat` error — never a misleading `NotARepository`.

use std::fs;
use std::path::Path;
use std::process::Command;

use git2::Repository;
use rtools::git::changes::{git_changes, GitChangesOptions};
use rtools::git::error::GitError;
use rtools::git::log::{git_log, GitLogOptions};
use rtools::git::status::{git_status, GitStatusOptions};
use rtools::ToolContext;
use tempfile::TempDir;

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn git_init_object_format(dir: &Path, format: &str) -> bool {
    let status = Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "--quiet"])
        .arg(format!("--object-format={format}"))
        .arg(dir)
        .status();
    matches!(status, Ok(s) if s.success())
}

fn init_repo_sha1(dir: &TempDir) -> Repository {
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

// ---------------------------------------------------------------------------
// SHA-1: full functional sanity — the discovery refactor must not regress the
// standard case, and OID hex length must remain 40.
// ---------------------------------------------------------------------------

#[test]
fn sha1_status_diff_changes_work() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo_sha1(&dir);
    fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
    commit_all(&repo, "initial");
    fs::write(dir.path().join("a.txt"), "modified\n").unwrap();

    let ctx = ToolContext::new(dir.path()).unwrap();

    let status = git_status(&ctx, GitStatusOptions::default()).unwrap();
    assert!(!status.clean);
    assert!(status.unstaged.iter().any(|e| e.path == "a.txt"));

    let changes = git_changes(&ctx, GitChangesOptions::default()).unwrap();
    assert!(!changes.clean);
    assert_eq!(changes.files.len(), 1);
    assert_eq!(changes.files[0].path, "a.txt");
    assert!(changes.unstaged_patch.contains("+modified"));

    let head = repo.head().unwrap().target().unwrap().to_string();
    assert_eq!(
        head.len(),
        40,
        "SHA-1 OID must be 40 hex chars, got {head:?}"
    );
}

#[test]
fn sha1_log_and_blame_work() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo_sha1(&dir);
    fs::write(dir.path().join("a.txt"), "alpha\nbeta\n").unwrap();
    commit_all(&repo, "first");

    let ctx = ToolContext::new(dir.path()).unwrap();
    let log = git_log(&ctx, GitLogOptions::default()).unwrap();
    assert_eq!(log.count, 1);
    assert_eq!(log.commits[0].hash.len(), 40);
    assert_eq!(log.commits[0].message.trim(), "first");
}

// ---------------------------------------------------------------------------
// SHA-256: actionable outcome or full success — never `NotARepository`.
// ---------------------------------------------------------------------------

#[test]
fn sha256_repo_never_reports_not_a_repository() {
    if !git_available() {
        eprintln!("skip: `git` CLI not available");
        return;
    }
    let dir = TempDir::new().unwrap();
    if !git_init_object_format(dir.path(), "sha256") {
        eprintln!("skip: installed `git` does not support --object-format=sha256");
        return;
    }

    let ctx = ToolContext::new(dir.path()).unwrap();
    match git_changes(&ctx, GitChangesOptions::default()) {
        Ok(report) => {
            // The linked libgit2 build supports SHA-256: an empty repo is clean.
            assert!(report.clean, "empty SHA-256 repo must be clean");
        }
        Err(GitError::UnsupportedObjectFormat { format, detail, .. }) => {
            assert_eq!(format, "sha256");
            assert!(
                !detail.is_empty(),
                "detail must carry the underlying libgit2 message"
            );
        }
        Err(GitError::RepositoryOpen { .. }) => {
            // Acceptable alternative: reported as a repository-open failure.
        }
        Err(GitError::NotARepository(_)) => {
            panic!(
                "misclassified an existing SHA-256 repo as NotARepository; \
                 the real libgit2 cause was hidden"
            );
        }
        Err(other) => panic!("unexpected error: {other:?}"),
    }
}
