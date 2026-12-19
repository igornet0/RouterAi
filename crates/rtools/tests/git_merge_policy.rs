//! Integration tests for `rtools git merge <source> <target>`: policy of the
//! target branch is read from the target's Git tree (never the working tree),
//! the merge result is reconciled against that policy and nothing is committed
//! or pushed without an explicit `--commit --yes`.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use git2::{Repository, Signature};
use tempfile::TempDir;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn init_repo(dir: &TempDir) -> Repository {
    let repo = Repository::init(dir.path()).unwrap();
    {
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Test User").unwrap();
        cfg.set_str("user.email", "test@example.com").unwrap();
    }
    // libgit2 hardcodes `refs/heads/master` for an unborn HEAD regardless of
    // `init.defaultBranch`; these tests assume `main`.
    repo.set_head("refs/heads/main").unwrap();
    repo
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, content).unwrap();
}

fn commit_all(repo: &Repository, msg: &str) {
    let mut index = repo.index().unwrap();
    index
        .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();
    let head = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let parents: Vec<&git2::Commit> = head.iter().collect();
    repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &parents)
        .unwrap();
}

fn checkout(repo: &Repository, branch: &str) {
    let refname = format!("refs/heads/{branch}");
    repo.set_head(&refname).unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .unwrap();
}

fn branch_from(repo: &Repository, name: &str) {
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(name, &head, true).unwrap();
    checkout(repo, name);
}

fn run(ws: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    if !args
        .iter()
        .any(|a| *a == "--workspace" || *a == "--help" || *a == "-h")
    {
        cmd.arg("--workspace").arg(ws);
    }
    cmd.current_dir(ws);
    cmd.output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn ok(ws: &Path, args: &[&str]) -> Output {
    let out = run(ws, args);
    assert!(
        out.status.success(),
        "rtools {:?} failed: {}\nstdout: {}\nstderr: {}",
        args,
        out.status,
        stdout(&out),
        stderr(&out)
    );
    out
}

fn git_ok(ws: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(ws)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_str(&stdout(out))
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{}", stdout(out)))
}

/// `.github/branch.toml` policy for `main` that forbids `docs/**`.
const MAIN_POLICY: &str = r#"[settings]
version = 1

[branches.main]
policy = "managed"
include = ["src/**", "README.md", ".github/**"]
exclude = ["docs/**"]
"#;

/// Repository with:
/// * `main` (checked out): `.github/branch.toml` = MAIN_POLICY, `src/main.rs`,
///   `src/shared.rs`, `README.md`;
/// * `dev`: forked from `main`, adds `docs/guide.md`, `examples/demo.rs`,
///   modifies `src/shared.rs`, adds `src/dev.rs`, and carries its own policy
///   that allows `docs/**` and `examples/**` and excludes `src/removed.rs`
///   (which `main` includes, so the policies disagree). `main` is an ancestor
///   of `dev`, so merging `dev` into `main` is reported as `fast-forward` (it
///   is still created with `--no-ff` so the target policy is checked).
fn setup_repo() -> (TempDir, Repository) {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), ".github/branch.toml", MAIN_POLICY);
    write(dir.path(), "README.md", "# demo\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    write(dir.path(), "src/shared.rs", "pub fn shared() {}\n");
    commit_all(&repo, "main init");

    branch_from(&repo, "dev");
    write(dir.path(), "docs/guide.md", "dev guide\n");
    write(dir.path(), "examples/demo.rs", "fn main() {}\n");
    write(dir.path(), "src/shared.rs", "pub fn shared() { dev(); }\n");
    write(dir.path(), "src/dev.rs", "pub fn dev() {}\n");
    write(
        dir.path(),
        ".github/branch.toml",
        r#"[settings]
version = 1

[branches.dev]
policy = "managed"
include = ["src/**", "docs/**", "examples/**", "README.md", ".github/**"]
exclude = ["src/removed.rs"]
"#,
    );
    // A tracked file that the dev policy forbids: `dev` is a valid managed
    // branch (the validator reports warnings, not errors, for disallowed files).
    write(dir.path(), "src/removed.rs", "pub fn removed() {}\n");
    commit_all(&repo, "dev work");

    checkout(&repo, "main");
    (dir, repo)
}

// ---------------------------------------------------------------------------
// Plan (dry-run, the default)
// ---------------------------------------------------------------------------

