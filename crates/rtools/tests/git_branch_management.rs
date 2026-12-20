//! Integration tests for Git Branch Management (`rtools git branch
//! create|checkout|rename|delete|track|publish`).
//!
//! All tests use temporary repositories and a local bare remote (no network,
//! no GitHub, no mocks: real Git refs and, where applicable, the real system
//! `git` CLI for remote operations).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

/// Run `git` in `dir` and return stdout; panics on failure.
fn git_ok(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}\n{}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn git_fail(dir: &Path, args: &[&str]) -> bool {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    !out.status.success()
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

/// Create a repository on `main` with one commit and real user config.
fn init_repo(root: &Path) {
    fs::create_dir_all(root).unwrap();
    git_ok(root, &["init", "-q", "-b", "main"]);
    git_ok(root, &["config", "user.name", "Test User"]);
    git_ok(root, &["config", "user.email", "test@example.com"]);
    git_ok(root, &["config", "commit.gpgsign", "false"]);
    write(root, "README.md", "hello\n");
    git_ok(root, &["add", "."]);
    git_ok(root, &["commit", "-q", "-m", "initial"]);
}

fn commit_file(root: &Path, rel: &str, content: &str, msg: &str) {
    write(root, rel, content);
    git_ok(root, &["add", rel]);
    git_ok(root, &["commit", "-q", "-m", msg]);
}

fn run(ws: &Path, args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .arg("--workspace")
        .arg(ws)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn json(out: &Output) -> Value {
    serde_json::from_str(&stdout(out)).unwrap_or_else(|e| {
        panic!(
            "invalid JSON: {e}\nstdout: {}\nstderr: {}",
            stdout(out),
            stderr(out)
        )
    })
}

fn current_branch(repo: &Path) -> String {
    git_ok(repo, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .trim()
        .to_string()
}

fn branch_list(repo: &Path) -> Vec<String> {
    git_ok(
        repo,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
    )
    .lines()
    .map(|l| l.trim().to_string())
    .filter(|l| !l.is_empty())
    .collect()
}

fn head_oid(repo: &Path) -> String {
    git_ok(repo, &["rev-parse", "HEAD"]).trim().to_string()
}

fn rev_parse(repo: &Path, rev: &str) -> String {
    git_ok(repo, &["rev-parse", rev]).trim().to_string()
}

/// Create a bare repository outside the workspace and add it as `origin`.
fn make_bare_origin(parent: &Path, name: &str) -> PathBuf {
    let bare = parent.join(name);
    fs::create_dir_all(&bare).unwrap();
    git_ok(&bare, &["init", "-q", "--bare", "-b", "main"]);
    bare
}

fn add_remote(repo: &Path, name: &str, url: &Path) {
    let url = url.to_string_lossy().into_owned();
    git_ok(repo, &["remote", "add", name, &url]);
}

fn remote_branches(bare: &Path) -> Vec<String> {
    git_ok(
        bare,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads/"],
    )
    .lines()
    .map(|l| l.trim().trim_start_matches("heads/").to_string())
    .filter(|l| !l.is_empty())
    .collect()
}

// ===========================================================================
// create
// ===========================================================================

#[test]
fn create_from_head_does_not_checkout_by_default() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);

    let out = run(
        &repo,
        &["git", "branch", "create", "feature/x", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], true);
    assert_eq!(v["operation"], "create");
    assert_eq!(v["branch"], "feature/x");
    assert_eq!(v["base"], "main");
    assert_eq!(v["checked_out"], false);
    assert_eq!(v["commit"], head_oid(&repo));
    assert_eq!(
        current_branch(&repo),
        "main",
        "must not switch away from main"
    );
    assert!(branch_list(&repo).contains(&"feature/x".to_string()));
}

#[test]
fn create_from_base_and_from_remote_tracking_ref() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let main_oid = head_oid(&repo);
    git_ok(&repo, &["branch", "develop"]);
    git_ok(&repo, &["checkout", "-q", "develop"]);
    commit_file(&repo, "dev.txt", "dev\n", "dev commit");
    let dev_oid = head_oid(&repo);
    git_ok(&repo, &["checkout", "-q", "main"]);

    // --base <local branch>
    let out = run(
        &repo,
        &[
            "git", "branch", "create", "from-dev", "--base", "develop", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(json(&out)["commit"], dev_oid);
    assert_ne!(dev_oid, main_oid);

    // --base <remote>/<branch> requires a local remote-tracking ref.
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "create",
            "from-remote",
            "--base",
            "origin/develop",
        ],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "missing remote-tracking ref is refused; stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("branch not found"),
        "stderr: {}",
        stderr(&out)
    );

    // After fetch the remote-tracking ref exists and can be used as a base.
    // The bare remote has no `refs/heads` until a branch is pushed to it.
    // `git fetch` over the local transport silently fetches nothing when the
    // remote advertises no refs, so publish `develop` to give the remote
    // something to fetch.
    git_ok(&repo, &["push", "-q", "origin", "develop"]);
    git_ok(&repo, &["fetch", "-q", "origin"]);
    let refs = git_ok(
        &repo,
        &["for-each-ref", "--format=%(refname)", "refs/remotes"],
    );
    assert!(
        refs.contains("refs/remotes/origin/develop"),
        "refs after fetch: {refs:?}"
    );
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "create",
            "from-remote",
            "--base",
            "origin/develop",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(json(&out)["commit"], dev_oid);
    assert_eq!(json(&out)["base"], "origin/develop");
}

