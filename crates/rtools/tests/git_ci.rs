//! Integration tests for the local CI engine: `rtools git ci` (list / run /
//! plan / history / report / init), `.github/ci.toml`, trust of untrusted
//! configurations, history under `.rtools/ci/runs/` and the optional local
//! CI integration of `rtools git merge` (`--ci`, `--ci-on-fail`, `--abort`).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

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

fn commit_all(repo: &Repository, msg: &str) -> git2::Oid {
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
    let mut cmd = Command::new(bin());
    cmd.args(args);
    if !args
        .iter()
        .any(|a| *a == "--workspace" || *a == "--help" || *a == "-h")
    {
        cmd.arg("--workspace").arg(ws);
    }
    cmd.current_dir(ws);
    cmd.env("RTOOLS_UPDATE_SNAPSHOTS", "0");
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

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn json(out: &Output) -> serde_json::Value {
    serde_json::from_str(&stdout(out))
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\n{}", stdout(out)))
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

/// CI configuration where every built-in stage is disabled and only the
/// listed custom stages (each with a cheap shell command) are enabled.
fn custom_ci(stages: &str, fail_fast: bool, offline: bool) -> String {
    custom_ci_with_timeout(stages, fail_fast, offline, None)
}

fn custom_ci_with_timeout(
    stages: &str,
    fail_fast: bool,
    offline: bool,
    stage_timeout_seconds: Option<u64>,
) -> String {
    let timeout_line = stage_timeout_seconds
        .map(|t| format!("stage_timeout_seconds = {t}\n"))
        .unwrap_or_default();
    format!(
        r#"[ci]
version = 1
fail_fast = {fail_fast}
{timeout_line}
[ci.environment]
offline = {offline}

[stages.format]
enabled = false
[stages.check]
enabled = false
[stages.clippy]
enabled = false
[stages.test]
enabled = false
[stages.docs]
enabled = false
[stages.security]
enabled = false

{stages}
"#
    )
}

/// Repository with one committed initial commit (no `.github/ci.toml` yet).
fn basic_repo() -> (TempDir, Repository) {
    let dir = TempDir::new().unwrap();
    let repo = init_repo(&dir);
    write(dir.path(), "README.md", "hello\n");
    commit_all(&repo, "init");
    (dir, repo)
}

/// Repository whose committed `.github/ci.toml` defines three custom stages
/// (`alpha`, `beta`, `gamma` where `gamma` depends on `alpha`) and disables
/// all built-in stages.
fn ci_repo(stages: &str) -> (TempDir, Repository) {
    let (dir, repo) = basic_repo();
    write(
        dir.path(),
        ".github/ci.toml",
        &custom_ci(stages, false, false),
    );
    commit_all(&repo, "ci config");
    (dir, repo)
}

fn head_oid(repo: &Repository) -> git2::Oid {
    repo.head().unwrap().target().unwrap()
}

fn runs_count(ws: &Path) -> usize {
    let dir = ws.join(".rtools/ci/runs");
    fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).count())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

#[test]
fn ci_list_builtin_defaults_without_config() {
    let (dir, _repo) = basic_repo();
    let ws = dir.path();
    let out = ok(ws, &["git", "ci", "list"]);
    let text = stdout(&out);
    assert!(text.contains("built-in defaults"), "{text}");
    for stage in ["format", "check", "clippy", "test", "docs", "security"] {
        assert!(text.contains(stage), "stage {stage} missing:\n{text}");
    }
    assert!(text.contains("cargo fmt --all -- --check"), "{text}");
    assert!(
        text.contains("cargo clippy --workspace --all-targets -- -D warnings"),
        "{text}"
    );
    assert!(text.contains("(after: check)"), "{text}");
    assert!(text.contains("[off] security"), "{text}");
    assert!(text.contains("trust: no-config"), "{text}");
    assert!(!text.contains("custom"), "{text}");

    let j = json(&ok(ws, &["git", "ci", "list", "--json"]));
    assert_eq!(j["config_present"], false);
    assert_eq!(j["config_valid"], true);
    let stages = j["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 6);
    assert_eq!(stages[0]["name"], "format");
    assert_eq!(stages[2]["name"], "clippy");
    assert_eq!(stages[2]["depends_on"][0], "check");
    assert_eq!(stages[5]["name"], "security");
    assert_eq!(stages[5]["enabled"], false);
    // The JSON report carries the trust state (read-only, no consent needed).
    assert_eq!(j["trust"]["state"], "no-config");
    assert_eq!(j["trust"]["fingerprint"], serde_json::Value::Null);
    assert_eq!(j["trust"]["branch"], "main");
}

#[test]
fn ci_list_overrides_disabled_and_unknown_field_warning() {
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        r#"[ci]
version = 1
fail_fast = true
future_setting = 1

[stages.format]
enabled = false

[stages.test]
command = "echo tests-ok"

[stages.custom]
command = "echo custom"
bogus = "x"
"#,
    );
    commit_all(&repo, "config");
    let out = ok(ws, &["git", "ci", "list"]);
    let text = stdout(&out);
    assert!(text.contains("[off] format"), "{text}");
    assert!(text.contains("echo tests-ok"), "{text}");
    assert!(text.contains("[on ] custom"), "{text}");
    assert!(text.contains("(custom)"), "{text}");
    assert!(text.contains("fail_fast = true"), "{text}");
    assert!(text.contains("trust: trusted"), "{text}");
    assert!(
        text.contains("warning: unknown field [ci].future_setting"),
        "{text}"
    );
    assert!(
        text.contains("warning: unknown field [stages.custom].bogus"),
        "{text}"
    );

    let j = json(&ok(ws, &["git", "ci", "list", "--format", "json"]));
    assert_eq!(j["config_present"], true);
    assert_eq!(j["config_valid"], true);
    assert_eq!(j["fail_fast"], true);
    let warnings: Vec<&str> = j["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains("future_setting")),
        "{warnings:?}"
    );
    assert!(warnings.iter().any(|w| w.contains("bogus")), "{warnings:?}");
    let stages = j["stages"].as_array().unwrap();
    let custom = stages.iter().find(|s| s["name"] == "custom").unwrap();
    assert_eq!(custom["custom"], true);
    assert_eq!(custom["enabled"], true);
    let format = stages.iter().find(|s| s["name"] == "format").unwrap();
    assert_eq!(format["enabled"], false);
}

// ---------------------------------------------------------------------------
// plan
// ---------------------------------------------------------------------------

#[test]
fn ci_plan_adds_transitive_dependencies_and_levels() {
    let (dir, _repo) = basic_repo();
    let ws = dir.path();
    // No `.github/ci.toml`: built-in defaults are used.
    let out = ok(ws, &["git", "ci", "plan", "clippy"]);
    let text = stdout(&out);
    assert!(text.contains("trust: no-config"), "{text}");
    assert!(text.contains("order: check -> clippy"), "{text}");
    assert!(text.contains("1. check"), "{text}");
    assert!(text.contains("2. clippy"), "{text}");
    assert!(text.contains("check      run"), "{text}");
    assert!(text.contains("clippy     run"), "{text}");
    assert!(text.contains("format     not selected"), "{text}");

    let j = json(&ok(ws, &["git", "ci", "plan", "clippy", "--json"]));
    assert_eq!(j["config_present"], false);
    assert_eq!(j["config_valid"], true);
    assert_eq!(j["dry_run"], true);
    assert_eq!(j["order"], serde_json::json!(["check", "clippy"]));
    assert_eq!(j["levels"], serde_json::json!([["check"], ["clippy"]]));
    let stages = j["stages"].as_array().unwrap();
    let check = stages.iter().find(|s| s["name"] == "check").unwrap();
    assert_eq!(check["state"], "run");
    let format = stages.iter().find(|s| s["name"] == "format").unwrap();
    assert_eq!(format["state"], "not-selected");
    // Planning is read-only: no history directory is created.
    assert!(!ws.join(".rtools").exists());
}

#[test]
fn ci_plan_blocked_by_disabled_dependency() {
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        r#"[ci]
version = 1

[stages.check]
enabled = false
"#,
    );
    commit_all(&repo, "config");
    let out = ok(ws, &["git", "ci", "plan", "clippy"]);
    let text = stdout(&out);
    assert!(text.contains("clippy     blocked"), "{text}");
    assert!(text.contains("check      disabled"), "{text}");

    let j = json(&ok(ws, &["git", "ci", "plan", "clippy", "--json"]));
    let stages = j["stages"].as_array().unwrap();
    let clippy = stages.iter().find(|s| s["name"] == "clippy").unwrap();
    assert_eq!(clippy["state"], "blocked-by-disabled-dependency");
    let check = stages.iter().find(|s| s["name"] == "check").unwrap();
    assert_eq!(check["state"], "disabled");
    assert!(j["order"].as_array().unwrap().is_empty());
}

