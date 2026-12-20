//! Integration tests for Local Branch Management (`rtools git branch
//! list|view|config|validate|diff|sync|restore|backups`).

use std::fs;
use std::path::Path;
use std::process::Command;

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
    let sig = repo.signature().unwrap();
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

fn run(ws: &Path, args: &[&str]) -> std::process::Output {
    Command::new(bin())
        .args(args)
        .arg("--workspace")
        .arg(ws)
        .output()
        .unwrap()
}

fn stdout(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn list_files(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else if let Ok(rel) = p.strip_prefix(base) {
                    out.push(rel.to_string_lossy().into_owned());
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

const DEV_CONFIG: &str = r#"
[branch]
name = "dev"
policy = "managed"

[paths]
include = ["src/**", "tests/**", "docs/**", "examples/**", "Cargo.toml", "README.md", ".rtools/**"]
exclude = ["target/**", ".env", "*.log"]
"#;

const MAIN_CONFIG: &str = r#"
[branch]
name = "main"
policy = "managed"

[paths]
include = ["src/**", "tests/**", "Cargo.toml", "README.md", ".rtools/**"]
exclude = ["target/**", ".env", "*.log"]
"#;

/// Build a repository with `main` (policy MAIN_CONFIG) and `dev` (policy
/// DEV_CONFIG) where dev has docs/ and examples/ that main does not allow.
fn setup_two_branches() -> (TempDir, Repository) {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), ".rtools/branch.toml", MAIN_CONFIG);
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    write(dir.path(), "tests/t.rs", "// test\n");
    write(dir.path(), "Cargo.toml", "[package]\nname = \"x\"\n");
    write(dir.path(), "README.md", "# x\n");
    commit_all(&repo, "main initial");

    // dev branch: start from main and add docs/examples.
    branch_from(&repo, "dev");
    write(dir.path(), ".rtools/branch.toml", DEV_CONFIG);
    write(dir.path(), "docs/DEVELOPMENT.md", "dev docs\n");
    write(dir.path(), "examples/demo.dc", "demo\n");
    commit_all(&repo, "dev adds docs and examples");

    checkout(&repo, "main");
    (dir, repo)
}

#[test]
fn list_shows_local_branches_and_policies() {
    let (dir, _repo) = setup_two_branches();
    let out = run(dir.path(), &["git", "branch", "list", "--format", "json"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let branches = v["branches"].as_array().unwrap();
    let main = branches.iter().find(|b| b["name"] == "main").unwrap();
    let dev = branches.iter().find(|b| b["name"] == "dev").unwrap();
    assert_eq!(main["current"], true);
    assert_eq!(main["policy"], "managed");
    assert_eq!(dev["policy"], "managed");
    assert_eq!(dev["files"], 7);
    assert_eq!(main["files"], 5);
}

#[test]
fn view_shows_policy_and_disallowed_files() {
    let (dir, _repo) = setup_two_branches();
    let out = run(dir.path(), &["git", "branch", "view", "dev"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Policy: managed"));
    assert!(text.contains("src/**"));
    assert!(!text.contains("examples/demo.dc"), "dev allows examples");
    let out = run(
        dir.path(),
        &["git", "branch", "view", "main", "--format", "json"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["policy_name"], "main");
    let include = v["config"]["paths"]["include"].as_array().unwrap();
    assert!(include.iter().any(|p| p == "src/**"));
    assert!(!include.iter().any(|p| p == "docs/**"));
}

#[test]
fn diff_reports_only_in_source_and_target() {
    let (dir, _repo) = setup_two_branches();
    let out = run(
        dir.path(),
        &["git", "branch", "diff", "dev", "main", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let only_src: Vec<&str> = v["only_in_source"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(only_src.contains(&"docs/DEVELOPMENT.md"));
    assert!(only_src.contains(&"examples/demo.dc"));
    assert!(v["modified"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x == ".rtools/branch.toml"));
    assert!(v["only_in_target"].as_array().unwrap().is_empty());
    assert_eq!(v["same"], 4);
}

#[test]
fn sync_dry_run_plan_lists_additions_and_removals_without_mutating() {
    let (dir, _repo) = setup_two_branches();
    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--dry-run"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Branch synchronization: dev -> main"));
    assert!(text.contains("Target policy: main/.rtools/branch.toml"));
    assert!(text.contains("Files to preserve:"));
    assert!(text.contains("Dry-run: completed"));
    assert!(text.contains("Use --apply to execute synchronization."));
    // dev-only docs/examples are not in main's policy: they must NOT be added.
    assert!(!text.contains("+ docs/DEVELOPMENT.md"));
    assert!(!text.contains("+ examples/demo.dc"));
    // dev adds nothing allowed-by-main that main lacks here.
    assert!(!dir.path().join("docs").exists());

    // Plan JSON
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "sync",
            "dev",
            "main",
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["source"], "dev");
    assert_eq!(v["target"], "main");
    // Only the policy files differ between the branches; synchronization
    // never writes the target policy, so there are no actual sync changes.
    assert_eq!(v["has_changes"], false);
    assert!(v["additions"].as_array().unwrap().is_empty());
    assert_eq!(v["conflicts"].as_array().unwrap().len(), 0);
}

#[test]
fn sync_differing_policy_is_never_an_addition_or_change() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    let main_cfg = r#"
[branch]
name = "main"
policy = "managed"

[paths]
include = ["src/**", "README.md", ".rtools/**"]
exclude = ["src/only_main.rs"]
"#;
    let dev_cfg = r#"
[branch]
name = "dev"
policy = "managed"

[paths]
include = ["src/**", "README.md", ".rtools/**"]
"#;
    write(dir.path(), ".rtools/branch.toml", main_cfg);
    write(dir.path(), "src/main.rs", "fn main() {}\n");
    write(dir.path(), "src/shared.rs", "// shared\n");
    write(dir.path(), "src/only_main.rs", "pub fn m() {}\n");
    write(dir.path(), "README.md", "# x\n");
    commit_all(&repo, "main initial");
    branch_from(&repo, "dev");
    write(dir.path(), ".rtools/branch.toml", dev_cfg);
    write(dir.path(), "src/from_dev.rs", "pub fn d() {}\n");
    commit_all(&repo, "dev extra");
    checkout(&repo, "main");
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "sync",
            "dev",
            "main",
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["has_changes"], true);
    let adds: Vec<&str> = v["additions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert_eq!(adds, vec!["src/from_dev.rs"]);
    let rems: Vec<&str> = v["removals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert_eq!(rems, vec!["src/only_main.rs"]);
    // Applying must succeed on a clean worktree even though the policies
    // differ, and must leave main's policy untouched.
    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(
        fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap(),
        main_cfg
    );
    assert!(!dir.path().join("src/only_main.rs").exists());
    assert!(dir.path().join("src/from_dev.rs").exists());
}

#[test]
fn sync_apply_without_yes_on_non_tty_is_rejected() {
    let (dir, _repo) = setup_two_branches();
    // Make main need changes: add a file allowed by main policy in dev.
    let repo = Repository::open(dir.path()).unwrap();
    checkout(&repo, "dev");
    write(dir.path(), "src/extra.rs", "pub fn extra() {}\n");
    commit_all(&repo, "add extra");
    checkout(&repo, "main");

    let out = Command::new(bin())
        .args(["git", "branch", "sync", "dev", "main", "--apply"])
        .arg("--workspace")
        .arg(dir.path())
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(&out));
    assert!(stderr(&out).contains("--yes"));
    assert!(
        !dir.path().join("src/extra.rs").exists(),
        "nothing must be mutated"
    );
}

#[test]
fn sync_apply_adds_allowed_files_and_is_idempotent() {
    let (dir, repo) = setup_two_branches();
    checkout(&repo, "dev");
    write(dir.path(), "src/extra.rs", "pub fn extra() {}\n");
    write(
        dir.path(),
        "src/main.rs",
        "fn main() { println!(\"dev\"); }\n",
    );
    commit_all(&repo, "dev changes src");

    // Leave a disallowed file in main to verify removal during sync.
    checkout(&repo, "main");
    write(dir.path(), "docs/OLD.md", "old\n");
    write(dir.path(), "examples/old.dc", "old\n");
    commit_all(&repo, "main accidentally has docs");

    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("Branch synchronization applied: dev -> main"));

    // Policy file untouched.
    let policy_after = fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap();
    assert_eq!(policy_after, MAIN_CONFIG);
    // Added / modified from dev.
    assert!(
        dir.path().join("src/extra.rs").exists(),
        "extra missing; tree: {:?}",
        list_files(dir.path())
    );
    assert!(fs::read_to_string(dir.path().join("src/main.rs"))
        .unwrap()
        .contains("println"));
    // Removed because not allowed by main policy.
    assert!(!dir.path().join("docs/OLD.md").exists());
    assert!(!dir.path().join("examples/old.dc").exists());

    // Second dry-run must report no changes (idempotent).
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "sync",
            "dev",
            "main",
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["additions"].as_array().unwrap().len(), 0);
    assert_eq!(v["removals"].as_array().unwrap().len(), 0);
    // Only the target policy file differs; apply never overwrites it.
    let mods: Vec<&str> = v["modifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert!(
        mods.iter().all(|p| *p == ".rtools/branch.toml"),
        "mods: {mods:?}"
    );

    // Second apply is a no-op.
    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert!(out.status.success());
    assert!(stdout(&out).contains("Nothing to synchronize"));
}

#[test]
fn sync_removes_disallowed_files_and_never_removes_policy_file() {
    let (dir, repo) = setup_two_branches();
    // Switch main to a stricter policy that does not admit docs/ (already the
    // case) and add docs in main; then sync dev -> main.
    checkout(&repo, "dev");
    // Make dev's policy admit a path that main will remove.
    write(dir.path(), "Cargo.toml", "[package]\nname = \"dev\"\n");
    commit_all(&repo, "dev cargo");
    checkout(&repo, "main");
    write(dir.path(), "docs/MAIN_ONLY.md", "x\n");
    write(dir.path(), "README.md", "# main\n");
    commit_all(&repo, "main docs");

    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(!dir.path().join("docs/MAIN_ONLY.md").exists());
    assert!(dir.path().join(".rtools/branch.toml").exists());
    assert!(fs::read_to_string(dir.path().join("Cargo.toml"))
        .unwrap()
        .contains("dev"));
    // README.md changed in main only: dev (source) still has the original
    // content, so synchronization overwrites the admitted file with source.
    assert!(fs::read_to_string(dir.path().join("README.md"))
        .unwrap()
        .contains("# x"));
}

#[test]
fn sync_refuses_dirty_working_tree_without_force() {
    let (dir, repo) = setup_two_branches();
    checkout(&repo, "dev");
    write(dir.path(), "src/extra.rs", "pub fn extra() {}\n");
    commit_all(&repo, "add extra");
    checkout(&repo, "main");
    // Dirty the working tree with an untracked file.
    write(dir.path(), "scratch.txt", "untracked\n");

    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("not clean") || stderr(&out).contains("not clean"));
    assert!(!dir.path().join("src/extra.rs").exists());
    assert!(
        dir.path().join("scratch.txt").exists(),
        "untracked file preserved"
    );
}

#[test]
fn sync_refuses_when_untracked_file_would_be_overwritten() {
    let (dir, repo) = setup_two_branches();
    checkout(&repo, "dev");
    write(dir.path(), "src/new.rs", "from dev\n");
    commit_all(&repo, "add new");
    checkout(&repo, "main");
    // Untracked file at the same path as an addition.
    write(dir.path(), "src/new.rs", "user's untracked work\n");

    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("src/new.rs")).unwrap(),
        "user's untracked work\n"
    );
}