#[test]
fn plan_is_read_only_and_reports_expected_tree() {
    let (dir, repo) = setup_repo();
    let head_before = git_ok(dir.path(), &["rev-parse", "HEAD"]);
    let status_before = git_ok(dir.path(), &["status", "--porcelain"]);

    let out = ok(dir.path(), &["git", "merge", "dev", "main"]);
    let text = stdout(&out);
    for needle in [
        "Branch Merge",
        "Source: dev",
        "Target: main",
        "Analysis: fast-forward",
        "Target policy: .github/branch.toml",
        "Expected result:",
        "Policy-forbidden removals: 2",
        "docs/guide.md",
        "examples/demo.rs",
        "No files modified. Use --apply to perform the merge.",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }
    assert!(!text.contains("Merge applied."), "{text}");
    // Nothing was modified by the plan.
    assert_eq!(head_before, git_ok(dir.path(), &["rev-parse", "HEAD"]));
    assert_eq!(
        status_before,
        git_ok(dir.path(), &["status", "--porcelain"])
    );
    assert!(!dir.path().join("docs/guide.md").exists());
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(repo.head().unwrap().shorthand().ok(), Some("main"));

    // JSON shape.
    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["source"], "dev");
    assert_eq!(v["target"], "main");
    assert_eq!(v["analysis"], "fast-forward");
    assert_eq!(v["policy_valid"], true, "{v:#}");
    assert_eq!(v["policy_source"], ".github/branch.toml");
    assert_eq!(v["applied"], false);
    let additions: Vec<&str> = v["expected_additions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(additions.contains(&"src/dev.rs"), "{v:#}");
    // Forbidden paths are reported as removals, not additions.
    assert!(!additions.contains(&"docs/guide.md"), "{v:#}");
    let mods: Vec<&str> = v["expected_modifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(mods.contains(&"src/shared.rs"), "{v:#}");
    let removals: Vec<&str> = v["expected_removals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert!(removals.contains(&"docs/guide.md"), "{v:#}");
    assert!(removals.contains(&"examples/demo.rs"), "{v:#}");
    assert!(!removals.contains(&"src/dev.rs"), "{v:#}");
    // Policy disagreements between source and target are informational.
    // With `.github/branch.toml` the target entry is a single-branch policy
    // (`branch.name == target`), so no conflict is reported here.
    let conflicts = v["policy_conflicts"].as_array().unwrap();
    assert!(conflicts.is_empty(), "{v:#}");

    // `--dry-run` with `--apply` is still a dry run.
    ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--dry-run"],
    );
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    let out = ok(
        dir.path(),
        &[
            "git",
            "merge",
            "dev",
            "main",
            "--apply",
            "--dry-run",
            "--json",
        ],
    );
    assert_eq!(json(&out)["applied"], false);
}

#[test]
fn plan_uses_target_git_tree_policy_not_working_tree() {
    let (dir, _repo) = setup_repo();
    // Uncommitted `.github/branch.toml` in the working tree that allows
    // everything: the plan must still use the committed target policy.
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 1\n\n[branches.main]\npolicy = \"managed\"\ninclude = [\"**\"]\n",
    );
    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    let removals: Vec<&str> = v["expected_removals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert!(removals.contains(&"docs/guide.md"), "{v:#}");
    assert!(removals.contains(&"examples/demo.rs"), "{v:#}");

    // Even a broken working-tree policy does not break the plan.
    write(dir.path(), ".github/branch.toml", "not [ valid toml\n");
    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["policy_valid"], true, "{v:#}");
}

#[test]
fn plan_warns_when_target_has_no_policy() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/a.rs", "a\n");
    commit_all(&repo, "init");
    branch_from(&repo, "dev");
    write(dir.path(), "src/b.rs", "b\n");
    commit_all(&repo, "dev");

    checkout(&repo, "main");
    let out = ok(dir.path(), &["git", "merge", "dev", "main"]);
    let text = stdout(&out);
    assert!(
        text.contains("target branch main has no policy: the merge is not reconciled"),
        "{text}"
    );
    assert!(text.contains("Target policy: none"), "{text}");
    let v = json(&ok(dir.path(), &["git", "merge", "dev", "main", "--json"]));
    assert_eq!(v["policy_valid"], true, "{v:#}");
    assert!(v["policy_source"].is_null(), "{v:#}");

    // The merge still works, without reconciliation.
    ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert!(dir.path().join("src/b.rs").exists());
    assert!(dir.path().join(".git/MERGE_HEAD").exists());
}

#[test]
fn plan_rejects_invalid_target_policy_and_apply_exits_2() {
    let (dir, repo) = setup_repo();
    // Invalid pattern in the committed target policy.
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 1\n\n[branches.main]\npolicy = \"managed\"\ninclude = [\"../escape/**\"]\n",
    );
    commit_all(&repo, "bad main policy");
    checkout(&repo, "dev");
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 1\n\n[branches.dev]\npolicy = \"managed\"\ninclude = [\"src/**\"]\n",
    );
    commit_all(&repo, "dev policy");
    checkout(&repo, "main");

    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["policy_valid"], false, "{v:#}");
    assert!(!v["policy_errors"].as_array().unwrap().is_empty(), "{v:#}");

    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("target policy is invalid"),
        "{}",
        stderr(&out)
    );
    // Nothing merged.
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert!(!dir.path().join("src/dev.rs").exists());

    // Invalid TOML syntax in `.github/branch.toml`.
    write(dir.path(), ".github/branch.toml", "not [ valid toml\n");
    commit_all(&repo, "broken toml");
    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
}

