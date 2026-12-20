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

#[test]
fn test_git_diff_is_valid_unified_diff() {
    // BUG-07: the patch must not contain libgit2 origin markers (`F`/`H`)
    // and must be applicable with `git apply --check` against the same base.
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("mod.txt"), "a\nb\nc\n").unwrap();
    fs::write(dir.path().join("del.txt"), "gone\n").unwrap();
    fs::write(dir.path().join("uni.txt"), "héllo\n").unwrap();
    commit_all(&repo, "base");

    fs::write(dir.path().join("mod.txt"), "a\nB\nc\nd\n").unwrap();
    fs::remove_file(dir.path().join("del.txt")).unwrap();
    fs::write(dir.path().join("new.txt"), "brand new\n").unwrap();
    fs::write(dir.path().join("uni.txt"), "héllo wörld\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.remove_path(std::path::Path::new("del.txt")).unwrap();
        idx.write().unwrap();
    }

    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_diff(&ctx, GitDiffOptions::default()).unwrap();
    let patch = &report.patch;
    assert!(patch.contains("diff --git "), "patch: {patch}");
    assert!(patch.contains("@@ "), "patch: {patch}");
    assert!(
        !patch
            .lines()
            .any(|l| l.starts_with("Fdiff ") || l.starts_with("H@@ ")),
        "patch still contains libgit2 origin markers:\n{patch}"
    );
    assert!(patch.contains("+B\n"), "patch: {patch}");
    assert!(patch.contains("-b\n"), "patch: {patch}");
    // `new.txt` is untracked, so a default unstaged diff does not include it;
    // the tracked delete/modify/unicode changes must all be present.
    assert!(
        !patch.contains("+brand new"),
        "untracked file leaked: {patch}"
    );
    assert!(patch.contains("-gone"), "patch: {patch}");
    assert!(patch.contains("+héllo wörld"), "patch: {patch}");

    // Verify the patch applies cleanly to the base commit with real `git`.
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok()
    {
        let work = TempDir::new().unwrap();
        let status = std::process::Command::new("git")
            .args(["clone", "--quiet"])
            .arg(dir.path())
            .arg(work.path())
            .status()
            .unwrap();
        assert!(status.success(), "git clone failed");
        let patch_file = work.path().join("rtools.patch");
        fs::write(&patch_file, patch).unwrap();
        let check = std::process::Command::new("git")
            .arg("-C")
            .arg(work.path())
            .args(["apply", "--check"])
            .arg(&patch_file)
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "git apply --check rejected the patch:\n{}\npatch:\n{patch}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
}

#[test]
fn test_git_diff_empty_file_changes_are_valid() {
    // BUG-07 edge case: adding to / emptying a file (no trailing newline).
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    fs::write(dir.path().join("empty.txt"), "").unwrap();
    commit_all(&repo, "base");
    fs::write(dir.path().join("empty.txt"), "now has content\n").unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let report = git_diff(&ctx, GitDiffOptions::default()).unwrap();
    let patch = &report.patch;
    assert!(
        !patch
            .lines()
            .any(|l| l.starts_with("Fdiff ") || l.starts_with("H@@ ")),
        "patch: {patch}"
    );
    if std::process::Command::new("git")
        .arg("--version")
        .output()
        .is_ok()
    {
        let work = TempDir::new().unwrap();
        assert!(std::process::Command::new("git")
            .args(["clone", "--quiet"])
            .arg(dir.path())
            .arg(work.path())
            .status()
            .unwrap()
            .success());
        let patch_file = work.path().join("rtools.patch");
        fs::write(&patch_file, patch).unwrap();
        let check = std::process::Command::new("git")
            .arg("-C")
            .arg(work.path())
            .args(["apply", "--check"])
            .arg(&patch_file)
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "git apply --check rejected the patch:\n{}\npatch:\n{patch}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
}