#[test]
fn ci_plan_unknown_stage_is_usage_error() {
    let (dir, _repo) = basic_repo();
    let out = run(dir.path(), &["git", "ci", "plan", "nope"]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    assert!(stderr(&out).contains("nope"), "{}", stderr(&out));
    assert!(!dir.path().join(".rtools").exists());
}

// ---------------------------------------------------------------------------
// run: selection, env, logs, history, reports
// ---------------------------------------------------------------------------

#[test]
fn ci_run_single_and_multiple_stages_with_logs_and_history() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo alpha-out; echo alpha-err >&2"

[stages.beta]
command = "echo beta-out"

[stages.gamma]
command = "echo gamma-out"
depends_on = ["alpha"]
"#,
    );
    let ws = dir.path();

    // Single stage.
    let out = ok(ws, &["git", "ci", "run", "alpha"]);
    let text = stdout(&out);
    assert!(text.contains("passed"), "{text}");
    assert!(text.contains("alpha      passed"), "{text}");
    assert!(text.contains("beta       skipped"), "{text}");
    assert!(text.contains("(not selected for this run)"), "{text}");
    assert!(text.contains("gamma      skipped"), "{text}");
    assert!(text.contains("1 passed"), "{text}");
    assert_eq!(runs_count(ws), 1);

    let j = json(&ok(ws, &["git", "ci", "run", "alpha", "--json"]));
    assert_eq!(j["status"], "passed");
    assert_eq!(j["exit_code"], 0);
    assert_eq!(j["selected"], serde_json::json!(["alpha"]));
    let stages = j["stages"].as_array().unwrap();
    let alpha = stages.iter().find(|s| s["name"] == "alpha").unwrap();
    assert_eq!(alpha["status"], "passed");
    assert_eq!(alpha["exit_code"], 0);
    assert!(alpha["stdout"].as_str().unwrap().contains("alpha-out"));
    assert!(alpha["stderr"].as_str().unwrap().contains("alpha-err"));
    let log_rel = alpha["log_path"].as_str().unwrap();
    assert!(log_rel.starts_with(".rtools/ci/runs/"), "{log_rel}");
    let log_text = fs::read_to_string(ws.join(log_rel)).unwrap();
    assert!(log_text.contains("stage: alpha"), "{log_text}");
    assert!(log_text.contains("status: passed"), "{log_text}");
    assert!(log_text.contains("alpha-out"), "{log_text}");
    assert!(log_text.contains("alpha-err"), "{log_text}");
    let run_id = j["run_id"].as_str().unwrap();
    assert!(ws
        .join(".rtools/ci/runs")
        .join(run_id)
        .join("run.json")
        .is_file());
    assert_eq!(runs_count(ws), 2);

    // Multiple stages given comma-separated; dependencies are added.
    let out = ok(ws, &["git", "ci", "run", "gamma,beta"]);
    let j = json(&ok(ws, &["git", "ci", "run", "gamma,beta", "--json"]));
    assert_eq!(j["status"], "passed");
    assert_eq!(j["selected"], serde_json::json!(["alpha", "beta", "gamma"]));
    assert_eq!(j["summary"]["passed"], 3);
    assert_eq!(j["summary"]["failed"], 0);
    let _ = out;

    // `--stage` / `--stages` selectors are equivalent.
    let j = json(&ok(ws, &["git", "ci", "run", "--stage", "beta", "--json"]));
    assert_eq!(j["selected"], serde_json::json!(["beta"]));
    let j = json(&ok(
        ws,
        &["git", "ci", "run", "--stages", "alpha,beta", "--json"],
    ));
    assert_eq!(j["selected"], serde_json::json!(["alpha", "beta"]));

    // Unknown stage → exit 2, nothing recorded.
    let before = runs_count(ws);
    let out = run(ws, &["git", "ci", "run", "nope"]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("nope"), "{}", stderr(&out));
    assert_eq!(runs_count(ws), before);
}