#[test]
fn plan_reports_up_to_date_and_missing_source() {
    let (dir, _repo) = setup_repo();
    // `main` is an ancestor of `dev` -> merging main into dev is up-to-date.
    let out = ok(dir.path(), &["git", "merge", "main", "dev", "--json"]);
    assert_eq!(json(&out)["analysis"], "up-to-date");

    let out = ok(dir.path(), &["git", "merge", "no-such", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["analysis"], "missing-source");
    assert_eq!(v["applied"], false);
    let out = run(
        dir.path(),
        &["git", "merge", "no-such", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
}

#[test]
fn rejects_unknown_target_and_same_branch() {
    let (dir, _repo) = setup_repo();
    let out = run(dir.path(), &["git", "merge", "dev", "no-such"]);
    assert!(!out.status.success());
    let out = run(dir.path(), &["git", "merge", "main", "main"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("same branch"), "{}", stderr(&out));
}

// ---------------------------------------------------------------------------
// Apply
// ---------------------------------------------------------------------------

#[test]
fn apply_requires_explicit_confirmation() {
    let (dir, _repo) = setup_repo();
    let out = run(dir.path(), &["git", "merge", "dev", "main", "--apply"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("requires explicit confirmation"),
        "{}",
        stderr(&out)
    );
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert!(!dir.path().join("docs/guide.md").exists());
}

#[test]
fn apply_reconciles_forbidden_files_and_keeps_untracked_data() {
    let (dir, _repo) = setup_repo();
    write(dir.path(), "notes.txt", "untracked\n");
    write(dir.path(), "docs/local.md", "untracked docs\n");
    let head_before = git_ok(dir.path(), &["rev-parse", "HEAD"]);

    let out = ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    let text = stdout(&out);
    assert!(text.contains("Merge applied."), "{text}");
    assert!(
        text.contains("Policy reconciliation: removed 2 forbidden tracked file(s)"),
        "{text}"
    );
    assert!(text.contains("removed: docs/guide.md"), "{text}");
    assert!(text.contains("removed: examples/demo.rs"), "{text}");
    assert!(
        text.contains("Merge is not committed"),
        "merge must not auto-commit:\n{text}"
    );

    // Resulting tree: additions kept, forbidden removed, merge not committed.
    assert!(dir.path().join("src/dev.rs").exists());
    assert!(dir.path().join("src/main.rs").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("src/shared.rs")).unwrap(),
        "pub fn shared() { dev(); }\n"
    );
    assert!(!dir.path().join("docs/guide.md").exists());
    assert!(!dir.path().join("examples/demo.rs").exists());
    assert!(!dir.path().join("examples").exists(), "empty dir pruned");

    // Untracked files are never touched.
    assert_eq!(
        fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
        "untracked\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/local.md")).unwrap(),
        "untracked docs\n"
    );

    // No commit was created; the merge is staged with MERGE_HEAD present.
    assert_eq!(head_before, git_ok(dir.path(), &["rev-parse", "HEAD"]));
    assert!(dir.path().join(".git/MERGE_HEAD").exists());
    let staged = git_ok(dir.path(), &["diff", "--cached", "--name-only"]);
    assert!(staged.contains("src/dev.rs"), "{staged}");
    assert!(!staged.contains("docs/guide.md"), "{staged}");
    let tracked = git_ok(dir.path(), &["ls-files"]);
    assert!(tracked.contains("src/dev.rs"), "{tracked}");
    assert!(!tracked.contains("docs/guide.md"), "{tracked}");
    assert!(!tracked.contains("examples/demo.rs"), "{tracked}");
    assert!(!tracked.contains("notes.txt"), "{tracked}");

    // A backup of the removed tracked files was created.
    let backups = dir.path().join(".git/rtools-branch-backups");
    let files: Vec<String> = fs::read_dir(&backups)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        files.iter().any(|f| f.ends_with(".json")),
        "backup record missing: {files:?}"
    );
    // The backup record is the only new file; the removed blobs are still
    // stored as Git objects reachable from the source branch.
    let record = files
        .iter()
        .find(|f| f.ends_with(".json"))
        .and_then(|f| fs::read_to_string(backups.join(f)).ok())
        .unwrap();
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    let paths: Vec<&str> = record["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"docs/guide.md"), "{record:#}");
    assert!(paths.contains(&"examples/demo.rs"), "{record:#}");
    assert_eq!(record["source"], "dev");
    assert_eq!(record["target"], "main");
}

#[test]
fn apply_json_reports_reconciliation_outcome() {
    let (dir, _repo) = setup_repo();
    let out = ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    let v = json(&out);
    assert_eq!(v["applied"], true, "{v:#}");
    assert_eq!(v["merge_performed"], true, "{v:#}");
    assert_eq!(v["conflicted"], false, "{v:#}");
    assert_eq!(v["reconciliation_complete"], true, "{v:#}");
    assert_eq!(v["committed"], false, "{v:#}");
    assert_eq!(v["merge_state_cleaned"], false, "{v:#}");
    let removed: Vec<&str> = v["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(removed.contains(&"docs/guide.md"), "{v:#}");
    assert!(removed.contains(&"examples/demo.rs"), "{v:#}");
    assert!(v["backup_id"].is_string(), "{v:#}");
    assert!(!v["forbidden"].as_array().unwrap().is_empty(), "{v:#}");
}

#[test]
fn commit_creates_merge_commit_after_reconciliation() {
    let (dir, _repo) = setup_repo();
    let parent_before = git_ok(dir.path(), &["rev-parse", "HEAD"])
        .trim()
        .to_string();
    let out = ok(
        dir.path(),
        &[
            "git", "merge", "dev", "main", "--apply", "--yes", "--commit", "--json",
        ],
    );
    let v = json(&out);
    assert_eq!(v["committed"], true, "{v:#}");
    assert_eq!(v["merge_state_cleaned"], true, "{v:#}");
    let commit = v["commit_oid"].as_str().unwrap().to_string();
    assert_eq!(commit, git_ok(dir.path(), &["rev-parse", "HEAD"]).trim());
    // Two parents: the previous main and the source branch tip.
    let parents = git_ok(dir.path(), &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3, "{parents}");
    assert!(parents.contains(&parent_before), "{parents}");
    assert!(
        parents.contains(git_ok(dir.path(), &["rev-parse", "dev"]).trim()),
        "{parents}"
    );
    // Merge state is cleaned up and the working tree is clean.
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(git_ok(dir.path(), &["status", "--porcelain"]).trim(), "");
    let tree = git_ok(dir.path(), &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(tree.contains("src/dev.rs"), "{tree}");
    assert!(!tree.contains("docs/guide.md"), "{tree}");
    assert!(!tree.contains("examples/demo.rs"), "{tree}");
    // Nothing is pushed: the repository has no remotes.
    assert_eq!(git_ok(dir.path(), &["remote"]).trim(), "");
}

#[test]
fn pending_merge_can_be_committed_later_and_is_not_redone() {
    let (dir, _repo) = setup_repo();
    ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert!(dir.path().join(".git/MERGE_HEAD").exists());
    let head_after_apply = git_ok(dir.path(), &["rev-parse", "HEAD"]);

    // Plan reports the pending merge instead of a dirty working tree.
    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["pending_merge"], true, "{v:#}");
    assert_eq!(v["analysis"], "fast-forward", "{v:#}");
    assert_eq!(v["applied"], false, "{v:#}");
    assert!(
        v["warnings"].as_array().unwrap().iter().any(|w| w
            .as_str()
            .unwrap()
            .contains("uncommitted merge of dev into main")),
        "{v:#}"
    );

    // Re-applying without --commit refuses instead of re-running the merge.
    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert_eq!(head_after_apply, git_ok(dir.path(), &["rev-parse", "HEAD"]));

    // `--commit --yes` finalizes the pending merge without redoing it.
    let out = ok(
        dir.path(),
        &[
            "git", "merge", "dev", "main", "--apply", "--yes", "--commit", "--json",
        ],
    );
    let v = json(&out);
    assert_eq!(v["committed"], true, "{v:#}");
    assert_eq!(v["pending_merge"], true, "{v:#}");
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert!(!dir.path().join(".git/rtools-merge-state").exists());
    let parents = git_ok(dir.path(), &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3, "{parents}");
    let tree = git_ok(dir.path(), &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(!tree.contains("docs/guide.md"), "{tree}");
    assert!(tree.contains("src/dev.rs"), "{tree}");

    // Now the target already contains the source.
    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    assert_eq!(json(&out)["analysis"], "up-to-date");
}

#[test]
fn refuses_dirty_working_tree_and_keeps_changes() {
    let (dir, _repo) = setup_repo();
    write(
        dir.path(),
        "src/main.rs",
        "fn main() { /* local edit */ }\n",
    );
    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("working tree is not clean"),
        "{}",
        stderr(&out)
    );
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("src/main.rs")).unwrap(),
        "fn main() { /* local edit */ }\n"
    );
    assert!(!dir.path().join("src/dev.rs").exists());

    // A staged change is also refused.
    git_ok(dir.path(), &["add", "src/main.rs"]);
    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("src/main.rs")).unwrap(),
        "fn main() { /* local edit */ }\n"
    );
}

#[test]
fn refuses_when_target_is_not_checked_out() {
    let (dir, repo) = setup_repo();
    checkout(&repo, "dev");
    // `dev` is checked out; merging `dev` into `main` must refuse because the
    // target branch `main` is not checked out.
    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("not checked out"), "{}", stderr(&out));
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
}