#[test]
fn create_rejects_invalid_names_and_existing_refs_without_overwriting() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    create_branch_git(&repo, "existing");
    let existing_oid = rev_parse(&repo, "existing");
    commit_file(&repo, "x.txt", "x\n", "advance main");
    assert_ne!(rev_parse(&repo, "existing"), head_oid(&repo));

    for bad in [
        "bad..name",
        "bad name",
        "-leading",
        "x.lock",
        "a//b",
        "trail/",
        "a~b",
        "@{x}",
    ] {
        let out = run(&repo, &["git", "branch", "create", bad, "--format", "json"]);
        assert_eq!(out.status.code(), Some(2), "name {bad:?} must be rejected");
        let v = json(&out);
        assert_eq!(v["success"], false);
        assert_eq!(v["operation"], "create");
    }

    // Existing branch: refused, ref untouched.
    let out = run(
        &repo,
        &["git", "branch", "create", "existing", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["success"], false);
    assert_eq!(v["error"]["kind"], "branch_exists");
    assert_eq!(
        rev_parse(&repo, "existing"),
        existing_oid,
        "existing ref must not be overwritten"
    );
}

fn create_branch_git(repo: &Path, name: &str) {
    git_ok(repo, &["branch", name]);
}

#[test]
fn create_handles_detached_head_and_unborn_head() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let detached_oid = head_oid(&repo);
    git_ok(&repo, &["checkout", "-q", "--detach"]);
    assert_eq!(git_ok(&repo, &["branch", "--show-current"]).trim(), "");

    // Without --checkout: branch created at the detached commit, HEAD stays detached.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "create",
            "from-detached",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["commit"], detached_oid);
    assert_eq!(v["checked_out"], false);
    assert_eq!(v["detached_head"], true);
    assert_eq!(v["base"], "HEAD");
    assert_eq!(rev_parse(&repo, "refs/heads/from-detached"), detached_oid);

    // With --checkout: HEAD moves to the new branch.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "create",
            "attached",
            "--checkout",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(json(&out)["checked_out"], true);
    assert_eq!(current_branch(&repo), "attached");

    // Unborn HEAD (no commits yet) is refused for creation from HEAD.
    let empty = t.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    git_ok(&empty, &["init", "-q", "-b", "main"]);
    let out = run(
        &empty,
        &["git", "branch", "create", "x", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "unborn_head");
}