#[test]
fn ci_run_stage_environment_and_offline_mode() {
    let (dir, _repo) = ci_repo(
        r#"[stages.envdump]
command = "printf '%s|%s|%s|%s' \"$RTOOLS_CI\" \"$RTOOLS_CI_STAGE\" \"$RTOOLS_CI_RUN_ID\" \"${CARGO_NET_OFFLINE:-unset}\""
"#,
    );
    let ws = dir.path();
    let j = json(&ok(ws, &["git", "ci", "run", "envdump", "--json"]));
    let run_id = j["run_id"].as_str().unwrap();
    let stages = j["stages"].as_array().unwrap();
    let st = stages.iter().find(|s| s["name"] == "envdump").unwrap();
    assert_eq!(st["status"], "passed", "{st}");
    assert_eq!(
        st["stdout"],
        format!("1|envdump|{run_id}|unset"),
        "{}",
        st["stdout"]
    );

    // `--offline` sets CARGO_NET_OFFLINE=true.
    let j = json(&ok(
        ws,
        &["git", "ci", "run", "envdump", "--offline", "--json"],
    ));
    assert_eq!(j["offline"], true);
    let st = j["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "envdump")
        .unwrap();
    assert!(st["stdout"].as_str().unwrap().ends_with("|true"), "{st}");
}

#[test]
fn ci_run_offline_from_config_and_bare_ci_flags() {
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        &custom_ci(
            r#"[stages.envdump]
command = "printf '%s' \"${CARGO_NET_OFFLINE:-unset}\""
"#,
            false,
            true,
        ),
    );
    commit_all(&repo, "config");

    // offline = true in [ci.environment].
    let j = json(&ok(ws, &["git", "ci", "run", "--json"]));
    assert_eq!(j["offline"], true);
    let st = &j["stages"].as_array().unwrap()[6];
    assert_eq!(st["name"], "envdump");
    assert_eq!(st["stdout"], "true");

    // Bare `rtools git ci --offline --verbose --json` forwards the flags.
    let out = ok(ws, &["git", "ci", "--offline", "--verbose", "--json"]);
    let j = json(&out);
    assert_eq!(j["offline"], true);
    assert_eq!(j["verbose"], true);
    assert!(
        stderr(&out).contains("[ci] envdump running"),
        "{}",
        stderr(&out)
    );
    assert!(
        stderr(&out).contains("[ci] envdump passed"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn ci_run_failure_exit_code_errors_and_report() {
    let (dir, _repo) = ci_repo(
        r#"[stages.okay]
command = "echo fine"

[stages.broken]
command = "echo boom-stdout; echo boom-stderr >&2; exit 3"
"#,
    );
    let ws = dir.path();
    let out = run(ws, &["git", "ci", "run", "broken"]);
    assert_eq!(code(&out), 1, "{}\n{}", stdout(&out), stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("failed (exit 1)"), "{text}");
    assert!(text.contains("broken     failed"), "{text}");
    assert!(text.contains("exit 3"), "{text}");
    assert!(text.contains("command exited with code 3"), "{text}");
    assert!(text.contains("last output: boom-stderr"), "{text}");
    assert!(stderr(&out).contains("CI FAIL (run "), "{}", stderr(&out));
    let run_id = text
        .split_whitespace()
        .nth(2)
        .unwrap()
        .trim_end_matches("—")
        .to_string();

    // JSON report of the failed run (exit 1, the JSON report is still emitted).
    let out = run(ws, &["git", "ci", "run", "broken", "--json"]);
    assert_eq!(code(&out), 1, "{}\n{}", stdout(&out), stderr(&out));
    let j = json(&out);
    assert_eq!(j["status"], "failed");
    assert_eq!(j["exit_code"], 1);
    let st = j["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "broken")
        .unwrap();
    assert_eq!(st["status"], "failed");
    assert_eq!(st["exit_code"], 3);
    assert!(st["stdout"].as_str().unwrap().contains("boom-stdout"));
    assert!(st["stderr"].as_str().unwrap().contains("boom-stderr"));
    let errs: Vec<&str> = st["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    assert!(
        errs.iter().any(|e| e.contains("exited with code 3")),
        "{errs:?}"
    );

    // `report <RUN_ID>`: the run is found in the history; failed run → exit 1.
    let rep = run(ws, &["git", "ci", "report", &run_id]);
    assert_eq!(code(&rep), 1, "{}", stderr(&rep));
    let rep_text = stdout(&rep);
    assert!(rep_text.contains(&run_id), "{rep_text}");
    assert!(rep_text.contains("broken     failed"), "{rep_text}");

    let rep_out = run(ws, &["git", "ci", "report", &run_id, "--json"]);
    assert_eq!(
        code(&rep_out),
        1,
        "{}\n{}",
        stdout(&rep_out),
        stderr(&rep_out)
    );
    let rep_json = json(&rep_out);
    assert_eq!(rep_json["run_id"], run_id.as_str());
    assert_eq!(rep_json["status"], "failed");

    // `report --verbose` shows the captured stdout/stderr tails (failed run → exit 1).
    let rep_v = run(ws, &["git", "ci", "report", &run_id, "--verbose"]);
    assert_eq!(code(&rep_v), 1, "{}\n{}", stdout(&rep_v), stderr(&rep_v));
    let rep_v_text = stdout(&rep_v);
    assert!(rep_v_text.contains("--- stderr ---"), "{rep_v_text}");
    assert!(rep_v_text.contains("boom-stderr"), "{rep_v_text}");
    assert!(rep_v_text.contains("boom-stdout"), "{rep_v_text}");
}

#[test]
fn ci_run_verbose_streams_progress_to_stderr() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo alpha-ok"

[stages.bad]
command = "echo bad-stdout; echo bad-stderr >&2; exit 1"
"#,
    );
    let ws = dir.path();
    let out = run(ws, &["git", "ci", "run", "alpha,bad", "--verbose"]);
    assert_eq!(code(&out), 1);
    let err = stderr(&out);
    assert!(err.contains("[ci] alpha running: echo alpha-ok"), "{err}");
    assert!(err.contains("[ci] alpha passed"), "{err}");
    assert!(err.contains("[ci] bad running: "), "{err}");
    assert!(err.contains("[ci] bad failed"), "{err}");
    let text = stdout(&out);
    assert!(text.contains("--- stderr ---"), "{text}");
    assert!(text.contains("bad-stderr"), "{text}");
    assert!(text.contains("bad-stdout"), "{text}");
    assert!(text.contains("log: .rtools/ci/runs/"), "{text}");

    // Without --verbose no progress lines are written to stderr.
    let out = ok(ws, &["git", "ci", "run", "alpha"]);
    assert!(!stderr(&out).contains("[ci]"), "{}", stderr(&out));
}

#[test]
fn ci_run_failed_dependency_blocks_dependents() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo failing; exit 1"

[stages.beta]
command = "echo beta"
depends_on = ["alpha"]

[stages.gamma]
command = "echo gamma"
depends_on = ["beta"]
"#,
    );
    let ws = dir.path();
    let out = run(ws, &["git", "ci", "run", "gamma"]);
    assert_eq!(code(&out), 1);
    let out = run(ws, &["git", "ci", "run", "gamma", "--json"]);
    assert_eq!(code(&out), 1, "{}\n{}", stdout(&out), stderr(&out));
    let j = json(&out);
    assert_eq!(j["status"], "failed");
    let stages = j["stages"].as_array().unwrap();
    let by_name = |n: &str| stages.iter().find(|s| s["name"] == n).unwrap();
    assert_eq!(by_name("alpha")["status"], "failed");
    assert_eq!(by_name("beta")["status"], "blocked");
    assert_eq!(
        by_name("beta")["skipped_reason"],
        "dependency alpha did not pass"
    );
    assert_eq!(by_name("gamma")["status"], "blocked");
    assert_eq!(
        by_name("gamma")["skipped_reason"],
        "dependency beta did not pass"
    );
    assert_eq!(by_name("beta")["exit_code"], serde_json::Value::Null);
    assert_eq!(j["summary"]["blocked"], 2);
    assert_eq!(j["summary"]["failed"], 1);
}