#[test]
fn refuses_untracked_file_that_merge_would_overwrite() {
    let (dir, _repo) = setup_repo();
    // `dev` adds `src/dev.rs`; an untracked file with the same path exists on
    // `main`.
    write(dir.path(), "src/dev.rs", "local untracked work\n");
    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("would be overwritten"),
        "{}",
        stderr(&out)
    );
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("src/dev.rs")).unwrap(),
        "local untracked work\n"
    );
}

#[test]
fn refuses_when_target_tracks_files_outside_its_own_policy() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    // The target policy forbids `docs/**`, but `docs/old.md` is committed on
    // `main` itself.
    write(dir.path(), ".github/branch.toml", MAIN_POLICY);
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    write(dir.path(), "docs/old.md", "already tracked\n");
    commit_all(&repo, "init");
    branch_from(&repo, "dev");
    write(dir.path(), "src/dev.rs", "dev\n");
    commit_all(&repo, "dev");
    checkout(&repo, "main");

    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    let forbidden: Vec<&str> = v["target_forbidden"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(forbidden, vec!["docs/old.md"], "{v:#}");
    let warnings = v["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("outside the target policy")),
        "{v:#}"
    );

    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("already tracks"), "{}", stderr(&out));
    // The target's own file was not touched.
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/old.md")).unwrap(),
        "already tracked\n"
    );
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
}