#[test]
fn create_checkout_refuses_dirty_worktree_and_creates_nothing() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    write(&repo, "README.md", "local uncommitted change\n");
    write(&repo, "untracked.txt", "u\n");

    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "create",
            "dirty",
            "--checkout",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["error"]["kind"], "dirty_worktree");
    assert!(
        !branch_list(&repo).contains(&"dirty".to_string()),
        "no branch left behind"
    );
    assert_eq!(
        fs::read_to_string(repo.join("README.md")).unwrap(),
        "local uncommitted change\n"
    );
    assert_eq!(current_branch(&repo), "main");

    // Without --checkout, creating the branch does not touch the dirty tree.
    let out = run(
        &repo,
        &["git", "branch", "create", "plain", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(branch_list(&repo).contains(&"plain".to_string()));
    assert_eq!(
        fs::read_to_string(repo.join("README.md")).unwrap(),
        "local uncommitted change\n"
    );
}

// ===========================================================================
// checkout
// ===========================================================================

#[test]
fn checkout_local_branch_switches_and_reports() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    git_ok(&repo, &["branch", "dev"]);

    let out = run(
        &repo,
        &["git", "branch", "checkout", "dev", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], true);
    assert_eq!(v["operation"], "checkout");
    assert_eq!(v["branch"], "dev");
    assert_eq!(v["previous_branch"], "main");
    assert_eq!(v["remote"], Value::Null);
    assert_eq!(current_branch(&repo), "dev");

    // Missing branch is refused with exit 2.
    let out = run(
        &repo,
        &["git", "branch", "checkout", "nope", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");
    assert_eq!(current_branch(&repo), "dev");
}

#[test]
fn checkout_refuses_dirty_worktree_and_never_discards_changes() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    git_ok(&repo, &["branch", "dev"]);
    git_ok(&repo, &["checkout", "-q", "dev"]);
    commit_file(&repo, "dev.txt", "on dev\n", "dev commit");
    // Conflicting content on main.
    git_ok(&repo, &["checkout", "-q", "main"]);
    commit_file(&repo, "dev.txt", "on main\n", "main commit");

    // Uncommitted modification (staged and unstaged) + untracked file.
    write(&repo, "dev.txt", "precious uncommitted work\n");
    write(&repo, "scratch.txt", "untracked\n");

    let out = run(
        &repo,
        &["git", "branch", "checkout", "dev", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["error"]["kind"], "dirty_worktree");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("working tree is not clean"));
    // Nothing changed, nothing stashed, nothing discarded.
    assert_eq!(current_branch(&repo), "main");
    assert_eq!(
        fs::read_to_string(repo.join("dev.txt")).unwrap(),
        "precious uncommitted work\n"
    );
    assert_eq!(
        fs::read_to_string(repo.join("scratch.txt")).unwrap(),
        "untracked\n"
    );
    assert_eq!(
        git_ok(&repo, &["stash", "list"]).trim(),
        "",
        "no auto-stash"
    );
}

#[test]
fn checkout_refuses_unfinished_merge_or_rebase() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    // Build a conflicting merge.
    git_ok(&repo, &["checkout", "-q", "-b", "other"]);
    commit_file(&repo, "README.md", "other\n", "other change");
    git_ok(&repo, &["checkout", "-q", "main"]);
    commit_file(&repo, "README.md", "main\n", "main change");
    // Start a merge that conflicts and leaves MERGE_HEAD in place.
    let out = Command::new("git")
        .args(["-C", repo.to_str().unwrap(), "merge", "other"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "merge should conflict");
    assert!(repo.join(".git/MERGE_HEAD").exists());

    git_ok(&repo, &["branch", "target-branch"]);
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "checkout",
            "target-branch",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "operation_in_progress");
    assert_eq!(
        current_branch(&repo),
        "main",
        "still on the branch with the merge in progress"
    );
    // The merge state is untouched.
    assert!(repo.join(".git/MERGE_HEAD").exists());

    // `create --checkout` is refused for the same reason and leaves no branch.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "create",
            "during-merge",
            "--checkout",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "operation_in_progress");
    assert!(!branch_list(&repo).contains(&"during-merge".to_string()));
    git_ok(&repo, &["merge", "--abort"]);
}

#[test]
fn checkout_remote_tracking_spec_creates_local_branch() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);
    // A remote branch that has no local branch yet.
    git_ok(&repo, &["checkout", "-q", "-b", "feature/remote"]);
    commit_file(&repo, "remote.txt", "r\n", "remote commit");
    git_ok(&repo, &["push", "-q", "origin", "feature/remote"]);
    git_ok(&repo, &["checkout", "-q", "main"]);
    // Fetch so the remote-tracking ref exists, then delete the local branch.
    git_ok(&repo, &["fetch", "-q", "origin"]);
    git_ok(&repo, &["branch", "-D", "feature/remote"]);

    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "checkout",
            "origin/feature/remote",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["branch"], "feature/remote");
    assert_eq!(v["remote"], "origin/feature/remote");
    assert_eq!(v["upstream"], "origin/feature/remote");
    assert_eq!(v["created_local_branch"], true);
    assert_eq!(current_branch(&repo), "feature/remote");
    assert_eq!(
        git_ok(
            &repo,
            &["rev-parse", "--abbrev-ref", "feature/remote@{upstream}"]
        )
        .trim(),
        "origin/feature/remote"
    );

    // Unknown remote branch (no local tracking ref).
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "checkout",
            "origin/does-not-exist",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");

    // Never-fetched remote: checkout does not hit the network.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "checkout",
            "origin/never-fetched",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");
}

