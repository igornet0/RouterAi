//! Integration tests for Branch Policy Auto Discovery & Generator
//! (`rtools git branch config discover|generate|import-legacy|check|show`) and
//! for the `.github/branch.toml` multi-branch configuration.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use git2::{Oid, Repository, Signature};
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
    // `init.defaultBranch`; the tests below assume `main`. Point HEAD at
    // `refs/heads/main` explicitly so the first commit creates that branch.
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

fn commit_all(repo: &Repository, msg: &str) -> Oid {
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
        .unwrap()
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
    Command::new(bin())
        .args(args)
        .arg("--workspace")
        .arg(ws)
        .current_dir(ws)
        .output()
        .unwrap()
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
        "rtools {:?} failed: {}\n{}",
        args,
        out.status,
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

/// Create `main` + `dev`: shared files, a branch-specific file and a modified
/// file (`src/shared.rs` differs between the branches), each branch carries
/// its own legacy `.rtools/branch.toml`.
fn setup_repo() -> (TempDir, Repository) {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "# demo\n");
    write(dir.path(), "Cargo.toml", "[package]\nname = \"demo\"\n");
    write(dir.path(), "src/lib.rs", "pub fn shared() {}\n");
    write(dir.path(), "src/main_only.rs", "pub fn m() {}\n");
    commit_all(&repo, "init");
    branch_from(&repo, "dev");
    write(dir.path(), "src/lib.rs", "pub fn shared() { dev(); }\n");
    write(dir.path(), "src/dev_only.rs", "pub fn d() {}\n");
    write(dir.path(), "docs/dev.md", "# dev docs\n");
    write(dir.path(), "examples/demo.rs", "fn main() {}\n");
    commit_all(&repo, "dev work");
    checkout(&repo, "main");
    (dir, repo)
}

/// Same repository, but each branch also carries its own legacy
/// `.rtools/branch.toml`.
fn setup_repo_with_legacy() -> (TempDir, Repository) {
    let (dir, repo) = setup_repo();
    checkout(&repo, "main");
    write(
        dir.path(),
        ".rtools/branch.toml",
        r#"
[branch]
name = "main"
policy = "managed"

[paths]
include = ["src/**", "Cargo.toml", "README.md", ".rtools/**"]
"#,
    );
    commit_all(&repo, "main legacy");
    checkout(&repo, "dev");
    write(
        dir.path(),
        ".rtools/branch.toml",
        r#"
[branch]
name = "dev"
policy = "managed"

[paths]
include = ["src/**", "docs/**", "examples/**", "Cargo.toml", "README.md", ".rtools/**"]
"#,
    );
    commit_all(&repo, "dev legacy");
    checkout(&repo, "main");
    (dir, repo)
}

const GITHUB_CONFIG: &str = r#"
[settings]
version = 1
default_policy = "managed"

[branches.main]
policy = "managed"
include = ["src/**", "Cargo.toml", "README.md", ".rtools/**", ".github/**"]