#[test]
fn ci_run_dependencies_execute_in_order() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo first >> order.txt"

[stages.beta]
command = "echo second >> order.txt"
depends_on = ["alpha"]
"#,
    );
    let ws = dir.path();
    let j = json(&ok(ws, &["git", "ci", "run", "beta", "--json"]));
    assert_eq!(j["selected"], serde_json::json!(["alpha", "beta"]));
    assert_eq!(j["status"], "passed");
    let order = fs::read_to_string(ws.join("order.txt")).unwrap();
    assert_eq!(order, "first\nsecond\n");
}

#[test]
fn ci_run_fail_fast_skips_remaining_stages() {
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        &custom_ci(
            r#"[stages.alpha]
command = "exit 1"

[stages.beta]
command = "echo beta"

[stages.gamma]
command = "echo gamma"
depends_on = ["alpha"]
"#,
            true,
            false,
        ),
    );
    commit_all(&repo, "config");
    let out = run(ws, &["git", "ci", "run", "--json"]);
    assert_eq!(code(&out), 1, "{}\n{}", stdout(&out), stderr(&out));
    let j = json(&out);
    assert_eq!(j["fail_fast"], true);
    assert_eq!(j["status"], "failed");
    let stages = j["stages"].as_array().unwrap();
    let by_name = |n: &str| stages.iter().find(|s| s["name"] == n).unwrap();
    assert_eq!(by_name("alpha")["status"], "failed");
    // `alpha` fails, `gamma` is its dependent (blocked) and `beta` — if it
    // had not started before the failure — is skipped by fail-fast.
    assert_eq!(by_name("gamma")["status"], "blocked");
    assert!(
        matches!(
            by_name("beta")["status"].as_str(),
            Some("skipped") | Some("passed")
        ),
        "{}",
        by_name("beta")["status"]
    );
    if by_name("beta")["status"] == "skipped" {
        assert_eq!(
            by_name("beta")["skipped_reason"],
            "fail-fast: a previous stage failed"
        );
    }

    // `--fail-fast` flag enables the same behaviour on a config without it.
    let (dir2, _repo2) = ci_repo(
        r#"[stages.alpha]
command = "exit 1"

[stages.beta]
command = "echo beta"
"#,
    );
    let ws2 = dir2.path();
    let out = run(ws2, &["git", "ci", "run", "--fail-fast", "--json"]);
    assert_eq!(code(&out), 1, "{}\n{}", stdout(&out), stderr(&out));
    let j = json(&out);
    assert_eq!(j["fail_fast"], true);
    let stages = j["stages"].as_array().unwrap();
    let beta = stages.iter().find(|s| s["name"] == "beta").unwrap();
    // The independent stage either finished before the failure or was skipped
    // by fail-fast — never a failure of its own.
    assert!(
        matches!(beta["status"].as_str(), Some("skipped") | Some("passed")),
        "{}",
        beta["status"]
    );
    if beta["status"] == "skipped" {
        assert_eq!(beta["skipped_reason"], "fail-fast: a previous stage failed");
    }

    // Without fail-fast the independent stage still runs (the failing stage
    // makes the run fail: exit 1, but the JSON report is still emitted).
    let out = run(ws2, &["git", "ci", "run", "--json"]);
    assert_eq!(code(&out), 1, "{}", stderr(&out));
    let j = json(&out);
    assert_eq!(j["fail_fast"], false);
    let stages = j["stages"].as_array().unwrap();
    let beta = stages.iter().find(|s| s["name"] == "beta").unwrap();
    assert_eq!(beta["status"], "passed");
}

#[test]
fn ci_run_parallel_with_jobs_and_sequential_with_jobs_1() {
    let (dir, _repo) = ci_repo(
        r#"[stages.slow1]
command = "sleep 1; echo slow1"

[stages.slow2]
command = "sleep 1; echo slow2"
"#,
    );
    let ws = dir.path();

    let start = Instant::now();
    let j = json(&ok(ws, &["git", "ci", "run", "--jobs", "2", "--json"]));
    let parallel = start.elapsed();
    assert_eq!(j["jobs"], 2);
    assert_eq!(j["status"], "passed");
    assert_eq!(j["summary"]["passed"], 2);
    assert!(
        parallel < Duration::from_millis(1900),
        "two 1s stages with --jobs 2 should overlap, took {parallel:?}"
    );

    let start = Instant::now();
    let j = json(&ok(ws, &["git", "ci", "run", "--jobs", "1", "--json"]));
    let sequential = start.elapsed();
    assert_eq!(j["jobs"], 1);
    assert_eq!(j["status"], "passed");
    assert!(
        sequential >= Duration::from_millis(1900),
        "two 1s stages with --jobs 1 should be sequential, took {sequential:?}"
    );
    assert!(
        sequential > parallel,
        "parallel ({parallel:?}) should be faster than sequential ({sequential:?})"
    );

    // --jobs 0 is rejected.
    let out = run(ws, &["git", "ci", "run", "--jobs", "0"]);
    assert_eq!(code(&out), 2);
    assert!(stderr(&out).contains("--jobs"), "{}", stderr(&out));
}

#[test]
fn ci_run_dry_run_does_not_execute_or_record() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo ran > ran.txt"
"#,
    );
    let ws = dir.path();
    let out = ok(ws, &["git", "ci", "run", "alpha", "--dry-run"]);
    let text = stdout(&out);
    assert!(text.contains("alpha      pending"), "{text}");
    assert!(text.contains("1 pending"), "{text}");
    assert!(!ws.join("ran.txt").exists());
    assert_eq!(runs_count(ws), 0);
    assert!(!ws.join(".rtools").exists());

    let j = json(&ok(
        ws,
        &["git", "ci", "run", "alpha", "--dry-run", "--json"],
    ));
    assert_eq!(j["status"], "passed");
    assert_eq!(j["run_dir"], serde_json::Value::Null);
    let st = j["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "alpha")
        .unwrap();
    assert_eq!(st["status"], "pending");
    assert_eq!(st["exit_code"], serde_json::Value::Null);
    assert_eq!(runs_count(ws), 0);
}