#[test]
fn checkout_refuses_branch_checked_out_in_another_worktree() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    git_ok(&repo, &["branch", "wt-branch"]);
    let wt = t.path().join("wt");
    let wt_s = wt.to_string_lossy().into_owned();
    git_ok(&repo, &["worktree", "add", "-q", &wt_s, "wt-branch"]);

    let out = run(
        &repo,
        &["git", "branch", "checkout", "wt-branch", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(&out));
    assert!(
        stderr(&out).contains("worktree"),
        "stderr: {}",
        stderr(&out)
    );
    assert_eq!(current_branch(&repo), "main");

    // Deleting it is refused too, while renaming it is refused with the same reason.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "delete",
            "wt-branch",
            "--yes",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "rename",
            "wt-branch",
            "wt-renamed",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(branch_list(&repo).contains(&"wt-branch".to_string()));
}

// ===========================================================================
// rename
// ===========================================================================

#[test]
fn rename_current_branch_preserves_upstream_and_leaves_remote_untouched() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);
    let main_oid = head_oid(&repo);

    // Rename the current branch: HEAD follows it.
    let out = run(
        &repo,
        &[
            "git", "branch", "rename", "main", "trunk", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], true);
    assert_eq!(v["operation"], "rename");
    assert_eq!(v["old_name"], "main");
    assert_eq!(v["new_name"], "trunk");
    assert_eq!(v["was_current"], true);
    assert_eq!(
        v["upstream"], "origin/main",
        "upstream configuration is preserved"
    );
    assert_eq!(current_branch(&repo), "trunk");
    assert_eq!(rev_parse(&repo, "trunk"), main_oid);
    assert!(!branch_list(&repo).contains(&"main".to_string()));
    // The remote branch is NOT renamed.
    assert_eq!(remote_branches(&bare), vec!["main".to_string()]);
    // Config moved to the new name.
    assert_eq!(
        git_ok(&repo, &["config", "--get", "branch.trunk.remote"]).trim(),
        "origin"
    );
    assert!(git_fail(&repo, &["config", "--get", "branch.main.remote"]));

    // Renaming a non-current branch (detached HEAD stays detached).
    git_ok(&repo, &["branch", "side"]);
    git_ok(&repo, &["checkout", "-q", "--detach"]);
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "rename",
            "side",
            "side-renamed",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["was_current"], false);
    assert_eq!(v["detached_head"], true);
    assert_eq!(git_ok(&repo, &["branch", "--show-current"]).trim(), "");
    assert!(branch_list(&repo).contains(&"side-renamed".to_string()));
    assert!(!branch_list(&repo).contains(&"side".to_string()));
}