#[test]
fn conflict_is_never_resolved_and_branch_stays_unchanged() {
    let (dir, repo) = setup_repo();
    // `main` changes `src/shared.rs` differently from `dev`.
    write(dir.path(), "src/shared.rs", "pub fn shared() { main(); }\n");
    commit_all(&repo, "main shared");
    let head_before = git_ok(dir.path(), &["rev-parse", "HEAD"]);
    let status_before = git_ok(dir.path(), &["status", "--porcelain"]);

    let out = run(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let v = json(&out);
    assert_eq!(v["conflicted"], true, "{v:#}");
    assert_eq!(v["applied"], true, "{v:#}");
    assert_eq!(v["committed"], false, "{v:#}");
    assert_eq!(v["merge_state_cleaned"], true, "{v:#}");
    assert_eq!(v["reconciliation_complete"], false, "{v:#}");
    let conflicts: Vec<&str> = v["conflicts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(conflicts.contains(&"src/shared.rs"), "{v:#}");

    // Conflict markers are never auto-resolved and the branch is unchanged.
    assert!(!dir.path().join(".git/MERGE_HEAD").exists());
    assert!(!dir.path().join(".git/rtools-merge-state").exists());
    assert_eq!(head_before, git_ok(dir.path(), &["rev-parse", "HEAD"]));
    assert_eq!(
        status_before,
        git_ok(dir.path(), &["status", "--porcelain"])
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("src/shared.rs")).unwrap(),
        "pub fn shared() { main(); }\n"
    );
    assert!(!dir.path().join("docs/guide.md").exists());
    assert!(!dir.path().join("src/dev.rs").exists());
}

#[test]
fn apply_merges_target_policy_file_from_source_when_target_has_none() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    commit_all(&repo, "init");
    branch_from(&repo, "dev");
    // `dev` introduces a `.github/branch.toml` with a dev entry only.
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 1\n\n[branches.dev]\npolicy = \"managed\"\ninclude = [\"src/**\", \"README.md\", \".github/**\"]\n",
    );
    write(dir.path(), "src/dev.rs", "dev\n");
    commit_all(&repo, "dev");
    checkout(&repo, "main");

    // `main` has no policy in its tree: merge is not reconciled (the policy
    // file of the source is simply merged in).
    let out = ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    let v = json(&out);
    assert!(v["policy_source"].is_null(), "{v:#}");
    assert_eq!(v["reconciliation_complete"], true, "{v:#}");
    assert!(dir.path().join(".github/branch.toml").exists());
    assert!(dir.path().join("src/dev.rs").exists());
    assert!(dir.path().join(".git/MERGE_HEAD").exists());
}