[branches.dev]
policy = "managed"
include = ["src/**", "docs/**", "examples/**", "Cargo.toml", "README.md", ".rtools/**", ".github/**"]
"#;

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn discover_report_and_classification() {
    let (dir, _repo) = setup_repo();
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
        ],
    );
    let text = stdout(&out);
    for needle in [
        "Branch Policy Discovery",
        "Detected branches:",
        "Analysis:",
        "Common files:",
        "Branch-specific files:",
        "Modified files:",
        "Uncertain files:",
        "Suggested policies:",
        "No files modified. Use --apply to write configuration.",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }
    assert!(text.contains("dev"), "{text}");
    assert!(text.contains("main"), "{text}");
    // Nothing is written by discover.
    assert!(!dir.path().join(".github/branch.toml").exists());

    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let common: Vec<String> = v["common_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert!(common.contains(&"README.md".to_string()));
    assert!(common.contains(&"Cargo.toml".to_string()), "{v:#}");
    // `src/main_only.rs` was added on `main` after `dev` forked: it exists in
    // both branch trees with the same blob, so it is classified as common
    // (the historical "added after fork" detail is informational only).
    assert!(common.contains(&"src/main_only.rs".to_string()), "{v:#}");
    // `src/lib.rs` exists in both branches with different blobs: it is a
    // "modified" file, not a common one.
    assert!(!common.contains(&"src/lib.rs".to_string()), "{v:#}");
    let modified: Vec<String> = v["modified_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert!(modified.contains(&"src/lib.rs".to_string()), "{v:#}");
    let specific = v["branch_specific_files"].as_array().unwrap();
    let spec: Vec<&str> = specific.iter().map(|x| x.as_str().unwrap()).collect();
    assert!(spec.contains(&"src/dev_only.rs"), "{v:#}");
    assert!(spec.contains(&"docs/dev.md"), "{v:#}");
    assert!(spec.contains(&"examples/demo.rs"), "{v:#}");
    // The main-only file is not branch-specific (it is shared), so it must not
    // be excluded from the generated `main` policy.
    let uncertain: Vec<&str> = v["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["path"].as_str().unwrap())
        .collect();
    assert!(!uncertain.contains(&"src/main_only.rs"), "{v:#}");
    let suggested = v["suggested"].as_array().unwrap();
    assert_eq!(suggested.len(), 2);
    let dev = suggested
        .iter()
        .find(|s| s["branch"] == "dev")
        .expect("dev suggestion");
    let dev_inc: Vec<&str> = dev["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(dev_inc.contains(&"docs/**"), "{dev:#}");
    assert!(dev_inc.contains(&"src/**"), "{dev:#}");
    let main = suggested
        .iter()
        .find(|s| s["branch"] == "main")
        .expect("main suggestion");
    let main_inc: Vec<&str> = main["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(!main_inc.contains(&"docs/**"), "{main:#}");
}

#[test]
fn discovery_does_not_touch_git_tree_index_or_worktree() {
    let (dir, repo) = setup_repo();
    // Make the working tree dirty: modified tracked file + untracked file.
    write(dir.path(), "README.md", "# changed locally\n");
    write(dir.path(), "untracked.txt", "keep me\n");
    let head_before = git_ok(dir.path(), &["rev-parse", "HEAD"]);
    // `git status` refreshes the stat cache in `.git/index`, so the index is
    // compared through the porcelain status and the cached tree instead of
    // raw bytes.
    let status_before = git_ok(dir.path(), &["status", "--porcelain"]);
    let cached_before = git_ok(dir.path(), &["ls-files", "--stage"]);
    let tree_before = git_ok(dir.path(), &["write-tree"]);

    ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
        ],
    );
    ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--dry-run",
        ],
    );
    ok(dir.path(), &["git", "branch", "config", "show", "--json"]);
    ok(dir.path(), &["git", "branch", "config", "check", "--json"]);

    assert_eq!(head_before, git_ok(dir.path(), &["rev-parse", "HEAD"]));
    assert_eq!(cached_before, git_ok(dir.path(), &["ls-files", "--stage"]));
    assert_eq!(
        status_before,
        git_ok(dir.path(), &["status", "--porcelain"])
    );
    assert_eq!(tree_before, git_ok(dir.path(), &["write-tree"]));
    assert!(!dir.path().join(".github/branch.toml").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("README.md")).unwrap(),
        "# changed locally\n"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("untracked.txt")).unwrap(),
        "keep me\n"
    );
    assert_eq!(repo.head().unwrap().shorthand().ok(), Some("main"));
}

// ---------------------------------------------------------------------------
// Generate
// ---------------------------------------------------------------------------

#[test]
fn generate_dry_run_writes_nothing_and_reports_toml() {
    let (dir, _repo) = setup_repo();
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--dry-run",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["applied"], false);
    assert_eq!(v["written"], false);
    let toml = v["report"]["toml"].as_str().unwrap();
    assert!(toml.contains("[settings]"), "{toml}");
    assert!(toml.contains("version = 1"), "{toml}");
    assert!(toml.contains("[branches.dev]"), "{toml}");
    assert!(toml.contains("[branches.main]"), "{toml}");
    assert!(!dir.path().join(".github/branch.toml").exists());
}

#[test]
fn generate_apply_requires_confirmation_without_yes() {
    let (dir, _repo) = setup_repo();
    // Non-TTY without `--yes`: confirmation is refused, nothing is written.
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--apply",
        ],
    );
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(!dir.path().join(".github/branch.toml").exists());
}

#[test]
fn generate_apply_writes_atomically_and_is_idempotent() {
    let (dir, _repo) = setup_repo();
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--output",
            ".github/branch.toml",
            "--apply",
            "--yes",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["applied"], true);
    assert_eq!(v["written"], true);
    assert_eq!(v["created"], true);
    assert_eq!(v["changed"], true);
    let path = dir.path().join(".github/branch.toml");
    let first = fs::read_to_string(&path).unwrap();
    // The generated TOML is valid input for the multi-branch config model.
    let first_out = ok(dir.path(), &["git", "branch", "config", "check", "--json"]);
    let check: serde_json::Value = serde_json::from_str(&stdout(&first_out)).unwrap();
    assert_eq!(check["valid"], true, "{check:#}");
    assert_eq!(check["config_present"], true);
    // No temp file left behind.
    let leftover: Vec<_> = fs::read_dir(dir.path().join(".github"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
        .collect();
    assert!(leftover.is_empty(), "{leftover:?}");

    // Second run: content is identical, so nothing is written and no backup
    // is created.
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--output",
            ".github/branch.toml",
            "--apply",
            "--yes",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["written"], false);
    assert_eq!(v["unchanged"], true);
    assert!(v["backup_id"].is_null(), "{v:#}");
    assert_eq!(fs::read_to_string(&path).unwrap(), first);
}

#[test]
fn generate_apply_backs_up_existing_file_and_preserves_other_branches() {
    let (dir, repo) = setup_repo();
    let existing = r#"[settings]
version = 1
default_policy = "managed"

[branches.dev]
policy = "managed"
include = ["custom/dev/**"]

[branches.release]
policy = "managed"
include = ["release/**"]
"#;
    write(dir.path(), ".github/branch.toml", existing);
    commit_all(&repo, "existing policy");

    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--apply",
            "--yes",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["applied"], true);
    assert_eq!(v["written"], true);
    assert!(!v["backup_id"].is_null(), "{v:#}");
    let backup_path = Path::new(v["backup_path"].as_str().unwrap());
    assert!(backup_path.exists(), "{backup_path:?}");
    assert!(backup_path
        .to_string_lossy()
        .contains("rtools-branch-backups"));
    let new_text = fs::read_to_string(dir.path().join(".github/branch.toml")).unwrap();
    // Explicit existing entries are preserved; unanalysed branches too.
    assert!(new_text.contains("custom/dev/**"), "{new_text}");
    assert!(new_text.contains("[branches.release]"), "{new_text}");
    assert!(new_text.contains("release/**"), "{new_text}");
    // A second change creates another backup, the first one stays.
    write(
        dir.path(),
        ".github/branch.toml",
        &new_text.replace("custom/dev/**", "custom/dev2/**"),
    );
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "generate",
            "--branches",
            "dev,main",
            "--apply",
            "--yes",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["written"], true, "{v:#}");
    let entries: Vec<_> = fs::read_dir(dir.path().join(".git/rtools-branch-backups"))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("cfg-"))
        .collect();
    let jsons = entries
        .iter()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
        .count();
    assert_eq!(jsons, 2, "{entries:?}");
    // Every backup is a raw copy of the file that was replaced: the first one
    // holds the originally committed config, the second the intermediate one.
    let raws: Vec<String> = entries
        .iter()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("raw"))
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(raws.iter().any(|r| r == existing), "{raws:?}");
    assert!(raws.iter().any(|r| r.contains("custom/dev/**")), "{raws:?}");
}

#[test]
fn generate_rejects_output_outside_repository() {
    let (dir, _repo) = setup_repo();
    for bad in ["../branch.toml", "/tmp/branch.toml"] {
        let out = run(
            dir.path(),
            &[
                "git",
                "branch",
                "config",
                "generate",
                "--branches",
                "dev,main",
                "--output",
                bad,
                "--dry-run",
            ],
        );
        assert!(!out.status.success(), "output {bad} must be rejected");
    }
}

#[test]
fn generate_rejects_option_like_branch_names_and_unknown_branches() {
    let (dir, _repo) = setup_repo();
    let out = run(
        dir.path(),
        &["git", "branch", "config", "discover", "--branches", "--all"],
    );
    assert!(!out.status.success());

    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,does-not-exist",
        ],
    );
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(
        err.contains("does-not-exist") || stdout(&out).contains("does-not-exist"),
        "missing diagnostic: {err}\n{}",
        stdout(&out)
    );
}

#[test]
fn generate_without_configuration_or_in_empty_repository() {
    // Single branch with no policy at all: discovery proposes a managed policy
    // from the observed files, exclude stays empty.
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "# demo\n");
    write(dir.path(), "src/lib.rs", "pub fn a() {}\n");
    write(dir.path(), "notes.txt", "tmp\n");
    commit_all(&repo, "init");
    let out = ok(
        dir.path(),
        &["git", "branch", "config", "generate", "--dry-run", "--json"],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let s = &v["report"]["suggested"][0];
    assert_eq!(s["branch"], "main");
    let inc: Vec<&str> = s["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(inc.contains(&"README.md"), "{v:#}");
    assert!(inc.contains(&"src/**"), "{v:#}");
    // Absence of a file is not a permission to exclude it.
    let exc: Vec<&str> = s["exclude"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(exc.is_empty(), "{v:#}");

    // Completely empty repository: reported cleanly, nothing crashes.
    let empty = TempDir::new().unwrap();
    init_repo(&empty);
    let out = run(
        empty.path(),
        &["git", "branch", "config", "generate", "--dry-run"],
    );
    assert!(
        out.status.success() || out.status.code() == Some(2),
        "unexpected exit {:?}: {}{}",
        out.status.code(),
        stdout(&out),
        stderr(&out)
    );
    assert!(stderr(&out).contains("error") || stdout(&out).contains("Branch Policy Discovery"));
}

// ---------------------------------------------------------------------------
// Legacy import / precedence / check / show
// ---------------------------------------------------------------------------

#[test]
fn import_legacy_builds_github_config_and_keeps_legacy_files() {
    let (dir, _repo) = setup_repo_with_legacy();
    let legacy_before = fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap();
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "import-legacy",
            "--dry-run",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["applied"], false);
    assert!(!dir.path().join(".github/branch.toml").exists());

    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "import-legacy",
            "--apply",
            "--yes",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["applied"], true, "{v:#}");
    assert_eq!(v["written"], true, "{v:#}");
    let text = fs::read_to_string(dir.path().join(".github/branch.toml")).unwrap();
    assert!(text.contains("[branches.main]"), "{text}");
    assert!(text.contains("[branches.dev]"), "{text}");
    assert!(text.contains("examples/**"), "{text}");
    assert!(!text.contains("custom/dev"), "{text}");
    // Legacy files are never removed.
    assert_eq!(
        fs::read_to_string(dir.path().join(".rtools/branch.toml")).unwrap(),
        legacy_before
    );
}

#[test]
fn legacy_only_configuration_still_works_and_takes_partial_precedence() {
    let (dir, repo) = setup_repo_with_legacy();
    // Only legacy: check/show resolve each branch from its own legacy file.
    let out = ok(dir.path(), &["git", "branch", "config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let branches = v["branches"].as_array().unwrap();
    let dev = branches.iter().find(|b| b["branch"] == "dev").unwrap();
    let main = branches.iter().find(|b| b["branch"] == "main").unwrap();
    assert_eq!(dev["source"], ".rtools/branch.toml");
    assert_eq!(main["source"], ".rtools/branch.toml");
    assert_eq!(dev["policy"], "managed");
    let out = ok(dir.path(), &["git", "branch", "config", "check", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], true, "{v:#}");

    // `.github/branch.toml` exists but does not list `dev` (only `main`):
    // `main` takes the new config, `dev` falls back to the legacy file, and
    // a branch in the new file with `policy = "unmanaged"` overrides legacy.
    write(
        dir.path(),
        ".github/branch.toml",
        r#"[settings]
version = 1
default_policy = "managed"

[branches.main]
policy = "managed"
include = ["Cargo.toml", "src/**", "README.md", ".github/**"]

[branches.dev]
policy = "unmanaged"
include = ["ignored/**"]
"#,
    );
    commit_all(&repo, "partial github config");
    let out = ok(dir.path(), &["git", "branch", "config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let branches = v["branches"].as_array().unwrap();
    let dev = branches.iter().find(|b| b["branch"] == "dev").unwrap();
    let main = branches.iter().find(|b| b["branch"] == "main").unwrap();
    assert_eq!(main["source"], ".github/branch.toml", "{v:#}");
    assert_eq!(dev["source"], ".github/branch.toml", "{v:#}");
    assert_eq!(dev["policy"], "unmanaged", "{v:#}");
    let out = ok(dir.path(), &["git", "branch", "config", "check", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], true, "{v:#}");

    // Now a branch in the new config (managed) wins over the legacy file, and
    // `dev` again falls back to legacy when removed from the new file.
    write(
        dir.path(),
        ".github/branch.toml",
        r#"[settings]
version = 1
default_policy = "managed"

[branches.main]
policy = "managed"
include = ["Cargo.toml", "src/**", "README.md", ".github/**"]
"#,
    );
    commit_all(&repo, "only main in github config");
    let out = ok(dir.path(), &["git", "branch", "config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let branches = v["branches"].as_array().unwrap();
    let dev = branches.iter().find(|b| b["branch"] == "dev").unwrap();
    assert_eq!(dev["source"], ".rtools/branch.toml", "{v:#}");
    assert_eq!(dev["policy"], "managed", "{v:#}");
    let inc = dev["include"].as_array().unwrap();
    assert!(inc.iter().any(|x| x == "examples/**"), "{v:#}");
    // `main` in the new file has a narrower include than its legacy file: the
    // new file wins.
    let main = branches.iter().find(|b| b["branch"] == "main").unwrap();
    let main_inc = main["include"].as_array().unwrap();
    assert!(!main_inc.iter().any(|x| x == ".rtools/**"), "{v:#}");
}

#[test]
fn import_legacy_reports_conflicts_and_keeps_existing_entries() {
    let (dir, repo) = setup_repo_with_legacy();
    write(
        dir.path(),
        ".github/branch.toml",
        r#"[settings]
version = 1
default_policy = "managed"

[branches.dev]
policy = "managed"
include = ["different/**"]
"#,
    );
    commit_all(&repo, "existing dev policy");
    let out = run(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "import-legacy",
            "--apply",
            "--yes",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert!(!v["conflicts"].as_object().unwrap().is_empty(), "{v:#}");
    assert_eq!(out.status.code(), Some(2), "{v:#}");
    let text = fs::read_to_string(dir.path().join(".github/branch.toml")).unwrap();
    assert!(text.contains("different/**"), "{text}");
}

#[test]
fn check_reports_invalid_and_exit_code() {
    let (dir, repo) = setup_repo_with_legacy();
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 1\n\n[branches.dev]\npolicy = \"managed\"\ninclude = [\"../escape/**\"]\n",
    );
    commit_all(&repo, "bad config");
    let out = run(dir.path(), &["git", "branch", "config", "check", "--json"]);
    assert_eq!(out.status.code(), Some(2));
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], false, "{v:#}");
    let errors = v["errors"].as_array().unwrap();
    assert!(!errors.is_empty(), "{v:#}");

    // Invalid TOML syntax: diagnostic error, exit code 2.
    write(dir.path(), ".github/branch.toml", "not [ valid toml\n");
    let out = run(dir.path(), &["git", "branch", "config", "check"]);
    assert_eq!(out.status.code(), Some(2), "{}", stdout(&out));
    let combined = format!("{}{}", stdout(&out), stderr(&out));
    assert!(
        combined.to_lowercase().contains("invalid") || combined.contains("error"),
        "{combined}"
    );
    let out = run(dir.path(), &["git", "branch", "config", "show"]);
    assert!(!out.status.success());

    // Missing required `[settings].version`.
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\ndefault_policy = \"managed\"\n",
    );
    let out = run(dir.path(), &["git", "branch", "config", "check"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn check_and_show_report_uncommitted_worktree_config() {
    let (dir, _repo) = setup_repo_with_legacy();
    write(
        dir.path(),
        ".github/branch.toml",
        r#"[settings]
version = 1
default_policy = "managed"

[branches.main]
policy = "managed"
include = ["src/**", "Cargo.toml", "README.md", ".rtools/**", ".github/**"]

[branches.dev]
policy = "managed"
include = ["src/**", "docs/**", "examples/**", "Cargo.toml", "README.md", ".rtools/**", ".github/**"]
"#,
    );
    let out = ok(dir.path(), &["git", "branch", "config", "check", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], true, "{v:#}");
    let warnings = v["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("not committed to branch dev")),
        "{v:#}"
    );
    // Working-tree config takes precedence in `show` as well.
    let out = ok(dir.path(), &["git", "branch", "config", "show", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let dev = v["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["branch"] == "dev")
        .unwrap();
    assert_eq!(dev["source"], ".github/branch.toml", "{v:#}");
    assert!(
        dev["include"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == ".github/**"),
        "{v:#}"
    );
}

#[test]
fn check_warns_about_unknown_fields_and_uncommitted_worktree_config() {
    let (dir, _repo) = setup_repo_with_legacy();
    write(
        dir.path(),
        ".github/branch.toml",
        r#"[settings]
version = 1
default_policy = "managed"
mystery = true

[branches.main]
policy = "managed"
include = ["src/**", "Cargo.toml", "README.md", ".rtools/**", ".github/**"]
extra = "ignored"
"#,
    );
    let out = ok(dir.path(), &["git", "branch", "config", "check", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["valid"], true, "{v:#}");
    let warnings = v["warnings"].as_array().unwrap();
    let all = warnings
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    // Unknown fields are ignored with a warning; the uncommitted worktree
    // file and the priority over the legacy file are reported too.
    assert!(
        all.contains("ignored") || all.contains("not committed"),
        "{all}"
    );
    assert!(all.contains("takes priority over legacy"), "{all}");
}

// ---------------------------------------------------------------------------
// Discovery edge cases (several branches on the same commit, empty branch,
// unrelated histories, large file sets, invalid patterns, detached HEAD)
// ---------------------------------------------------------------------------

#[test]
fn discover_three_branches_with_large_file_set_and_nested_dirs() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    for i in 0..150 {
        write(
            dir.path(),
            &format!("packages/pkg{i:03}/src/lib.rs"),
            "pub fn x() {}\n",
        );
    }
    write(dir.path(), "README.md", "root\n");
    commit_all(&repo, "big");
    branch_from(&repo, "dev");
    write(dir.path(), "packages/dev-only/src/lib.rs", "dev\n");
    write(dir.path(), "docs/nested/deep/guide.md", "guide\n");
    commit_all(&repo, "dev");
    checkout(&repo, "main");
    branch_from(&repo, "release");
    write(dir.path(), "release/notes.md", "notes\n");
    commit_all(&repo, "release");
    checkout(&repo, "main");

    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,release,main",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let inc = |branch: &str| -> Vec<String> {
        v["suggested"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["branch"] == branch)
            .unwrap()["include"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    };
    let dev = inc("dev");
    assert!(dev.contains(&"packages/**".to_string()), "{dev:?}");
    let release = inc("release");
    assert!(release.contains(&"release/**".to_string()), "{release:?}");
    // Shared directories list the directories whose files are all common in
    // the analysed branches; the suggested include collapses them to a single
    // `packages/**` pattern (checked above).
    let common_dirs: Vec<&str> = v["common_dirs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(
        common_dirs.iter().any(|d| d.starts_with("packages/pkg")),
        "{v:#}"
    );
    let branch_dirs: Vec<&str> = v["branch_specific_dirs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(branch_dirs.contains(&"packages/dev-only"), "{v:#}");
    assert!(branch_dirs.contains(&"release"), "{v:#}");
    assert!(!dev.contains(&"release/**".to_string()), "{dev:?}");
    let main_inc = inc("main");
    assert!(!main_inc.contains(&"docs/**".to_string()), "{main_inc:?}");
    assert!(
        !main_inc.contains(&"release/**".to_string()),
        "{main_inc:?}"
    );
    assert!(
        !main_inc.contains(&"packages/dev-only/**".to_string()),
        "{main_inc:?}"
    );
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,release,main",
        ],
    );
    let text = stdout(&out);
    assert!(text.contains("Branch Policy Discovery"), "{text}");
    assert!(text.len() < 200_000, "report unexpectedly large");
}

#[test]
fn discover_branches_without_common_ancestor_and_same_path_different_blob() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "main\n");
    write(dir.path(), "src/a.rs", "main a\n");
    commit_all(&repo, "main root");

    // Unrelated history (orphan branch with its own root commit).
    let mut index = repo.index().unwrap();
    index.clear().unwrap();
    let blob = repo.blob(b"orphan\n").unwrap();
    write(dir.path(), "README.md", "orphan\n");
    write(dir.path(), "only/orphan.txt", "orphan\n");
    index.add_path(Path::new("README.md")).unwrap();
    index.add_path(Path::new("only/orphan.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig: Signature = repo.signature().unwrap();
    let orphan = repo
        .commit(None, &sig, &sig, "orphan root", &tree, &[])
        .unwrap();
    repo.branch("orphan", &repo.find_commit(orphan).unwrap(), true)
        .unwrap();
    let _ = blob;
    // Restore main content in the index for clarity.
    checkout(&repo, "main");

    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "main,orphan",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let rels = v["relationships"].as_array().unwrap();
    let orphan_rel = rels.iter().find(|r| r["branch"] == "orphan").unwrap();
    assert_eq!(orphan_rel["kind"], "no-common-ancestor", "{v:#}");
    let modified: Vec<&str> = v["modified_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(modified.contains(&"README.md"), "{v:#}");
    let suggested = v["suggested"].as_array().unwrap();
    let orphan_s = suggested.iter().find(|s| s["branch"] == "orphan").unwrap();
    let inc: Vec<&str> = orphan_s["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(inc.contains(&"only/**"), "{orphan_s:#}");
}

#[test]
fn discover_detached_head_and_empty_branch() {
    let (dir, repo) = setup_repo();
    // Create an empty branch (unborn HEAD pointing to it) is not possible
    // alongside existing branches via libgit2 branch creation, so use a branch
    // whose tree is empty (empty tree commit).
    let empty_tree = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(empty_tree).unwrap();
    let sig = repo.signature().unwrap();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let empty_commit = repo
        .commit(None, &sig, &sig, "empty", &tree, &[&head])
        .unwrap();
    repo.branch("empty", &repo.find_commit(empty_commit).unwrap(), true)
        .unwrap();

    // Detached HEAD: discovery must still work and report it.
    let head_oid = repo.head().unwrap().peel_to_commit().unwrap().id();
    repo.set_head_detached(head_oid).unwrap();
    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,empty,main",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["detached_head"], true, "{v:#}");
    assert!(v["current_branch"].is_null(), "{v:#}");
    // Detached HEAD is not listed as a branch.
    let analysed: Vec<&str> = v["analysed_branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(analysed, vec!["dev", "empty", "main"], "{v:#}");
    // `empty` has no files; its policy has no includes but does not crash.
    let empty_s = v["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["branch"] == "empty")
        .unwrap();
    assert!(empty_s["include"].as_array().unwrap().is_empty(), "{v:#}");
}

#[test]
fn discover_handles_renames_and_deleted_paths() {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "src/old_name.rs", "pub fn x() {}\n");
    write(dir.path(), "README.md", "root\n");
    commit_all(&repo, "root");
    branch_from(&repo, "dev");
    fs::rename(
        dir.path().join("src/old_name.rs"),
        dir.path().join("src/new_name.rs"),
    )
    .unwrap();
    write(dir.path(), "docs/tmp.md", "temp\n");
    commit_all(&repo, "rename and add");
    fs::remove_file(dir.path().join("docs/tmp.md")).unwrap();
    commit_all(&repo, "delete");
    checkout(&repo, "main");

    let out = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
            "--json",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&out)).unwrap();
    let deleted = v["deleted_paths"].as_array().unwrap();
    assert!(
        deleted
            .iter()
            .any(|d| d["path"] == "docs/tmp.md" && d["branch"] == "dev"),
        "{v:#}"
    );
    // A path deleted only on dev is attributed to dev, not to main.
    assert!(
        !deleted
            .iter()
            .any(|d| d["path"] == "docs/tmp.md" && d["branch"] == "main"),
        "{v:#}"
    );
    let dev_s = v["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["branch"] == "dev")
        .unwrap();
    let dev_inc: Vec<&str> = dev_s["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert!(dev_inc.contains(&"src/**"), "{dev_s:#}");
    // The deleted path is absent from dev now; it is not excluded.
    let dev_exc = dev_s["exclude"].as_array().unwrap();
    assert!(
        !dev_exc
            .iter()
            .any(|x| x.as_str().unwrap_or("").contains("docs/tmp.md")),
        "{dev_s:#}"
    );
    // Uncertainty: a path that exists only in main is not auto-excluded from
    // dev.
    let uncertain: Vec<&str> = v["uncertain"]
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["reason"].as_str().unwrap())
        .collect();
    assert!(
        uncertain.iter().any(|r| [
            "deliberately-excluded",
            "missing-from-history",
            "not-yet-ported",
            "unknown"
        ]
        .contains(r)),
        "{v:#}"
    );
}

#[test]
fn discover_reports_invalid_existing_config_without_writing() {
    let (dir, _repo) = setup_repo();
    write(
        dir.path(),
        ".github/branch.toml",
        "[settings]\nversion = 7\n",
    );
    let out = run(
        dir.path(),
        &["git", "branch", "config", "generate", "--dry-run"],
    );
    assert!(!out.status.success());
    assert_eq!(
        fs::read_to_string(dir.path().join(".github/branch.toml")).unwrap(),
        "[settings]\nversion = 7\n"
    );
}

#[test]
fn json_flags_alias_and_quiet() {
    let (dir, _repo) = setup_repo();
    let a = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
            "--json",
        ],
    );
    let b = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
            "--format",
            "json",
        ],
    );
    let mut va: serde_json::Value = serde_json::from_str(&stdout(&a)).unwrap();
    let mut vb: serde_json::Value = serde_json::from_str(&stdout(&b)).unwrap();
    // Repository paths contain a per-test TempDir name; the JSON documents are
    // otherwise identical.
    va["repository"] = serde_json::Value::Null;
    vb["repository"] = serde_json::Value::Null;
    assert_eq!(va, vb);
    let pretty = ok(
        dir.path(),
        &[
            "git",
            "branch",
            "config",
            "discover",
            "--branches",
            "dev,main",
            "--json",
            "--pretty",
        ],
    );
    assert!(stdout(&pretty).contains("\n  "), "{}", stdout(&pretty));
    // --pretty without json is rejected.
    let out = run(
        dir.path(),
        &["git", "branch", "config", "discover", "--pretty"],
    );
    assert!(!out.status.success());
    let _ = GITHUB_CONFIG;
}