#[test]
fn rename_rejects_missing_source_existing_target_and_bad_names() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    git_ok(&repo, &["branch", "a"]);
    git_ok(&repo, &["branch", "b"]);

    // Target exists: never overwritten.
    let before = branch_list(&repo);
    let out = run(
        &repo,
        &["git", "branch", "rename", "a", "b", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_exists");
    assert_eq!(
        branch_list(&repo),
        before,
        "nothing may change on a refused rename"
    );

    // Source missing.
    let out = run(
        &repo,
        &[
            "git", "branch", "rename", "missing", "c", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");

    // Invalid target name.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "rename",
            "a",
            "bad..name",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "invalid_branch_name");

    // Identical names.
    let out = run(
        &repo,
        &["git", "branch", "rename", "a", "a", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));

    // Ref namespace conflict: `a` exists, so `a/x` cannot be created and
    // renaming `b` to `a/x` is refused (prefix conflict with `a`); the
    // branch list is unchanged. The same rule applies to creating `a/x`.
    let out = run(
        &repo,
        &["git", "branch", "rename", "b", "a/x", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2), "stdout: {}", stdout(&out));
    assert_eq!(json(&out)["error"]["kind"], "branch_exists");
    assert!(branch_list(&repo).contains(&"b".to_string()));
    assert!(!branch_list(&repo).contains(&"a/x".to_string()));
    let out = run(
        &repo,
        &["git", "branch", "create", "a/x", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2), "a/x conflicts with branch a");
    assert_eq!(json(&out)["error"]["kind"], "branch_exists");

    // Reverse namespace: `a/child` exists, so `a` cannot be created (or
    // renamed to) while the nested branch exists.
    git_ok(&repo, &["branch", "-D", "a"]);
    git_ok(&repo, &["branch", "a/child"]);
    let out = run(
        &repo,
        &["git", "branch", "rename", "b", "a", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2), "stdout: {}", stdout(&out));
    assert_eq!(json(&out)["error"]["kind"], "branch_exists");
    assert!(branch_list(&repo).contains(&"b".to_string()));
    assert!(branch_list(&repo).contains(&"a/child".to_string()));
    // Renaming `b` to `a-child` succeeds (no namespace conflict).
    let out = run(
        &repo,
        &[
            "git", "branch", "rename", "b", "b-child", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(branch_list(&repo).contains(&"b-child".to_string()));
    assert!(branch_list(&repo).contains(&"a/child".to_string()));
}

#[test]
fn delete_current_branch_is_refused() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "main", "--yes", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["success"], false);
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("currently checked-out"));
    assert!(branch_list(&repo).contains(&"main".to_string()));
}

#[test]
fn delete_merged_branch_and_force_rules() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    // A branch merged into main: deletable without --force.
    git_ok(&repo, &["checkout", "-q", "-b", "merged"]);
    commit_file(&repo, "m.txt", "m\n", "merged commit");
    git_ok(&repo, &["checkout", "-q", "main"]);
    git_ok(
        &repo,
        &["merge", "-q", "--no-ff", "-m", "merge merged", "merged"],
    );

    // An unmerged branch with a unique commit.
    git_ok(&repo, &["checkout", "-q", "-b", "unmerged"]);
    commit_file(&repo, "u.txt", "u\n", "unmerged commit");
    let unmerged_oid = head_oid(&repo);
    git_ok(&repo, &["checkout", "-q", "main"]);

    // Unmerged without --force: refused even with --yes; branch still exists.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "unmerged", "--yes", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_merged");
    assert!(branch_list(&repo).contains(&"unmerged".to_string()));

    // Merged without --force: deleted with --yes and JSON summary.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "merged", "--yes", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], true);
    assert_eq!(v["operation"], "delete");
    assert_eq!(v["branch"], "merged");
    assert_eq!(v["scope"], "local");
    assert_eq!(v["merged"], true);
    assert_eq!(v["force"], false);
    assert!(!branch_list(&repo).contains(&"merged".to_string()));

    // Unmerged with --force but WITHOUT --yes and no TTY: refused, nothing deleted.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "unmerged", "--force", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "confirmation_required");
    assert!(branch_list(&repo).contains(&"unmerged".to_string()));

    // Unmerged with --force --yes: deleted.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "unmerged", "--force", "--yes", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["merged"], false);
    assert_eq!(v["force"], true);
    assert_eq!(v["commit"], unmerged_oid);
    assert!(!branch_list(&repo).contains(&"unmerged".to_string()));

    // Merged without --yes and no TTY: confirmation required, nothing deleted.
    git_ok(&repo, &["branch", "again"]);
    let out = run(
        &repo,
        &["git", "branch", "delete", "again", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "confirmation_required");
    assert!(branch_list(&repo).contains(&"again".to_string()));
}

#[test]
fn delete_remote_branch_only_with_explicit_remote() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);
    git_ok(&repo, &["checkout", "-q", "-b", "pub"]);
    commit_file(&repo, "pub.txt", "p\n", "pub");
    git_ok(&repo, &["push", "-q", "-u", "origin", "pub"]);
    git_ok(&repo, &["checkout", "-q", "main"]);

    // Local delete without --remote leaves the remote branch untouched.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "pub", "--force", "--yes", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(
        remote_branches(&bare),
        vec!["main".to_string(), "pub".to_string()]
    );

    // Re-push a local copy and delete it on the remote.
    git_ok(&repo, &["branch", "pub", "origin/pub"]);
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "pub", "--remote", "origin", "--yes", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["scope"], "remote");
    assert_eq!(v["remote"], "origin");
    assert_eq!(v["branch"], "pub");
    assert_eq!(remote_branches(&bare), vec!["main".to_string()]);
    // Local branch remains.
    assert!(branch_list(&repo).contains(&"pub".to_string()));

    // Unknown remote branch.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "nope", "--remote", "origin", "--yes", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");

    // Unknown remote.
    let out = run(
        &repo,
        &[
            "git", "branch", "delete", "pub", "--remote", "upstream", "--yes", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "remote_not_found");
}

// ===========================================================================
// track
// ===========================================================================