#[test]
fn apply_warns_when_policy_file_exists_only_in_working_tree() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    commit_all(&repo, "init");
    branch_from(&repo, "dev");
    write(dir.path(), "src/dev.rs", "dev\n");
    commit_all(&repo, "dev");
    checkout(&repo, "main");
    // Uncommitted `.github/branch.toml` in the working tree: not in the
    // target Git tree, so it must not drive reconciliation.
    write(dir.path(), ".github/branch.toml", MAIN_POLICY);

    let out = ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    let v = json(&out);
    assert!(v["policy_source"].is_null(), "{v:#}");
    let warnings: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("exists in the working tree but is not committed")),
        "{v:#}"
    );
}

#[test]
fn merge_from_unmanaged_target_does_not_reconcile() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 1\n\n[branches.main]\npolicy = \"unmanaged\"\n",
    );
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    commit_all(&repo, "main unmanaged");
    branch_from(&repo, "dev");
    write(dir.path(), "docs/dev.md", "dev docs\n");
    write(dir.path(), "src/dev.rs", "dev\n");
    commit_all(&repo, "dev");
    checkout(&repo, "main");
    let out = ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    let v = json(&out);
    assert_eq!(v["policy_source"], ".github/branch.toml", "{v:#}");
    let warnings: Vec<&str> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("policy unmanaged")),
        "{v:#}"
    );
    assert!(
        v["target_forbidden"].as_array().unwrap().is_empty(),
        "{v:#}"
    );
    assert_eq!(v["reconciliation_complete"], true, "{v:#}");
    // Everything from `dev` was merged; nothing removed.
    assert!(dir.path().join("docs/dev.md").exists());
    assert!(dir.path().join("src/dev.rs").exists());
    assert!(v["removed"].as_array().unwrap().is_empty(), "{v:#}");
    assert!(
        v["target_forbidden"].as_array().unwrap().is_empty(),
        "{v:#}"
    );
}