#[test]
fn sync_force_skips_user_modified_files_and_keeps_them() {
    let (dir, repo) = setup_two_branches();
    checkout(&repo, "dev");
    write(dir.path(), "src/extra.rs", "from dev\n");
    write(dir.path(), "src/new.rs", "from dev\n");
    commit_all(&repo, "dev content");
    checkout(&repo, "main");
    // User modification of a file that sync wants to add, plus an unrelated
    // tracked modification.
    write(dir.path(), "src/new.rs", "user edited\n");
    write(dir.path(), "README.md", "# user edited\n");

    // Without --force: refused.
    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(out.status.code(), Some(2));

    // With --force: allowed, user files untouched (skipped), safe addition applied.
    let out = run(
        dir.path(),
        &[
            "git", "branch", "sync", "dev", "main", "--apply", "--yes", "--force",
        ],
    );
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("src/new.rs")).unwrap(),
        "user edited\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
        "# user edited\n"
    );
    assert!(
        dir.path().join("src/extra.rs").exists(),
        "safe addition applied"
    );
}

#[test]
fn policy_conflict_stops_sync() {
    let (dir, repo) = setup_two_branches();
    // Target main policy: contradictory include + exclude for Cargo.toml.
    let bad = r#"
[branch]
name = "main"
policy = "managed"
[paths]
include = ["src/**", "Cargo.toml"]
exclude = ["Cargo.toml"]
"#;
    // Config::parse now validates, so write a contradiction that passes parse:
    // source excludes a file the target includes literally.
    let _ = bad;
    checkout(&repo, "main");
    write(
        dir.path(),
        ".rtools/branch.toml",
        r#"
[branch]
name = "main"
policy = "managed"
[paths]
include = ["src/**", "Cargo.toml"]
exclude = ["target/**"]
"#,
    );
    commit_all(&repo, "main stricter include");
    checkout(&repo, "dev");
    write(
        dir.path(),
        ".rtools/branch.toml",
        r#"
[branch]
name = "dev"
policy = "managed"
[paths]
include = ["src/**", "Cargo.toml"]
exclude = ["Cargo.toml"]
"#,
    );
    commit_all(&repo, "dev excludes cargo");
    checkout(&repo, "main");

    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "sync",
            "dev",
            "main",
            "--dry-run",
            "--format",
            "json",
        ],
    );
    // Conflict dry-run refuses with exit 2 in both formats. JSON mode keeps
    // stdout parseable (the plan JSON) and sends the human plan to stderr.
    assert_eq!(
        out.status.code(),
        Some(2),
        "dry-run json conflict must refuse: stdout={:?} stderr={:?}",
        stdout(&out),
        stderr(&out)
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!(!v["conflicts"].as_array().unwrap().is_empty());
    assert!(stderr(&out).contains("Conflicts (1)"));

    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    // Text mode prints the plan + notice on stdout and nothing on stderr.
    let so = stdout(&out);
    let se = stderr(&out);
    assert!(
        so.contains("Policy conflicts prevent synchronization"),
        "stdout missing notice; stdout: {so:?}\nstderr: {se:?}"
    );
    assert!(se.is_empty(), "stderr: {se:?}");

    // JSON mode: the structured plan is the stdout contract; the human plan
    // text goes to stderr so callers can parse the refusal.
    let out = run(
        dir.path(),
        &[
            "git", "branch", "sync", "dev", "main", "--apply", "--yes", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let v: serde_json::Value =
        serde_json::from_str(&stdout(&out)).expect("stdout must be valid JSON on refusal");
    assert!(!v["conflicts"].as_array().unwrap().is_empty());
    // The human plan (with its Conflicts section) goes to stderr; the refusal
    // notice is not part of the JSON contract.
    assert!(
        stderr(&out).contains("Conflicts (1)"),
        "stderr: {}",
        stderr(&out)
    );
}

#[test]
fn staged_policy_is_effective_while_untracked_policy_is_ignored() {
    let (dir, _repo) = setup_two_branches();
    // Untracked working-tree policy is never read by validate/list/view.
    write(
        dir.path(),
        ".rtools/branch.toml",
        "this is = = not toml [[[",
    );
    let out = run(
        dir.path(),
        &["git", "branch", "validate", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], true);
    let out = run(dir.path(), &["git", "branch", "list", "--format", "json"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let main = v["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "main")
        .unwrap();
    assert_eq!(main["has_config"], true);
    assert_eq!(main["policy"], "managed");

    // Staging the corrupt policy makes validate exit 2 (staged overlay).
    let repo = Repository::open(dir.path()).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(".rtools/branch.toml")).unwrap();
    index.write().unwrap();
    let out = run(
        dir.path(),
        &["git", "branch", "validate", "--format", "json"],
    );
    assert!(
        !out.status.success(),
        "staged corrupt policy must fail validation"
    );
    let out = run(dir.path(), &["git", "branch", "list", "--format", "json"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let main = v["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["name"] == "main")
        .unwrap();
    assert!(main["config_error"].is_string(), "main: {main}");
    // Sync with a staged corrupt target policy must refuse (exit 2).
    let out = run(
        dir.path(),
        &[
            "git", "branch", "sync", "dev", "main", "--apply", "--yes", "--format", "json",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "stderr: {}", stderr(&out));
}

#[test]
fn config_init_recreates_missing_worktree_policy_from_committed_one() {
    let (dir, _repo) = setup_two_branches();
    fs::remove_file(dir.path().join(".rtools/branch.toml")).unwrap();
    // Dry-run reports creation without writing.
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "--init",
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["created"], true);
    assert_eq!(v["written"], false);
    assert!(!dir.path().join(".rtools/branch.toml").exists());
    // Apply recreates the committed policy content.
    let out = run(
        dir.path(),
        &["git", "branch", "config", "--init", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["created"], true);
    assert_eq!(v["written"], true);
    assert_eq!(
        fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap(),
        MAIN_CONFIG
    );
}

#[test]
fn backup_and_restore_roundtrip() {
    let (dir, repo) = setup_two_branches();
    checkout(&repo, "main");
    write(dir.path(), "docs/REMOVED.md", "important removed content\n");
    commit_all(&repo, "main has disallowed docs");

    let out = run(
        dir.path(),
        &[
            "git", "branch", "sync", "dev", "main", "--apply", "--yes", "--format", "json",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let backup_id = v["backup_id"].as_str().expect("backup id").to_string();
    assert!(!dir.path().join("docs/REMOVED.md").exists());

    let out = run(
        dir.path(),
        &["git", "branch", "backups", "--format", "json"],
    );
    assert!(out.status.success());
    let backups: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(backups.as_array().unwrap().len(), 1);

    let out = run(dir.path(), &["git", "branch", "restore", &backup_id]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/REMOVED.md")).unwrap(),
        "important removed content\n"
    );
}

#[test]
fn config_init_creates_default_policy() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "src/lib.rs", "pub fn x() {}\n");
    commit_all(&repo, "initial");

    let out = run(
        dir.path(),
        &["git", "branch", "config", "--init", "--dry-run"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(!dir.path().join(".rtools/branch.toml").exists());

    let out = run(dir.path(), &["git", "branch", "config", "--init"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap();
    assert!(text.contains("policy = \"managed\""));
    assert!(text.contains("\"src/**\""));
}

#[test]
fn config_set_include_and_add_exclude() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "src/lib.rs", "pub fn x() {}\n");
    commit_all(&repo, "initial");

    let out = run(dir.path(), &["git", "branch", "config", "--init"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "--add-exclude",
            "secret/**",
            "--add-include",
            "docs/**",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let text = fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap();
    assert!(text.contains("secret/**"));
    assert!(text.contains("docs/**"));
    // Invalid edit (traversal) is rejected and does not overwrite the policy.
    let before = text;
    let out = run(
        dir.path(),
        &["git", "branch", "config", "--add-include", "../evil/**"],
    );
    assert_ne!(out.status.code(), Some(0));
    assert_eq!(
        fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap(),
        before
    );
}

#[test]
fn validate_checks_policy_and_disallowed_files() {
    let (dir, _repo) = setup_two_branches();
    let out = run(
        dir.path(),
        &["git", "branch", "validate", "--format", "json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], true);
    let branches = v["branches"].as_array().unwrap();
    assert_eq!(branches.len(), 2);

    // Branch without a config file is invalid.
    let dir2 = TempDir::new().unwrap();
    let repo2 = init_repo(&dir2);
    write(dir2.path(), "a.txt", "x");
    commit_all(&repo2, "init");
    let out = run(dir2.path(), &["git", "branch", "validate", "main"]);
    assert_eq!(out.status.code(), Some(2), "stdout: {}", stdout(&out));
}

#[test]
fn sync_fails_when_target_not_checked_out() {
    let (dir, repo) = setup_two_branches();
    checkout(&repo, "dev");
    let out = run(
        dir.path(),
        &["git", "branch", "sync", "dev", "main", "--apply", "--yes"],
    );
    assert_eq!(
        out.status.code(),
        Some(2),
        "stdout: {} stderr: {}",
        stdout(&out),
        stderr(&out)
    );
    assert!(stderr(&out).contains("not checked out"));
}

#[test]
fn sync_same_branch_is_rejected() {
    let (dir, _repo) = setup_two_branches();
    let out = run(dir.path(), &["git", "branch", "sync", "main", "main"]);
    assert_ne!(out.status.code(), Some(0));
    assert!(stderr(&out).contains("same branch"));
}

#[test]
fn branch_traversal_and_option_injection_rejected() {
    let (dir, _repo) = setup_two_branches();
    let out = run(dir.path(), &["git", "branch", "view", "--upload-pack=evil"]);
    // clap rejects an option-looking positional; must not execute anything.
    assert_ne!(out.status.code(), Some(0));
    let out = run(dir.path(), &["git", "branch", "view", "does-not-exist"]);
    assert_ne!(out.status.code(), Some(0));
}

#[test]
fn branch_legacy_invocation_still_works() {
    let (dir, _repo) = setup_two_branches();
    let out = run(dir.path(), &["git", "branch"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(stdout(&out).contains("* main"));
    let out = run(dir.path(), &["git", "branch", "--name", "dev"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains(" dev"));
    let out = run(
        dir.path(),
        &["git", "branch", "--name", "dev", "--format", "json"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["branches"].as_array().unwrap().len(), 1);
}

#[test]
fn help_lists_branch_subcommands() {
    let out = Command::new(bin())
        .args(["git", "branch", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = stdout(&out);
    for sub in [
        "list", "view", "config", "validate", "diff", "sync", "restore", "backups",
    ] {
        assert!(s.contains(sub), "subcommand {sub} missing in help:\n{s}");
    }
    assert!(s.contains("--name"));
}

// Keep the Signature import used on all platforms (git2 requires it in
// commit helper; silence unused warning when `commit_all` is monomorphised).
#[allow(dead_code)]
fn _sig(repo: &Repository) -> Signature<'static> {
    repo.signature().unwrap()
}