#[test]
fn track_sets_upstream_without_merging_or_changing_history() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);
    // Remote branch dev (with a commit not in local main).
    git_ok(&repo, &["checkout", "-q", "-b", "dev"]);
    commit_file(&repo, "dev.txt", "d\n", "dev");
    git_ok(&repo, &["push", "-q", "origin", "dev"]);
    git_ok(&repo, &["checkout", "-q", "main"]);
    git_ok(&repo, &["branch", "-D", "dev"]);
    git_ok(&repo, &["fetch", "-q", "origin"]);

    let main_oid = head_oid(&repo);
    // main already tracks origin/main (pushed with -u): tracking it again is
    // idempotent and leaves everything untouched.
    let out = run(
        &repo,
        &["git", "branch", "track", "origin/main", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["changed"], false);
    assert_eq!(v["upstream"], "origin/main");

    // A fresh local branch with no upstream (not pushed with -u) gets tracked.
    git_ok(&repo, &["checkout", "-q", "-b", "no-upstream"]);
    git_ok(&repo, &["checkout", "-q", "main"]);
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/main",
            "--local",
            "no-upstream",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], true);
    assert_eq!(v["operation"], "track");
    assert_eq!(v["branch"], "no-upstream");
    assert_eq!(v["remote"], "origin");
    assert_eq!(v["remote_branch"], "main");
    assert_eq!(v["upstream"], "origin/main");
    assert_eq!(v["changed"], true);
    assert_eq!(
        git_ok(
            &repo,
            &["rev-parse", "--abbrev-ref", "no-upstream@{upstream}"]
        )
        .trim(),
        "origin/main"
    );
    git_ok(&repo, &["branch", "-D", "no-upstream"]);

    // Track a remote branch for another local branch with --local; no merge,
    // no history or working tree change.
    git_ok(&repo, &["branch", "local-dev"]);
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/dev",
            "--local",
            "local-dev",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["branch"], "local-dev");
    assert_eq!(v["upstream"], "origin/dev");
    assert_eq!(rev_parse(&repo, "local-dev"), main_oid, "history untouched");
    assert_eq!(head_oid(&repo), main_oid, "checked-out branch untouched");
    assert_eq!(current_branch(&repo), "main");
    assert_eq!(
        git_ok(
            &repo,
            &["rev-parse", "--abbrev-ref", "local-dev@{upstream}"]
        )
        .trim(),
        "origin/dev"
    );

    // Idempotent re-track.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/dev",
            "--local",
            "local-dev",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    assert_eq!(json(&out)["changed"], false);

    // Existing different upstream requires --force.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/main",
            "--local",
            "local-dev",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/main",
            "--local",
            "local-dev",
            "--force",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["previous_upstream"], "origin/dev");
    assert_eq!(v["upstream"], "origin/main");
    assert_eq!(
        git_ok(
            &repo,
            &["rev-parse", "--abbrev-ref", "local-dev@{upstream}"]
        )
        .trim(),
        "origin/main"
    );
}

#[test]
fn track_errors_for_bad_remote_branch_local_and_detached_head() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);

    // Malformed spec.
    for bad in ["origin", "/main", "origin/", "origin/..bad"] {
        let out = run(&repo, &["git", "branch", "track", bad, "--format", "json"]);
        assert_eq!(out.status.code(), Some(2), "spec {bad:?}");
    }
    // Unknown remote.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "upstream/main",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "remote_not_found");
    // Remote branch with no local remote-tracking ref.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/missing",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");
    // Missing local branch.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "track",
            "origin/main",
            "--local",
            "nope",
            "--format",
            "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");
    // Detached HEAD without --local.
    git_ok(&repo, &["checkout", "-q", "--detach"]);
    let out = run(
        &repo,
        &["git", "branch", "track", "origin/main", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "detached_head");
}

// ===========================================================================
// publish
// ===========================================================================

#[test]
fn publish_new_branch_and_fast_forward_existing() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);

    git_ok(&repo, &["checkout", "-q", "-b", "feature/new"]);
    commit_file(&repo, "f.txt", "f\n", "feature commit");
    let oid1 = head_oid(&repo);

    // New branch: normal `git push -u origin <branch>`.
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "publish",
            "feature/new",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], true);
    assert_eq!(v["operation"], "publish");
    assert_eq!(v["branch"], "feature/new");
    assert_eq!(v["remote"], "origin");
    assert_eq!(v["upstream"], "origin/feature/new");
    assert_eq!(v["remote_branch_existed"], false);
    assert_eq!(v["commit"], oid1);
    assert_eq!(rev_parse(&bare, "refs/heads/feature/new"), oid1);
    assert_eq!(
        git_ok(
            &repo,
            &["rev-parse", "--abbrev-ref", "feature/new@{upstream}"]
        )
        .trim(),
        "origin/feature/new"
    );

    // Fast-forward: a new local commit is pushed to the existing remote branch.
    commit_file(&repo, "f.txt", "f2\n", "second feature commit");
    let oid2 = head_oid(&repo);
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "publish",
            "feature/new",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["remote_branch_existed"], true);
    assert_eq!(v["updated_existing"], true);
    assert_eq!(v["previous_remote_commit"], oid1);
    assert_eq!(v["commit"], oid2);
    assert_eq!(rev_parse(&bare, "refs/heads/feature/new"), oid2);

    // Publishing an unchanged branch again succeeds (everything up to date).
    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "publish",
            "feature/new",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(json(&out)["commit"], oid2);
}