#[test]
fn ci_run_custom_stage_workspace_is_repo_toplevel() {
    let (dir, _repo) = ci_repo(
        r#"[stages.where]
command = "pwd"
"#,
    );
    let ws = dir.path();
    // Invoke from a subdirectory via --workspace: commands still run in the
    // repository root.
    let sub = ws.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let out = Command::new(bin())
        .current_dir(&sub)
        .args(["git", "ci", "run", "where", "--json", "--workspace"])
        .arg(ws)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let j = json(&out);
    let st = j["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "where")
        .unwrap();
    let canonical_ws = fs::canonicalize(ws).unwrap();
    assert_eq!(
        Path::new(st["stdout"].as_str().unwrap().trim()),
        canonical_ws.as_path(),
        "{st}"
    );
}

// ---------------------------------------------------------------------------
// history / report
// ---------------------------------------------------------------------------

#[test]
fn ci_history_and_report_lookup() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo alpha"
"#,
    );
    let ws = dir.path();

    // Empty history.
    let out = ok(ws, &["git", "ci", "history"]);
    assert!(
        stdout(&out).contains("No CI runs recorded yet"),
        "{}",
        stdout(&out)
    );
    let j = json(&ok(ws, &["git", "ci", "history", "--json"]));
    assert_eq!(j["runs"].as_array().unwrap().len(), 0);

    let r1 = json(&ok(
        ws,
        &["git", "ci", "run", "alpha", "--label", "first", "--json"],
    ));
    let r2 = json(&ok(
        ws,
        &["git", "ci", "run", "alpha", "--label", "second", "--json"],
    ));
    let id1 = r1["run_id"].as_str().unwrap().to_string();
    let id2 = r2["run_id"].as_str().unwrap().to_string();
    assert_ne!(id1, id2);

    let out = ok(ws, &["git", "ci", "history"]);
    let text = stdout(&out);
    assert!(text.contains("2 runs, newest first"), "{text}");
    assert!(text.contains(&id1) && text.contains(&id2), "{text}");
    assert!(text.contains("first") && text.contains("second"), "{text}");

    let j = json(&ok(ws, &["git", "ci", "history", "--json"]));
    let runs = j["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    // Newest first.
    assert_eq!(runs[0]["run_id"], id2.as_str());
    assert_eq!(runs[1]["run_id"], id1.as_str());
    assert_eq!(runs[0]["label"], "second");
    assert_eq!(runs[0]["status"], "passed");

    // --limit.
    let j = json(&ok(ws, &["git", "ci", "history", "--limit", "1", "--json"]));
    assert_eq!(j["runs"].as_array().unwrap().len(), 1);
    assert_eq!(j["limit"], 1);
    assert_eq!(j["runs"][0]["run_id"], id2.as_str());

    // Report of a known run.
    let j = json(&ok(ws, &["git", "ci", "report", &id1, "--json"]));
    assert_eq!(j["run_id"], id1.as_str());
    assert_eq!(j["label"], "first");
    assert_eq!(j["status"], "passed");

    // Unknown run id → exit 2.
    let out = run(ws, &["git", "ci", "report", "20260101-000000-abcdef"]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    assert!(!out.status.success());

    // Unsafe run id (path traversal) → exit 2.
    let out = run(ws, &["git", "ci", "report", "../runs"]);
    assert_eq!(code(&out), 2);
    let out = run(ws, &["git", "ci", "report", ".."]);
    assert_eq!(code(&out), 2);
}

// ---------------------------------------------------------------------------
// invalid configuration
// ---------------------------------------------------------------------------

fn assert_invalid_config(ws: &Path, config: &str, needle: &str) {
    write(ws, ".github/ci.toml", config);
    let out = run(ws, &["git", "ci", "list"]);
    assert_eq!(code(&out), 2, "list: {}\n{}", stdout(&out), stderr(&out));
    assert!(
        stderr(&out).contains(needle),
        "expected {needle:?} in stderr:\n{}",
        stderr(&out)
    );
    let out = run(ws, &["git", "ci", "plan"]);
    assert_eq!(code(&out), 2, "plan: {}", stderr(&out));
    assert!(stderr(&out).contains(needle), "{}", stderr(&out));
    let out = run(ws, &["git", "ci", "run", "--yes"]);
    assert_eq!(code(&out), 2, "run: {}", stderr(&out));
    assert!(stderr(&out).contains(needle), "{}", stderr(&out));
    assert!(
        !ws.join(".rtools").exists(),
        "nothing may be executed or recorded"
    );
}

#[test]
fn ci_invalid_configurations_exit_2() {
    let (dir, _repo) = basic_repo();
    let ws = dir.path();

    assert_invalid_config(ws, "[ci\nversion = 1\n", "invalid .github/ci.toml");
    assert_invalid_config(ws, "[ci]\nversion = 2\n", "format version 2");
    assert_invalid_config(ws, "[ci]\nfail_fast = false\n", "missing [ci].version");
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\nfail_fast = \"yes\"\n",
        "fail_fast must be a boolean",
    );
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\n[stages.\"Bad Name\"]\ncommand = \"echo\"\n",
        "invalid stage name",
    );
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\n[stages.custom]\nenabled = true\n",
        "command is required",
    );
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\n[stages.format]\ncommand = \"   \"\n",
        "must not be empty",
    );
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\n[stages.custom]\ncommand = \"echo\"\ndepends_on = [\"ghost\"]\n",
        "unknown stage",
    );
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\n[stages.custom]\ncommand = \"echo\"\ndepends_on = [\"custom\"]\n",
        "depends on itself",
    );
    assert_invalid_config(
        ws,
        "[ci]\nversion = 1\n[stages.alpha]\ncommand = \"echo\"\ndepends_on = [\"beta\"]\n[stages.beta]\ncommand = \"echo\"\ndepends_on = [\"alpha\"]\n",
        "dependency cycle",
    );
}

// ---------------------------------------------------------------------------
// security stage
// ---------------------------------------------------------------------------

#[test]
fn ci_security_stage_skipped_when_cargo_audit_missing() {
    // Run with a PATH that contains only `sh`/`sleep`-less basics: a private
    // bin directory with a symlink to `/bin/sh` and nothing named cargo-audit.
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        r#"[ci]
version = 1

[stages.format]
enabled = false
[stages.check]
enabled = false
[stages.clippy]
enabled = false
[stages.test]
enabled = false
[stages.docs]
enabled = false
[stages.security]
enabled = true
"#,
    );
    commit_all(&repo, "config");
    let fake_bin = dir.path().join("fake-bin");
    fs::create_dir_all(&fake_bin).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/bin/sh", fake_bin.join("sh")).unwrap();

    let out = Command::new(bin())
        .current_dir(ws)
        .args(["git", "ci", "run", "security", "--json", "--workspace"])
        .arg(ws)
        .env("PATH", &fake_bin)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let j = json(&out);
    assert_eq!(j["status"], "passed");
    let st = j["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "security")
        .unwrap();
    assert_eq!(st["status"], "skipped");
    assert_eq!(st["skipped_reason"], "cargo-audit is not installed");
    assert_eq!(st["exit_code"], serde_json::Value::Null);
    // The skip is recorded in the history and the stage log.
    let log = ws.join(st["log_path"].as_str().unwrap());
    let log_text = fs::read_to_string(log).unwrap();
    assert!(log_text.contains("status: skipped"), "{log_text}");
    assert!(
        log_text.contains("skipped_reason: cargo-audit is not installed"),
        "{log_text}"
    );
}

// ---------------------------------------------------------------------------
// trust of untrusted configurations
// ---------------------------------------------------------------------------