#[test]
fn merge_handles_modifications_and_deletions_from_source() {
    let (dir, repo) = setup_repo();
    // On dev: delete `src/main.rs` (allowed by dev policy? no: dev includes
    // `src/**`; a deletion is fine) and rename `docs/guide.md`.
    checkout(&repo, "dev");
    fs::remove_file(dir.path().join("src/main.rs")).unwrap();
    fs::rename(
        dir.path().join("docs/guide.md"),
        dir.path().join("docs/renamed.md"),
    )
    .unwrap();
    write(dir.path(), "src/dev.rs", "pub fn dev() { /* v2 */ }\n");
    commit_all(&repo, "dev deletes and renames");
    checkout(&repo, "main");

    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    let additions: Vec<&str> = v["expected_additions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(additions.contains(&"src/dev.rs"), "{v:#}");
    assert!(!additions.contains(&"docs/renamed.md"), "{v:#}");
    assert!(!additions.contains(&"docs/guide.md"), "{v:#}");
    let mods: Vec<&str> = v["expected_modifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(!mods.contains(&"src/dev.rs"), "{v:#}");
    let removals: Vec<&str> = v["expected_removals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    // Policy-forbidden paths of the merge result: the renamed docs file and
    // the examples file (both outside main's `src/**`/`README.md` include).
    assert!(removals.contains(&"docs/renamed.md"), "{v:#}");
    assert!(removals.contains(&"examples/demo.rs"), "{v:#}");
    // The rename origin no longer exists in the merge result, and the
    // source-side deletion of `src/main.rs` is handled by the merge itself
    // (not a policy removal).
    assert!(!removals.contains(&"docs/guide.md"), "{v:#}");
    assert!(!removals.contains(&"src/main.rs"), "{v:#}");

    ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert!(!dir.path().join("src/main.rs").exists());
    assert!(!dir.path().join("docs").exists(), "all docs removed");
    assert!(!dir.path().join("examples").exists());
    assert!(dir.path().join("src/dev.rs").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("src/dev.rs")).unwrap(),
        "pub fn dev() { /* v2 */ }\n"
    );
}

#[test]
fn unrelated_histories_are_merged_and_reconciled() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), ".github/branch.toml", MAIN_POLICY);
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    commit_all(&repo, "main root");

    // Orphan branch `docs` with its own root commit.
    let mut index = repo.index().unwrap();
    index.clear().unwrap();
    write(dir.path(), "docs/only.md", "orphan docs\n");
    index.add_path(Path::new("docs/only.md")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();
    let oid = repo
        .commit(None, &sig, &sig, "orphan root", &tree, &[])
        .unwrap();
    repo.branch("docs", &repo.find_commit(oid).unwrap(), true)
        .unwrap();
    // Reset index + working tree to `main` HEAD; the orphan commit lives on.
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    repo.reset(head.as_object(), git2::ResetType::Hard, None)
        .unwrap();
    assert_eq!(git_ok(dir.path(), &["status", "--porcelain"]), "");

    let out = ok(dir.path(), &["git", "merge", "docs", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["analysis"], "unrelated-histories", "{v:#}");
    let removals: Vec<&str> = v["expected_removals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert!(removals.contains(&"docs/only.md"), "{v:#}");
    assert!(
        v["expected_modifications"].as_array().unwrap().is_empty(),
        "{v:#}"
    );

    ok(
        dir.path(),
        &["git", "merge", "docs", "main", "--apply", "--yes"],
    );
    assert!(!dir.path().join("docs/only.md").exists());
    assert!(dir.path().join("src/main.rs").exists());
    assert!(dir.path().join("README.md").exists());
}

#[test]
fn merge_works_with_legacy_target_policy() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(
        dir.path(),
        ".rtools/branch.toml",
        r#"[branch]
name = "main"
policy = "managed"

[paths]
include = ["src/**", "README.md", ".rtools/**"]
"#,
    );
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    commit_all(&repo, "main legacy");
    branch_from(&repo, "dev");
    write(dir.path(), "docs/dev.md", "dev docs\n");
    write(dir.path(), "src/dev.rs", "dev\n");
    commit_all(&repo, "dev");
    checkout(&repo, "main");

    let out = ok(dir.path(), &["git", "merge", "dev", "main", "--json"]);
    let v = json(&out);
    assert_eq!(v["policy_source"], ".rtools/branch.toml", "{v:#}");
    let removals: Vec<&str> = v["expected_removals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert!(removals.contains(&"docs/dev.md"), "{v:#}");

    ok(
        dir.path(),
        &["git", "merge", "dev", "main", "--apply", "--yes"],
    );
    assert!(!dir.path().join("docs/dev.md").exists());
    assert!(dir.path().join("src/dev.rs").exists());
}

#[test]
fn merge_help_lists_flags() {
    let out = ok(Path::new("."), &["git", "merge", "--help"]);
    let text = stdout(&out);
    for needle in [
        "--apply",
        "--dry-run",
        "--commit",
        "--yes",
        "--json",
        "--pretty",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }
}