#[test]
fn publish_refuses_diverged_or_behind_remote_and_never_forces() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);
    git_ok(&repo, &["push", "-q", "-u", "origin", "main"]);

    git_ok(&repo, &["checkout", "-q", "-b", "topic"]);
    commit_file(&repo, "t.txt", "1\n", "topic 1");
    git_ok(&repo, &["push", "-q", "-u", "origin", "topic"]);
    let oid1 = rev_parse(&bare, "refs/heads/topic");

    // Another clone pushes a different commit to topic.
    let other = t.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let bare_s = bare.to_string_lossy().into_owned();
    git_ok(t.path(), &["clone", "-q", &bare_s, other.to_str().unwrap()]);
    git_ok(&other, &["config", "user.name", "Other"]);
    git_ok(&other, &["config", "user.email", "other@example.com"]);
    git_ok(&other, &["checkout", "-q", "topic"]);
    commit_file(&other, "t.txt", "remote\n", "remote commit");
    git_ok(&other, &["push", "-q", "origin", "topic"]);
    let remote_oid = rev_parse(&bare, "refs/heads/topic");
    assert_ne!(remote_oid, oid1);

    // Local topic diverges (new local commit on the old base).
    commit_file(&repo, "t.txt", "local\n", "local commit");
    let local_oid = head_oid(&repo);

    let out = run(
        &repo,
        &["git", "branch", "publish", "topic", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], false);
    assert_eq!(v["operation"], "publish");
    assert_eq!(v["error"]["kind"], "remote_diverged");
    // Nothing was pushed.
    assert_eq!(rev_parse(&bare, "refs/heads/topic"), remote_oid);
    assert_ne!(rev_parse(&bare, "refs/heads/topic"), local_oid);

    // Local behind the remote: also refused (would need a force/rewind).
    git_ok(&repo, &["reset", "-q", "--hard", &oid1]);
    let out = run(
        &repo,
        &["git", "branch", "publish", "topic", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "remote_diverged");
    assert_eq!(rev_parse(&bare, "refs/heads/topic"), remote_oid);
}