#[test]
fn ci_untrusted_config_requires_consent() {
    let (dir, _repo) = basic_repo();
    let ws = dir.path();
    // Untracked `.github/ci.toml` (not committed to the branch).
    write(
        ws,
        ".github/ci.toml",
        &custom_ci(
            r#"[stages.alpha]
command = "echo ran > ran.txt"
"#,
            false,
            false,
        ),
    );

    // list / plan are read-only and work without consent, showing the state.
    let out = ok(ws, &["git", "ci", "list"]);
    assert!(
        stdout(&out).contains("trust: untrusted"),
        "{}",
        stdout(&out)
    );
    let out = ok(ws, &["git", "ci", "plan"]);
    assert!(
        stdout(&out).contains("trust: untrusted"),
        "{}",
        stdout(&out)
    );

    // run without consent → exit 2, command not executed, nothing recorded.
    let out = run(ws, &["git", "ci", "run", "alpha"]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
    assert!(stderr(&out).contains("--trust"), "{}", stderr(&out));
    assert!(!ws.join("ran.txt").exists());
    assert_eq!(runs_count(ws), 0);

    // --dry-run does not execute anything and needs no consent.
    let out = ok(ws, &["git", "ci", "run", "alpha", "--dry-run"]);
    assert!(stdout(&out).contains("pending"), "{}", stdout(&out));
    assert!(!ws.join("ran.txt").exists());
    assert_eq!(runs_count(ws), 0);

    // --yes consents for this invocation only: no grant is recorded.
    let out = ok(ws, &["git", "ci", "run", "alpha", "--yes"]);
    assert!(stdout(&out).contains("passed"), "{}", stdout(&out));
    assert!(ws.join("ran.txt").exists());
    let grants = fs::read_dir(ws.join(".rtools/ci/trust"))
        .map(|rd| rd.count())
        .unwrap_or(0);
    assert_eq!(grants, 0, "--yes must not record a persistent grant");
    // Still untrusted for the next invocation.
    let out = run(ws, &["git", "ci", "run", "alpha"]);
    assert_eq!(code(&out), 2);
}

#[test]
fn ci_trust_grant_persists_for_exact_content_and_is_invalidated_by_change() {
    let (dir, _repo) = ci_repo(
        r#"[stages.alpha]
command = "echo alpha"
"#,
    );
    let ws = dir.path();

    // Committed config → trusted, runs without consent.
    let out = ok(ws, &["git", "ci", "run", "alpha"]);
    assert!(stdout(&out).contains("passed"), "{}", stdout(&out));
    let grants = fs::read_dir(ws.join(".rtools/ci/trust"))
        .map(|rd| rd.count())
        .unwrap_or(0);
    assert_eq!(grants, 0, "trusted config must not create a grant");

    // Modify the config in the working tree → untrusted.
    let modified = custom_ci(
        r#"[stages.alpha]
command = "echo modified-alpha"
"#,
        false,
        false,
    );
    write(ws, ".github/ci.toml", &modified);
    let out = run(ws, &["git", "ci", "run", "alpha"]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));

    // --trust consents and records a grant bound to the content fingerprint.
    let out = ok(ws, &["git", "ci", "run", "alpha", "--trust", "--json"]);
    let j = json(&out);
    assert_eq!(j["status"], "passed");
    let trust_dir = ws.join(".rtools/ci/trust");
    let grants: Vec<_> = fs::read_dir(&trust_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(grants.len(), 1, "exactly one grant expected");
    let grant_name = grants[0].file_name().to_string_lossy().into_owned();
    assert!(grant_name.ends_with(".json"), "{grant_name}");
    let grant: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(grants[0].path()).unwrap()).unwrap();
    assert_eq!(grant["config_path"], ".github/ci.toml");
    assert!(grant["fingerprint"].as_str().unwrap().len() >= 32);

    // Now the exact same content runs without any consent flag.
    let out = ok(ws, &["git", "ci", "list"]);
    assert!(stdout(&out).contains("trust: granted"), "{}", stdout(&out));
    let out = ok(ws, &["git", "ci", "run", "alpha", "--json"]);
    assert_eq!(json(&out)["status"], "passed");
    let out = ok(ws, &["git", "ci", "plan", "alpha", "--json"]);
    assert_eq!(json(&out)["dry_run"], true);

    // Changing the config invalidates the grant → untrusted again. The
    // changed content must still be valid TOML: the grant is bound to the
    // exact content (fingerprint), not to the path.
    let changed = custom_ci(
        r#"[stages.alpha]
command = "echo changed-alpha"
"#,
        false,
        false,
    );
    write(ws, ".github/ci.toml", &changed);
    let out = run(ws, &["git", "ci", "run", "alpha"]);
    assert_eq!(code(&out), 2, "{}\n{}", stdout(&out), stderr(&out));
    assert!(
        stderr(&out).contains("not trusted") || stderr(&out).contains("--trust"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn ci_trust_untrusted_after_config_brought_by_merge() {
    // `dev` carries its own `.github/ci.toml`; merging it into `main`
    // (which has a different committed config) leaves an untrusted config in
    // the working tree.
    let (dir, repo) = ci_repo(
        r#"[stages.alpha]
command = "echo main-alpha"
"#,
    );
    let ws = dir.path();
    branch_from(&repo, "dev");
    write(
        ws,
        ".github/ci.toml",
        &custom_ci(
            r#"[stages.alpha]
command = "echo dev-alpha"
"#,
            false,
            false,
        ),
    );
    write(ws, "dev.txt", "from dev\n");
    commit_all(&repo, "dev config");
    checkout(&repo, "main");
    // Before the merge `main`'s committed config is trusted.
    let out = ok(ws, &["git", "ci", "list"]);
    assert!(stdout(&out).contains("trust: trusted"), "{}", stdout(&out));

    // Merge `dev` into `main` without --ci: uncommitted merge brings the
    // dev config into the working tree.
    let out = run(
        ws,
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let out = ok(ws, &["git", "ci", "list"]);
    assert!(
        stdout(&out).contains("trust: untrusted"),
        "{}",
        stdout(&out)
    );
    let out = run(ws, &["git", "ci", "run", "alpha"]);
    assert_eq!(code(&out), 2, "{}", stdout(&out));
    // Abort the merge to leave the branch unchanged.
    let out = ok(ws, &["git", "merge", "--abort"]);
    assert!(stdout(&out).contains("aborted"), "{}", stdout(&out));
    let out = ok(ws, &["git", "ci", "list"]);
    assert!(stdout(&out).contains("trust: trusted"), "{}", stdout(&out));
}

// ---------------------------------------------------------------------------
// init
// ---------------------------------------------------------------------------

#[test]
fn ci_init_writes_valid_default_config_and_does_not_overwrite() {
    let (dir, _repo) = basic_repo();
    let ws = dir.path();
    let cfg = ws.join(".github/ci.toml");
    assert!(!cfg.exists());

    let out = ok(ws, &["git", "ci", "init"]);
    let text = stdout(&out);
    assert!(text.contains("Wrote .github/ci.toml"), "{text}");
    assert!(text.contains("configuration is valid"), "{text}");
    assert!(cfg.is_file());
    let content = fs::read_to_string(&cfg).unwrap();
    assert!(content.contains("version = 1"), "{content}");
    assert!(
        content.contains("cargo clippy --workspace --all-targets -- -D warnings"),
        "{content}"
    );
    assert!(
        content.contains("cargo test --workspace --no-fail-fast"),
        "{content}"
    );
    assert!(
        content.contains("cargo doc --workspace --no-deps"),
        "{content}"
    );
    assert!(content.contains("[stages.security]"), "{content}");
    assert!(content.contains("enabled = false"), "{content}");

    // The written config parses and lists the built-in stages.
    let j = json(&ok(ws, &["git", "ci", "list", "--json"]));
    assert_eq!(j["config_valid"], true);
    assert_eq!(j["stages"].as_array().unwrap().len(), 6);

    // Existing config is left unchanged without --force.
    write(ws, ".github/ci.toml", "# custom content\n");
    let out = ok(ws, &["git", "ci", "init"]);
    assert!(stdout(&out).contains("already exists"), "{}", stdout(&out));
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "# custom content\n");
    let j = json(&ok(ws, &["git", "ci", "init", "--json"]));
    assert_eq!(j["written"], false);
    assert_eq!(j["valid"], false);
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "# custom content\n");

    // --force overwrites.
    let out = ok(ws, &["git", "ci", "init", "--force"]);
    assert!(
        stdout(&out).contains("Wrote .github/ci.toml"),
        "{}",
        stdout(&out)
    );
    assert!(fs::read_to_string(&cfg).unwrap().contains("version = 1"));
}

// ---------------------------------------------------------------------------
// `rtools git merge --ci`
// ---------------------------------------------------------------------------

/// Repository with `main` (checked out) and `dev` forked from it. Both carry
/// the same committed `.github/ci.toml` with one custom stage whose command is
/// `ci_command`; `dev` adds `dev.txt`.
fn merge_ci_repo(ci_command: &str) -> (TempDir, Repository) {
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        &custom_ci(
            &format!(
                r#"[stages.alpha]
command = "{ci_command}"
"#
            ),
            false,
            false,
        ),
    );
    write(ws, "base.txt", "base\n");
    commit_all(&repo, "base");
    branch_from(&repo, "dev");
    write(ws, "dev.txt", "from dev\n");
    commit_all(&repo, "dev change");
    checkout(&repo, "main");
    (dir, repo)
}

fn merge_head_exists(ws: &Path) -> bool {
    let gitdir = git_ok(ws, &["rev-parse", "--git-dir"]).trim().to_string();
    let p = Path::new(&gitdir);
    let dir = if p.is_absolute() {
        p.to_path_buf()
    } else {
        ws.join(p)
    };
    dir.join("MERGE_HEAD").exists()
}

#[test]
fn merge_ci_pass_leaves_merge_uncommitted() {
    let (dir, repo) = merge_ci_repo("echo ci-ok");
    let ws = dir.path();
    let before = head_oid(&repo);
    let out = ok(
        ws,
        &[
            "git", "merge", "dev", "main", "--apply", "--yes", "--ci", "--json",
        ],
    );
    let j = json(&out);
    assert_eq!(j["applied"], true);
    assert_eq!(j["merge_performed"], true);
    assert_eq!(j["committed"], false);
    assert_eq!(j["ci_requested"], true);
    assert_eq!(j["ci_status"], "passed");
    assert_eq!(j["ci_exit_code"], 0);
    assert_eq!(j["ci_on_fail"], "keep");
    assert_eq!(j["ci_action"], serde_json::Value::Null);
    let run_id = j["ci_run_id"].as_str().unwrap();
    assert!(ws
        .join(".rtools/ci/runs")
        .join(run_id)
        .join("run.json")
        .is_file());
    assert_eq!(j["ci_report"]["status"], "passed");
    assert_eq!(j["ci_report"]["label"], "merge dev->main");
    // Merge is not committed; HEAD unchanged; MERGE_HEAD present.
    assert_eq!(head_oid(&repo), before);
    assert!(merge_head_exists(ws));
    assert!(ws.join("dev.txt").exists());

    // Text output has the Local CI block.
    let out = ok(ws, &["git", "merge", "--abort"]);
    assert!(stdout(&out).contains("aborted"), "{}", stdout(&out));
    let out = ok(
        ws,
        &["git", "merge", "dev", "main", "--apply", "--yes", "--ci"],
    );
    let text = stdout(&out);
    assert!(text.contains("Local CI: passed"), "{text}");
    assert!(text.contains("stage alpha"), "{text}");
}

#[test]
fn merge_ci_fail_keep_leaves_reconciled_merge_uncommitted() {
    let (dir, repo) = merge_ci_repo("echo ci-broken; exit 1");
    let ws = dir.path();
    let before = head_oid(&repo);
    let out = run(
        ws,
        &[
            "git", "merge", "dev", "main", "--apply", "--yes", "--ci", "--json",
        ],
    );
    assert_eq!(code(&out), 2, "{}\n{}", stdout(&out), stderr(&out));
    let j = json(&out);
    assert_eq!(j["ci_requested"], true);
    assert_eq!(j["ci_status"], "failed");
    assert_eq!(j["ci_exit_code"], 1);
    assert_eq!(j["ci_on_fail"], "keep");
    assert_eq!(j["ci_action"], "kept-uncommitted");
    assert_eq!(j["committed"], false);
    assert_eq!(j["applied"], true);
    assert_eq!(j["merge_performed"], true);
    assert_eq!(j["ci_report"]["status"], "failed");
    // The merge is NOT committed and NOT rolled back: HEAD unchanged,
    // MERGE_HEAD present, merged file in the working tree.
    assert_eq!(head_oid(&repo), before);
    assert!(merge_head_exists(ws));
    assert!(ws.join("dev.txt").exists());
    assert!(stderr(&out).contains("local CI failed"), "{}", stderr(&out));

    // `rtools git merge --abort` cancels the uncommitted merge.
    let out = ok(ws, &["git", "merge", "--abort"]);
    assert!(stdout(&out).contains("aborted"), "{}", stdout(&out));
    assert!(!merge_head_exists(ws));
    assert!(!ws.join("dev.txt").exists());
    assert_eq!(head_oid(&repo), before);
    assert_eq!(
        fs::read_to_string(ws.join("dev.txt")).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    // Nothing to abort any more → exit 2.
    let out = run(ws, &["git", "merge", "--abort"]);
    assert_eq!(code(&out), 2);
}

#[test]
fn merge_ci_fail_abort_restores_branch() {
    let (dir, repo) = merge_ci_repo("echo ci-broken; exit 1");
    let ws = dir.path();
    let before = head_oid(&repo);
    let out = run(
        ws,
        &[
            "git",
            "merge",
            "dev",
            "main",
            "--apply",
            "--yes",
            "--ci",
            "--ci-on-fail",
            "abort",
            "--json",
        ],
    );
    assert_eq!(code(&out), 2, "{}\n{}", stdout(&out), stderr(&out));
    let j = json(&out);
    assert_eq!(j["ci_status"], "failed");
    assert_eq!(j["ci_on_fail"], "abort");
    assert_eq!(j["ci_action"], "aborted");
    assert_eq!(j["committed"], false);
    assert_eq!(j["applied"], false);
    assert_eq!(j["merge_performed"], false);
    assert_eq!(j["merge_state_cleaned"], true);
    // Branch restored: HEAD unchanged, no MERGE_HEAD, no merged file.
    assert_eq!(head_oid(&repo), before);
    assert!(!merge_head_exists(ws));
    assert!(!ws.join("dev.txt").exists());
    assert!(stderr(&out).contains("aborted"), "{}", stderr(&out));
    // The merged content is gone: no tracked file differs from HEAD (the
    // only untracked path is the local CI state directory `.rtools/`).
    let status = git_ok(ws, &["status", "--porcelain"]);
    let dirty: Vec<&str> = status
        .lines()
        .filter(|l| !l.trim_start_matches("?? ").starts_with(".rtools/"))
        .collect();
    assert!(dirty.is_empty(), "unexpected dirty files:\n{status}");

    // Invalid --ci-on-fail value → exit 2.
    let out = run(
        ws,
        &[
            "git",
            "merge",
            "dev",
            "main",
            "--apply",
            "--yes",
            "--ci",
            "--ci-on-fail",
            "explode",
        ],
    );
    assert_eq!(code(&out), 2);
    assert_eq!(head_oid(&repo), before);
}

#[test]
fn merge_ci_pass_with_commit_creates_merge_commit() {
    let (dir, repo) = merge_ci_repo("echo ci-ok");
    let ws = dir.path();
    let before = head_oid(&repo);
    let out = ok(
        ws,
        &[
            "git", "merge", "dev", "main", "--apply", "--commit", "--yes", "--ci", "--json",
        ],
    );
    let j = json(&out);
    assert_eq!(j["committed"], true);
    assert_eq!(j["ci_status"], "passed");
    assert_eq!(j["ci_action"], serde_json::Value::Null);
    let after = head_oid(&repo);
    assert_ne!(after, before);
    let commit = repo.find_commit(after).unwrap();
    assert_eq!(commit.parent_count(), 2);
    assert!(ws.join("dev.txt").exists());
    assert!(!merge_head_exists(ws));
}

#[test]
fn merge_ci_fail_with_commit_flag_never_commits() {
    let (dir, repo) = merge_ci_repo("exit 1");
    let ws = dir.path();
    let before = head_oid(&repo);
    let out = run(
        ws,
        &[
            "git",
            "merge",
            "dev",
            "main",
            "--apply",
            "--commit",
            "--yes",
            "--ci",
            "--ci-on-fail",
            "abort",
            "--json",
        ],
    );
    assert_eq!(code(&out), 2);
    let j = json(&out);
    assert_eq!(j["committed"], false);
    assert_eq!(j["ci_action"], "aborted");
    assert_eq!(head_oid(&repo), before);
    assert!(!merge_head_exists(ws));
}

#[test]
fn merge_without_ci_has_no_ci_fields_set() {
    let (dir, repo) = merge_ci_repo("exit 1");
    let ws = dir.path();
    let out = ok(
        ws,
        &["git", "merge", "dev", "main", "--apply", "--yes", "--json"],
    );
    let j = json(&out);
    assert_eq!(j["ci_requested"], false);
    assert_eq!(j["ci_status"], serde_json::Value::Null);
    assert_eq!(j["ci_run_id"], serde_json::Value::Null);
    assert_eq!(j["ci_action"], serde_json::Value::Null);
    assert_eq!(j["ci_report"], serde_json::Value::Null);
    assert!(!ws.join(".rtools/ci/runs").exists());
    let _ = repo;
}

// ---- BUG-08 / SEC-09: stage timeout (process-tree kill) and env scrubbing ----

#[test]
fn test_ci_stage_timeout_kills_process_tree() {
    // BUG-08: a stage that hangs (and leaves a background grandchild holding
    // stdout) must be killed together with its process tree after the
    // configured timeout; the stage is `failed` and the run finishes.
    let (dir, repo) = basic_repo();
    let ws = dir.path();
    write(
        ws,
        ".github/ci.toml",
        &custom_ci_with_timeout(
            r#"[stages.hang]
command = "sleep 60 & echo $! > bg.pid; wait"
"#,
            false,
            false,
            Some(1),
        ),
    );
    commit_all(&repo, "ci config");
    let started = Instant::now();
    let out = run(ws, &["git", "ci", "run", "hang", "--json"]);
    let elapsed = started.elapsed();
    assert_eq!(code(&out), 1, "stderr: {}", stderr(&out));
    assert!(
        elapsed < Duration::from_secs(20),
        "stage timeout not enforced: took {elapsed:?}"
    );
    let j = json(&out);
    let stages = j["stages"].as_array().unwrap();
    let st = stages.iter().find(|s| s["name"] == "hang").unwrap();
    assert_eq!(st["status"], "failed", "{st}");
    assert_eq!(st["timed_out"], true, "{st}");
    assert!(
        st["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str().unwrap_or("").contains("timed out")),
        "expected timeout error: {st}"
    );
    // The background grandchild must not survive the stage timeout.
    if let Ok(pid_text) = fs::read_to_string(ws.join("bg.pid")) {
        if let Ok(pid) = pid_text.trim().parse::<u32>() {
            let alive = Command::new("kill")
                .args(["-0", &pid.to_string()])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            assert!(!alive, "grandchild process {pid} survived stage timeout");
        }
    }
    let _ = repo;
}

#[test]
fn test_ci_stage_env_scrubs_secrets() {
    // SEC-09: credential-like variables from the parent environment are not
    // passed to stage commands; ordinary variables and RTOOLS_CI* are.
    let (dir, _repo) = ci_repo(
        r#"[stages.envcheck]
command = "printf '%s|%s|%s|%s' \"${MY_PASSWORD:-unset}\" \"${RT_CI_API_TOKEN:-unset}\" \"${RT_CI_PLAIN:-unset}\" \"${RTOOLS_CI:-unset}\""
"#,
    );
    let ws = dir.path();
    let out = Command::new(bin())
        .args(["git", "ci", "run", "envcheck", "--json"])
        .arg("--workspace")
        .arg(ws)
        .current_dir(ws)
        .env("MY_PASSWORD", "hunter2")
        .env("RT_CI_API_TOKEN", "tok-123")
        .env("RT_CI_PLAIN", "visible")
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let j = json(&out);
    let stages = j["stages"].as_array().unwrap();
    let st = stages.iter().find(|s| s["name"] == "envcheck").unwrap();
    assert_eq!(st["status"], "passed", "{st}");
    assert_eq!(
        st["stdout"], "unset|unset|visible|1",
        "secret env leaked into CI stage: {}",
        st["stdout"]
    );
}