#[test]
fn publish_errors_for_missing_local_branch_remote_and_unreachable_remote() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);

    // Missing local branch.
    let out = run(
        &repo,
        &["git", "branch", "publish", "nope", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "branch_not_found");

    // Missing remote.
    let out = run(
        &repo,
        &[
            "git", "branch", "publish", "main", "--remote", "upstream", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "remote_not_found");

    // Unreachable remote (nonexistent path): runtime error, exit 1.
    git_ok(
        &repo,
        &[
            "remote",
            "add",
            "broken",
            "/nonexistent/rtools-test-no-such-remote.git",
        ],
    );
    let out = run(
        &repo,
        &[
            "git", "branch", "publish", "main", "--remote", "broken", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["success"], false);
    assert_eq!(v["operation"], "publish");
}

#[test]
fn publish_without_set_upstream_does_not_configure_tracking() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let bare = make_bare_origin(t.path(), "origin.git");
    add_remote(&repo, "origin", &bare);

    let out = run(
        &repo,
        &[
            "git",
            "branch",
            "publish",
            "main",
            "--no-set-upstream",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v = json(&out);
    assert_eq!(v["upstream"], Value::Null);
    assert_eq!(rev_parse(&bare, "refs/heads/main"), head_oid(&repo));
    assert!(git_fail(&repo, &["config", "--get", "branch.main.merge"]));
}

// ===========================================================================
// separation from branch policy management + error contract
// ===========================================================================

#[test]
fn management_never_touches_branch_policy_files() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);
    let policy =
        "[branch]\nname = \"main\"\npolicy = \"managed\"\n\n[paths]\ninclude = [\"README.md\"]\n";
    write(&repo, ".rtools/branch.toml", policy);
    let github_policy = "[branches.main]\npolicy = \"managed\"\n\n[branches.main.paths]\ninclude = [\"README.md\"]\n";
    write(&repo, ".github/branch.toml", github_policy);
    git_ok(
        &repo,
        &["add", ".rtools/branch.toml", ".github/branch.toml"],
    );
    git_ok(&repo, &["commit", "-q", "-m", "policy"]);
    let policy_oid = rev_parse(&repo, "HEAD:.github/branch.toml");

    // create (no checkout), checkout, rename, track, delete: policy files
    // in the working tree and on the branch remain byte-identical.
    assert!(run(&repo, &["git", "branch", "create", "dev"])
        .status
        .success());
    assert!(run(&repo, &["git", "branch", "checkout", "dev"])
        .status
        .success());
    assert!(run(&repo, &["git", "branch", "rename", "dev", "dev2"])
        .status
        .success());
    assert!(run(&repo, &["git", "branch", "checkout", "main"])
        .status
        .success());
    assert!(run(&repo, &["git", "branch", "delete", "dev2", "--yes"])
        .status
        .success());
    assert_eq!(
        fs::read_to_string(repo.join(".github/branch.toml")).unwrap(),
        github_policy
    );
    assert_eq!(
        fs::read_to_string(repo.join(".rtools/branch.toml")).unwrap(),
        policy
    );
    assert_eq!(rev_parse(&repo, "HEAD:.github/branch.toml"), policy_oid);

    // The existing policy commands still work alongside.
    let out = run(&repo, &["git", "branch", "list", "--format", "json"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let out = run(&repo, &["git", "branch", "validate", "--format", "json"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
}

#[test]
fn json_error_contract_and_exit_codes() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);

    // Refused operation → exit 2, structured JSON on stdout, stderr message.
    let out = run(
        &repo,
        &[
            "git", "branch", "checkout", "missing", "--format", "json", "--pretty",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let v = json(&out);
    assert_eq!(v["success"], false);
    assert_eq!(v["operation"], "checkout");
    assert_eq!(v["error"]["kind"], "branch_not_found");
    assert!(v["error"]["message"].as_str().unwrap().contains("missing"));
    assert!(stderr(&out).starts_with("error: "));

    // --quiet suppresses stderr but keeps the JSON payload on stdout.
    let out = run(
        &repo,
        &[
            "git", "branch", "checkout", "missing", "--format", "json", "--quiet",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).is_empty());
    assert_eq!(json(&out)["success"], false);

    // Not a repository → exit 2, kind not_a_repository.
    let not_repo = t.path().join("plain");
    fs::create_dir_all(&not_repo).unwrap();
    let out = run(
        &not_repo,
        &["git", "branch", "create", "x", "--format", "json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json(&out)["error"]["kind"], "not_a_repository");

    // Unsupported format → exit 2 (before touching the repo).
    let out = run(&repo, &["git", "branch", "create", "x", "--format", "yaml"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn workspace_flag_controls_repository_confinement() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    let other = t.path().join("other");
    init_repo(&repo);
    init_repo(&other);

    // Running from inside `repo` with `--workspace other`: the repository
    // path (default `.`) resolves against the workspace, so the operation
    // acts on `other`, never on the current directory's repository.
    let out = Command::new(bin())
        .args(["git", "branch", "create", "x", "--format", "json"])
        .arg("--workspace")
        .arg(&other)
        .current_dir(&repo)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(branch_list(&other).contains(&"x".to_string()));
    assert!(!branch_list(&repo).contains(&"x".to_string()));

    // The path is resolved against the workspace: a symlink inside the
    // workspace that points at a repository outside it is followed and then
    // refused by the confinement check.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&repo, other.join("escape")).unwrap();
        let out = Command::new(bin())
            .args(["git", "branch", "--workspace"])
            .arg(&other)
            .args(["escape", "create", "y", "--format", "json"])
            .current_dir(&other)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "stdout: {} stderr: {}",
            stdout(&out),
            stderr(&out)
        );
        assert_eq!(json(&out)["error"]["kind"], "outside_workspace");
        assert!(!branch_list(&repo).contains(&"y".to_string()));
    }
}

#[test]
fn text_output_and_help_are_available_for_every_management_subcommand() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    init_repo(&repo);

    let out = run(&repo, &["git", "branch", "create", "feature"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(
        stdout(&out).contains("Created branch feature"),
        "stdout: {}",
        stdout(&out)
    );

    for sub in ["create", "checkout", "rename", "delete", "track", "publish"] {
        let out = Command::new(bin())
            .args(["git", "branch", sub, "--help"])
            .output()
            .unwrap();
        assert!(out.status.success(), "help failed for {sub}");
        let s = stdout(&out);
        assert!(s.contains("Usage:"), "usage missing for {sub}: {s}");
        assert!(
            s.contains("Exit codes:"),
            "exit codes missing for {sub}: {s}"
        );
    }
    let help = Command::new(bin())
        .args(["git", "branch", "--help"])
        .output()
        .unwrap();
    let s = stdout(&help);
    for token in [
        "create",
        "checkout",
        "rename",
        "delete",
        "track",
        "publish",
        "BRANCH MANAGEMENT",
    ] {
        assert!(
            s.contains(token),
            "`{token}` missing in `git branch --help`:\n{s}"
        );
    }
}
