//! CLI end-to-end tests for `rtools git actions` (v4: GitHub Actions
//! Management).
//!
//! Every HTTP request goes to an in-process `wiremock` server; there are no
//! real GitHub calls and no mutations outside the mock.

#[path = "common/github_fixtures.rs"]
mod fixtures;

use std::process::{Command, Stdio};

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

/// Run `rtools git actions <args> --repo acme/widgets --api-url <uri>` with a
/// test token and stdin closed (non-interactive).
fn run_actions(server: &MockServer, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.arg("git").arg("actions").args(args);
    cmd.arg("--repo").arg("acme/widgets");
    cmd.arg("--api-url").arg(server.uri());
    cmd.env("GITHUB_TOKEN", "test-token");
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    cmd.env("NO_COLOR", "1");
    cmd.stdin(Stdio::null());
    cmd.output().unwrap()
}

/// Like [`run_actions`] but with `--workspace <dir>` so workspace-relative
/// `--output`/`--file` paths resolve inside an isolated temp directory.
fn run_actions_in(
    workspace: &std::path::Path,
    server: &MockServer,
    args: &[&str],
) -> std::process::Output {
    let mut full = args.to_vec();
    let ws = workspace.to_str().unwrap();
    full.extend_from_slice(&["--workspace", ws]);
    run_actions(server, &full)
}

fn stdout(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn assert_ok(out: &std::process::Output) {
    assert!(
        out.status.success(),
        "expected success, exit {:?}\nstdout: {}\nstderr: {}",
        out.status.code(),
        stdout(out),
        stderr(out)
    );
}

fn assert_exit(out: &std::process::Output, code: i32) {
    assert_eq!(
        out.status.code(),
        Some(code),
        "expected exit {code}\nstdout: {}\nstderr: {}",
        stdout(out),
        stderr(out)
    );
}

fn json_out(out: &std::process::Output) -> Value {
    assert_ok(out);
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", stdout(out)))
}

fn err(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "message": message }))
}

const CI_YAML: &str = r#"
name: CI
on:
  push:
    branches: [main]
  pull_request:
  workflow_dispatch:
    inputs:
      environment:
        description: Target environment
        required: true
        type: choice
        options: [staging, production]
      dry_run:
        description: Skip deploy
        required: false
        type: boolean
        default: "false"
jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
"#;

const PUSH_ONLY_YAML: &str = r#"
name: Release
on:
  push:
    branches: [main]
jobs:
  release:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
"#;

fn ci_steps() -> Vec<Value> {
    vec![
        step_json(
            1,
            "Checkout",
            "completed",
            Some("success"),
            "2026-03-01T10:00:00Z",
            Some("2026-03-01T10:00:05Z"),
        ),
        step_json(
            2,
            "cargo test",
            "completed",
            Some("failure"),
            "2026-03-01T10:00:05Z",
            Some("2026-03-01T10:03:00Z"),
        ),
    ]
}

async fn mount_workflow_list(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "workflows": [
                workflow_json(10, "CI", ".github/workflows/ci.yml", "active"),
                workflow_json(20, "Release", ".github/workflows/release.yml", "disabled_manually")
            ]
        })))
        .mount(server)
        .await;
}

async fn mount_workflow_yaml(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/ci.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(CI_YAML)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/release.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(PUSH_ONLY_YAML)))
        .mount(server)
        .await;
}

async fn mount_recent_runs(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "workflow_runs": [
                run_json(100, 10, "CI", "completed", Some("failure"), "dev", "push", "2026-03-01T10:00:00Z")
            ]
        })))
        .mount(server)
        .await;
}

async fn mount_run(server: &MockServer, id: u64, status: &str, conclusion: Option<&str>) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/actions/runs/{id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            id,
            10,
            "CI",
            status,
            conclusion,
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(server)
        .await;
}

async fn mount_run_jobs(server: &MockServer, run_id: u64, steps: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/actions/runs/{run_id}/jobs")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "jobs": [job_json(500, run_id, "build", "completed", Some("failure"), "GitHub Actions 1", steps)]
        })))
        .mount(server)
        .await;
}

// ===========================================================================
// V4.1 Workflows
// ===========================================================================

#[tokio::test]
async fn cli_workflows_text_and_json() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    mount_recent_runs(&server).await;

    let out = run_actions(&server, &["workflows"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Workflows in acme/widgets"), "{text}");
    assert!(text.contains("CI"), "{text}");
    assert!(text.contains(".github/workflows/ci.yml"), "{text}");
    assert!(text.contains("push"), "{text}");
    assert!(text.contains("workflow_dispatch"), "{text}");
    assert!(text.contains("disabled"), "{text}");
    assert!(text.contains("last run #100"), "{text}");
    assert!(!text.contains('\x1b'), "unexpected ANSI: {text:?}");

    let out = run_actions(&server, &["workflows", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["id"], 10);
    assert_eq!(v["items"][0]["name"], "CI");
    assert_eq!(v["items"][0]["file"], "ci.yml");
    assert_eq!(v["items"][0]["state"], "active");
    assert_eq!(v["items"][0]["enabled"], true);
    assert_eq!(v["items"][0]["last_run_id"], 100);
    assert_eq!(v["items"][1]["enabled"], false);

    // `workflow list` is the same command.
    let out = run_actions(&server, &["workflow", "list", "--json", "--pretty"]);
    assert_ok(&out);
    let ptxt = stdout(&out);
    assert!(ptxt.contains("\n  \"items\""), "{ptxt}");
    let pv: Value = serde_json::from_str(&ptxt).unwrap();
    assert_eq!(pv["count"], 2);

    // FEATURE-03: `actions list` is a short alias for `actions workflows`.
    let out = run_actions(&server, &["list", "--json"]);
    assert_ok(&out);
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["name"], "CI");
}

#[tokio::test]
async fn cli_workflows_does_not_paginate_per_workflow_last_run() {
    // GH-1: a workflow that has no run on the most-recent repository runs page
    // gets one `per_page=1` lookup. That response still carries `rel="next"`
    // (pointing at the rest of the run history). Listing workflows must read
    // only the first page and must never walk the whole history.
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    mount_recent_runs(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows/20/runs"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({
                    "total_count": 2,
                    "workflow_runs": [
                        run_json(200, 20, "Release", "completed", Some("success"), "main", "push", "2026-03-02T10:00:00Z")
                    ]
                }))
                .insert_header(
                    "Link",
                    format!(
                        "<{}/repos/acme/widgets/actions/workflows/20/runs?per_page=1&page=2>; rel=\"next\"",
                        server.uri()
                    ),
                ),
        )
        .mount(&server)
        .await;
    // A workflow whose latest run lacks timestamps is hydrated by ID once.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/200"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            200,
            20,
            "Release",
            "completed",
            Some("success"),
            "main",
            "push",
            "2026-03-02T10:00:00Z",
        )))
        .mount(&server)
        .await;

    let out = run_actions(&server, &["workflows", "--json"]);
    assert_ok(&out);
    let v = json_out(&out);
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["last_run_id"], 100);
    assert_eq!(v["items"][1]["last_run_id"], 200);
    assert_eq!(v["items"][1]["last_run_at"], "2026-03-02T10:00:00Z");

    let reqs = server.received_requests().await.unwrap();
    let per_workflow: Vec<_> = reqs
        .iter()
        .filter(|r| r.url.path() == "/repos/acme/widgets/actions/workflows/20/runs")
        .collect();
    assert_eq!(
        per_workflow.len(),
        1,
        "per-workflow runs lookup must read one page only"
    );
    assert!(
        reqs.iter()
            .all(|r| r.url.path() != "/repos/acme/widgets/actions/runs"
                || r.url.query().is_some_and(|q| q.contains("per_page=100"))),
        "recent runs page must not be paginated"
    );
}

#[tokio::test]
async fn cli_workflow_view_and_errors() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    mount_recent_runs(&server).await;

    let out = run_actions(&server, &["workflow", "view", "ci.yml"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Workflow 10"), "{text}");
    assert!(text.contains("CI"), "{text}");
    assert!(text.contains(".github/workflows/ci.yml"), "{text}");
    assert!(text.contains("workflow_dispatch"), "{text}");
    assert!(text.contains("last run:     #100"), "{text}");

    let out = run_actions(&server, &["workflow", "view", "ci.yml", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["workflow"]["id"], 10);
    assert_eq!(
        v["workflow"]["events"],
        json!(["pull_request", "push", "workflow_dispatch"])
    );

    // Unknown workflow → NotFound → exit 2.
    let out = run_actions(&server, &["workflow", "view", "nope.yml"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("nope.yml"), "{}", stderr(&out));
}

#[tokio::test]
async fn cli_workflow_enable_disable_require_confirmation() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    mount_recent_runs(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows/10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(workflow_json(
            10,
            "CI",
            ".github/workflows/ci.yml",
            "active",
        )))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/actions/workflows/10/enable"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/actions/workflows/10/disable"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    // Non-TTY without --yes → exit 2, nothing sent.
    let out = run_actions(&server, &["workflow", "enable", "ci.yml"]);
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("requires explicit confirmation"),
        "{}",
        stderr(&out)
    );
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));

    let out = run_actions(&server, &["workflow", "enable", "ci.yml", "--yes"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("enabled"), "{}", stdout(&out));

    let out = run_actions(
        &server,
        &["workflow", "disable", "ci.yml", "--yes", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["action"], "disable");
    assert_eq!(v["workflow"]["id"], 10);
}

// ===========================================================================
// V4.2 Runs
// ===========================================================================

#[tokio::test]
async fn cli_runs_filters_and_states() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows/10/runs"))
        .and(query_param("branch", "dev"))
        .and(query_param("event", "push"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 3,
            "workflow_runs": [
                run_json(1, 10, "CI", "completed", Some("failure"), "dev", "push", "2026-03-01T10:00:00Z"),
                run_json(2, 10, "CI", "completed", Some("timed_out"), "dev", "push", "2026-03-01T11:00:00Z"),
                run_json(3, 10, "CI", "in_progress", None, "dev", "push", "2026-03-01T12:00:00Z")
            ]
        })))
        .mount(&server)
        .await;

    let out = run_actions(
        &server,
        &[
            "runs",
            "--workflow",
            "ci.yml",
            "--branch",
            "dev",
            "--event",
            "push",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["count"], 3);
    let states: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["state"].as_str().unwrap())
        .collect();
    assert!(states.contains(&"failure"), "{states:?}");
    assert!(states.contains(&"timed_out"), "{states:?}");
    assert!(states.contains(&"in_progress"), "{states:?}");

    // `--status failure` keeps only the failure conclusion.
    let out = run_actions(
        &server,
        &[
            "runs",
            "--workflow",
            "ci.yml",
            "--branch",
            "dev",
            "--event",
            "push",
            "--status",
            "failure",
        ],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Workflow runs in acme/widgets"), "{text}");
    assert!(text.contains("failure"), "{text}");
    assert!(text.contains("dev"), "{text}");
    assert!(text.contains("push"), "{text}");
    assert!(!text.contains('\x1b'), "unexpected ANSI: {text:?}");

    // `--status` accepts all GitHub Actions states.
    for state in [
        "in_progress",
        "queued",
        "timed_out",
        "cancelled",
        "skipped",
        "completed",
    ] {
        let out = run_actions(
            &server,
            &[
                "runs",
                "--workflow",
                "ci.yml",
                "--branch",
                "dev",
                "--event",
                "push",
                "--status",
                state,
                "--json",
            ],
        );
        assert_ok(&out);
    }
    let out = run_actions(&server, &["runs", "--status", "bogus"]);
    assert_exit(&out, 2);
}

#[tokio::test]
async fn cli_runs_page_mode_decodes_envelope_and_reports_next_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .and(query_param("page", "2"))
        .and(query_param("per_page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!(
                        "<{}/repos/acme/widgets/actions/runs?page=3&per_page=2>; rel=\"next\"",
                        server.uri()
                    ),
                )
                .set_body_json(json!({
                    "total_count": 5,
                    "workflow_runs": [
                        run_json(2, 10, "CI", "completed", Some("failure"), "dev", "push", "2026-03-01T11:00:00Z"),
                        run_json(1, 10, "CI", "completed", Some("success"), "dev", "push", "2026-03-01T10:00:00Z")
                    ]
                })),
        )
        .mount(&server)
        .await;

    let out = run_actions(&server, &["runs", "--page", "2", "--limit", "2", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["id"], 2);
    assert_eq!(v["items"][0]["next_page"], 3);
    assert_eq!(v["items"][1]["next_page"], 3);

    let out = run_actions(&server, &["runs", "--page", "2", "--limit", "2"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("--page 3"),
        "expected next page hint: {}",
        stdout(&out)
    );
}

#[tokio::test]
async fn cli_runs_page_with_limit_zero_returns_whole_page_without_hint() {
    let server = MockServer::start().await;
    let runs = json!({
        "total_count": 3,
        "workflow_runs": [
            run_json(3, 10, "CI", "completed", Some("success"), "main", "push", "2026-03-01T12:00:00Z"),
            run_json(2, 10, "CI", "completed", Some("failure"), "main", "push", "2026-03-01T11:00:00Z"),
            run_json(1, 10, "CI", "completed", Some("success"), "main", "push", "2026-03-01T10:00:00Z")
        ]
    });
    // `--limit 0` asks for `per_page=100`; the page still holds three runs.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .and(query_param("page", "2"))
        .and(query_param("per_page", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(runs))
        .mount(&server)
        .await;

    let v = json_out(&run_actions(
        &server,
        &["runs", "--page", "2", "--limit", "0", "--json"],
    ));
    assert_eq!(v["count"], 3);
    assert_eq!(v["items"][0]["id"], 3);
    assert!(v["items"][0]["next_page"].is_null());

    // No `Link` header → the text output carries no `--page` hint.
    let out = run_actions(&server, &["runs", "--page", "2", "--limit", "0"]);
    assert_ok(&out);
    assert!(!stdout(&out).contains("--page 3"), "{}", stdout(&out));
}

#[tokio::test]
async fn cli_run_view_jobs_and_steps() {
    let server = MockServer::start().await;
    mount_run(&server, 100, "completed", Some("failure")).await;
    mount_run_jobs(&server, 100, ci_steps()).await;

    let out = run_actions(&server, &["run", "view", "100"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Run 100"), "{text}");
    assert!(text.contains("failure"), "{text}");
    assert!(text.contains("CI"), "{text}");
    assert!(text.contains("build"), "{text}");
    assert!(text.contains("GitHub Actions 1"), "{text}");
    assert!(text.contains("Checkout"), "{text}");
    assert!(text.contains("cargo test"), "{text}");
    assert!(
        text.contains("https://github.com/acme/widgets/actions/runs/100/job/500"),
        "{text}"
    );

    let out = run_actions(&server, &["run", "view", "100", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["run"]["id"], 100);
    assert_eq!(v["run"]["state"], "failure");
    assert_eq!(v["jobs"][0]["id"], 500);
    assert_eq!(v["jobs"][0]["runner"], "GitHub Actions 1");
    assert_eq!(v["jobs"][0]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(v["jobs"][0]["steps"][1]["state"], "failure");
}

// ===========================================================================
// V4.3 Jobs / logs
// ===========================================================================

#[tokio::test]
async fn cli_jobs_and_job_view() {
    let server = MockServer::start().await;
    mount_run_jobs(&server, 100, ci_steps()).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/500"))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            500,
            100,
            "build",
            "completed",
            Some("failure"),
            "GitHub Actions 1",
            ci_steps(),
        )))
        .mount(&server)
        .await;

    let out = run_actions(&server, &["jobs", "100"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Jobs for run 100"), "{text}");
    assert!(text.contains("build"), "{text}");
    assert!(text.contains("GitHub Actions 1"), "{text}");
    assert!(text.contains("cargo test"), "{text}");
    assert!(
        text.contains("https://github.com/acme/widgets/actions/runs/100/job/500"),
        "{text}"
    );

    let out = run_actions(&server, &["jobs", "100", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["run_id"], 100);
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["steps"].as_array().unwrap().len(), 2);

    let out = run_actions(&server, &["job", "view", "500"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("build"), "{}", stdout(&out));

    let out = run_actions(&server, &["job", "view", "500", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["id"], 500);
    assert_eq!(v["items"][0]["duration_seconds"], 300);
}

async fn mount_job_and_log(server: &MockServer, job_id: u64, log_body: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/actions/jobs/{job_id}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            job_id,
            100,
            "build",
            "completed",
            Some("failure"),
            "GitHub Actions 1",
            ci_steps(),
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/actions/jobs/{job_id}/logs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_string(log_body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn cli_job_logs_slice_grep_output_and_expired() {
    let server = MockServer::start().await;
    let log = "line one\nline two ERROR here\nline three\nline four error again\nline five\n";
    mount_job_and_log(&server, 500, log).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/502"))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            502,
            100,
            "build",
            "completed",
            Some("failure"),
            "GitHub Actions 1",
            ci_steps(),
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/502/logs"))
        .respond_with(err(410, "Gone"))
        .mount(&server)
        .await;

    // Full text output.
    let out = run_actions(&server, &["job", "logs", "500"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Logs for job 500"), "{text}");
    assert!(text.contains("line two ERROR here"), "{text}");

    // `--grep` is case-insensitive and reports matches.
    let out = run_actions(
        &server,
        &["job", "logs", "500", "--grep", "error", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["available"], true);
    assert_eq!(v["matches"], 2);
    assert_eq!(v["line_start"], 2);
    assert_eq!(v["line_end"], 4);
    assert!(v["content"]
        .as_str()
        .unwrap()
        .contains("line four error again"));
    assert!(!v["content"].as_str().unwrap().contains("line one"));

    // `--line` / `--lines` paging.
    let out = run_actions(
        &server,
        &[
            "job", "logs", "500", "--line", "2", "--lines", "2", "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["line_start"], 2);
    assert_eq!(v["line_end"], 3);
    assert_eq!(v["content"], "line two ERROR here\nline three");

    // `--max-bytes` truncation.
    let out = run_actions(
        &server,
        &["job", "logs", "500", "--max-bytes", "8", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["truncated"], true);
    assert_eq!(v["content"], "line one");

    // `--line-numbers` prefixes the text body.
    let out = run_actions(
        &server,
        &[
            "job",
            "logs",
            "500",
            "--line",
            "2",
            "--lines",
            "1",
            "--line-numbers",
        ],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("     2  line two ERROR here"), "{text}");

    // `--output` saves the returned slice to a file inside the workspace.
    let dir = tempfile::tempdir().unwrap();
    let out = run_actions_in(
        dir.path(),
        &server,
        &[
            "job",
            "logs",
            "500",
            "--grep",
            "ERROR",
            "--output",
            "logs/job.log",
            "--json",
        ],
    );
    assert_ok(&out);
    let v = json_out(&out);
    let expected = dir.path().canonicalize().unwrap().join("logs/job.log");
    assert_eq!(v["saved_to"], expected.display().to_string());
    assert_eq!(
        std::fs::read_to_string(&expected).unwrap(),
        "line two ERROR here\nline four error again"
    );

    // SEC-11: `--output` outside the workspace is rejected.
    let out = run_actions_in(
        dir.path(),
        &server,
        &["job", "logs", "500", "--output", "../escape.log"],
    );
    assert_exit(&out, 1);
    assert!(
        stderr(&out).contains("'..' components are not allowed"),
        "{}",
        stderr(&out)
    );
    let outside =
        std::env::temp_dir().join(format!("rtools-actions-escape-{}.log", std::process::id()));
    let out = run_actions_in(
        dir.path(),
        &server,
        &["job", "logs", "500", "--output", outside.to_str().unwrap()],
    );
    assert_exit(&out, 1);
    assert!(
        stderr(&out).contains("absolute paths are not allowed"),
        "{}",
        stderr(&out)
    );
    assert!(!outside.exists());

    // Expired archive (410) is reported, not treated as an error.
    let out = run_actions(&server, &["job", "logs", "502"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("not available"), "{text}");
    let out = run_actions(&server, &["job", "logs", "502", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["available"], false);
    assert_eq!(v["expired"], true);
}

// ===========================================================================
// V4.4 Run management
// ===========================================================================

#[tokio::test]
async fn cli_run_rerun_requires_confirmation_and_handles_in_progress() {
    let server = MockServer::start().await;
    mount_run(&server, 100, "completed", Some("failure")).await;
    mount_run_jobs(&server, 100, ci_steps()).await;
    mount_run(&server, 101, "in_progress", None).await;
    mount_run_jobs(&server, 101, ci_steps()).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/100/rerun"))
        .respond_with(ResponseTemplate::new(201).set_body_json(run_json(
            100,
            10,
            "CI",
            "queued",
            None,
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .expect(2)
        .mount(&server)
        .await;

    // Non-TTY without --yes → exit 2 and no POST.
    let out = run_actions(&server, &["run", "rerun", "100"]);
    assert_exit(&out, 2);
    let err = stderr(&out);
    assert!(err.contains("requires explicit confirmation"), "{err}");
    assert!(err.contains("--yes"), "{err}");
    assert!(err.contains("nothing was changed"), "{err}");
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));

    // In-progress run: rejected locally with a conflict (exit 2) and no POST.
    let out = run_actions(&server, &["run", "rerun", "101", "--yes"]);
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("still in_progress"),
        "{}",
        stderr(&out)
    );

    // With --yes the rerun is accepted.
    let out = run_actions(&server, &["run", "rerun", "100", "--yes"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("rerun requested"), "{text}");
    assert!(text.contains("run 100"), "{text}");

    let out = run_actions(&server, &["run", "rerun", "100", "--yes", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["action"], "rerun");
    assert_eq!(v["status"], "queued");
}

#[tokio::test]
async fn cli_run_rerun_failed_cancel_delete_and_rejections() {
    let server = MockServer::start().await;
    mount_run(&server, 100, "completed", Some("failure")).await;
    mount_run_jobs(&server, 100, ci_steps()).await;
    mount_run(&server, 102, "completed", Some("failure")).await;
    mount_run_jobs(&server, 102, ci_steps()).await;
    Mock::given(method("POST"))
        .and(path(
            "/repos/acme/widgets/actions/runs/100/rerun-failed-jobs",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(run_json(
            100,
            10,
            "CI",
            "queued",
            None,
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/100/cancel"))
        .respond_with(ResponseTemplate::new(202).set_body_json(run_json(
            100,
            10,
            "CI",
            "in_progress",
            None,
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    // GitHub rejects the rerun of run 102 with 409: must not be reported as
    // success.
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/102/rerun"))
        .respond_with(err(409, "This workflow run cannot be rerun"))
        .expect(1)
        .mount(&server)
        .await;

    let out = run_actions(&server, &["run", "rerun-failed", "100", "--yes"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("rerun of failed jobs requested"),
        "{}",
        stdout(&out)
    );

    let out = run_actions(&server, &["run", "cancel", "100", "--yes"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("cancellation requested"),
        "{}",
        stdout(&out)
    );

    let out = run_actions(&server, &["run", "delete", "100", "--yes"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("deleted"), "{}", stdout(&out));

    // Confirmation is required for cancel/delete too.
    let out = run_actions(&server, &["run", "cancel", "100"]);
    assert_exit(&out, 2);
    let out = run_actions(&server, &["run", "delete", "100"]);
    assert_exit(&out, 2);

    // Rejected API request → exit 2, no success output.
    let out = run_actions(&server, &["run", "rerun", "102", "--yes"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("cannot be rerun"), "{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "{}", stdout(&out));
}

// ===========================================================================
// V4.5 Manual trigger
// ===========================================================================

#[tokio::test]
async fn cli_run_trigger_with_inputs_and_validation() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/dev"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/dev",
            "object": { "sha": "abc123", "type": "commit" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/workflows/10/dispatches"))
        .and(body_json(json!({
            "ref": "dev",
            "inputs": { "environment": "staging", "dry_run": true }
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;

    // Without --yes (non-TTY) → exit 2, no POST.
    let out = run_actions(
        &server,
        &[
            "run",
            "trigger",
            "ci.yml",
            "--ref",
            "dev",
            "--input",
            "environment=staging",
        ],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("requires explicit confirmation"),
        "{}",
        stderr(&out)
    );

    // Unknown input shows the available inputs.
    let out = run_actions(
        &server,
        &[
            "run", "trigger", "ci.yml", "--ref", "dev", "--input", "bogus=1", "--yes",
        ],
    );
    assert_exit(&out, 2);
    let err = stderr(&out);
    assert!(err.contains("unknown workflow input"), "{err}");
    assert!(err.contains("environment"), "{err}");
    assert!(err.contains("dry_run"), "{err}");

    // Invalid choice shows the allowed values.
    let out = run_actions(
        &server,
        &[
            "run",
            "trigger",
            "ci.yml",
            "--ref",
            "dev",
            "--input",
            "environment=prod",
            "--yes",
        ],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("allowed: staging, production"),
        "{}",
        stderr(&out)
    );

    // Missing required input.
    let out = run_actions(
        &server,
        &["run", "trigger", "ci.yml", "--ref", "dev", "--yes"],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("missing required workflow input"),
        "{}",
        stderr(&out)
    );

    // Missing --ref.
    let out = run_actions(&server, &["run", "trigger", "ci.yml", "--yes"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("missing --ref"), "{}", stderr(&out));

    // Successful dispatch with a typed boolean input.
    let out = run_actions(
        &server,
        &[
            "run",
            "trigger",
            "ci.yml",
            "--ref",
            "dev",
            "--input",
            "environment=staging",
            "--input",
            "dry_run=true",
            "--yes",
        ],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("dispatched CI"), "{text}");
    assert!(text.contains("on ref dev"), "{text}");
    assert!(text.contains("environment = staging"), "{text}");

    let out = run_actions(
        &server,
        &[
            "run",
            "trigger",
            "ci.yml",
            "--ref",
            "dev",
            "--input",
            "environment=staging",
            "--input",
            "dry_run=true",
            "--yes",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["dispatched"], true);
    assert_eq!(v["workflow_id"], 10);
    assert_eq!(v["ref_name"], "dev");
    assert_eq!(v["inputs"]["dry_run"], true);
}

#[tokio::test]
async fn cli_run_trigger_rejects_missing_ref_and_non_dispatch_workflow() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/dev"))
        .respond_with(err(404, "Not Found"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/dev"))
        .respond_with(err(404, "Not Found"))
        .mount(&server)
        .await;

    let out = run_actions(
        &server,
        &[
            "run",
            "trigger",
            "ci.yml",
            "--ref",
            "dev",
            "--input",
            "environment=staging",
            "--yes",
        ],
    );
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("does not exist"), "{}", stderr(&out));

    let out = run_actions(
        &server,
        &["run", "trigger", "release.yml", "--ref", "dev", "--yes"],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("workflow_dispatch"),
        "{}",
        stderr(&out)
    );
}

// ===========================================================================
// V4.6 Secrets / variables
// ===========================================================================

#[tokio::test]
async fn cli_secrets_list_set_never_echo_value_and_delete() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/secrets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "secrets": [secret_json("API_TOKEN")]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/secrets/public-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(public_key_json()))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/actions/secrets/API_TOKEN"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/secrets/API_TOKEN"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let out = run_actions(&server, &["secrets", "list"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("API_TOKEN"), "{text}");
    assert!(text.contains("never shown"), "{text}");

    let out = run_actions(&server, &["secrets", "list", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["name"], "API_TOKEN");
    assert!(v["items"][0].get("value").is_none());

    let dir = tempfile::tempdir().unwrap();
    let secret_file = dir.path().join("secret.txt");
    let plaintext = "super-secret-value-123";
    std::fs::write(&secret_file, format!("{plaintext}\n")).unwrap();

    // Without --yes (non-TTY) → exit 2, value never printed.
    let out = run_actions_in(
        dir.path(),
        &server,
        &["secrets", "set", "API_TOKEN", "--file", "secret.txt"],
    );
    assert_exit(&out, 2);
    let combined = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!combined.contains(plaintext), "secret leaked: {combined}");
    assert!(
        stderr(&out).contains("requires explicit confirmation"),
        "{}",
        stderr(&out)
    );

    // With --yes the secret is encrypted and uploaded; the value is never
    // echoed back in text or JSON output.
    let out = run_actions_in(
        dir.path(),
        &server,
        &[
            "secrets",
            "set",
            "API_TOKEN",
            "--file",
            "secret.txt",
            "--yes",
        ],
    );
    assert_ok(&out);
    let combined = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!combined.contains(plaintext), "secret leaked: {combined}");
    assert!(stdout(&out).contains("API_TOKEN"), "{}", stdout(&out));

    let out = run_actions_in(
        dir.path(),
        &server,
        &[
            "secrets",
            "set",
            "API_TOKEN",
            "--file",
            "secret.txt",
            "--yes",
            "--json",
        ],
    );
    assert_ok(&out);
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["name"], "API_TOKEN");
    assert!(v.get("value").is_none());
    let combined = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!combined.contains(plaintext), "secret leaked: {combined}");

    // SEC-11: a secret file outside the workspace is rejected before any
    // confirmation/upload and its content is never echoed.
    let outside_dir = tempfile::tempdir().unwrap();
    let outside_file = outside_dir.path().join("outside-secret.txt");
    std::fs::write(&outside_file, format!("{plaintext}\n")).unwrap();
    let out = run_actions_in(
        dir.path(),
        &server,
        &[
            "secrets",
            "set",
            "API_TOKEN",
            "--file",
            outside_file.to_str().unwrap(),
            "--yes",
        ],
    );
    // Same exit code as any other unreadable `--file` (usage error, exit 2).
    assert_exit(&out, 2);
    let combined = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!combined.contains(plaintext), "secret leaked: {combined}");
    assert!(
        combined.contains("outside workspace")
            || combined.contains("absolute paths are not allowed"),
        "{combined}"
    );

    // Delete requires confirmation.
    let out = run_actions(&server, &["secrets", "delete", "API_TOKEN"]);
    assert_exit(&out, 2);
    let out = run_actions(&server, &["secrets", "delete", "API_TOKEN", "--yes"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("deleted"), "{}", stdout(&out));
}

#[tokio::test]
async fn cli_variables_list_set_created_updated_unchanged_delete() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "variables": [
                variable_json("ENVIRONMENT", "staging"),
                variable_json("REGION", "eu")
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables/ENVIRONMENT"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(variable_json("ENVIRONMENT", "staging")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables/REGION"))
        .respond_with(ResponseTemplate::new(200).set_body_json(variable_json("REGION", "eu")))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/actions/variables/REGION"))
        .and(body_json(json!({ "name": "REGION", "value": "us" })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables/NEW_VAR"))
        .respond_with(err(404, "Not Found"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/variables"))
        .and(body_json(json!({ "name": "NEW_VAR", "value": "hello" })))
        .respond_with(ResponseTemplate::new(201))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/variables/ENVIRONMENT"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let out = run_actions(&server, &["variables", "list"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("ENVIRONMENT"), "{text}");
    assert!(text.contains("staging"), "{text}");
    assert!(text.contains("REGION"), "{text}");

    let out = run_actions(&server, &["variables", "list", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["count"], 2);

    // Without --yes → exit 2.
    let out = run_actions(&server, &["variables", "set", "REGION", "us"]);
    assert_exit(&out, 2);

    let out = run_actions(
        &server,
        &[
            "variables",
            "set",
            "ENVIRONMENT",
            "staging",
            "--yes",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["action"], "unchanged");

    let out = run_actions(
        &server,
        &["variables", "set", "REGION", "us", "--yes", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["action"], "updated");

    let out = run_actions(
        &server,
        &["variables", "set", "NEW_VAR", "hello", "--yes", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["action"], "created");

    let out = run_actions(&server, &["variables", "set", "NEW_VAR", "hello", "--yes"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("NEW_VAR"), "{}", stdout(&out));

    let out = run_actions(&server, &["variables", "delete", "ENVIRONMENT"]);
    assert_exit(&out, 2);
    let out = run_actions(
        &server,
        &["variables", "delete", "ENVIRONMENT", "--yes", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["action"], "deleted");

    // Invalid variable name → validation error exit 2.
    let out = run_actions(&server, &["variables", "set", "GITHUB_TOKEN", "x", "--yes"]);
    assert_exit(&out, 2);
}

// ===========================================================================
// V4.7 Diagnostics
// ===========================================================================

#[tokio::test]
async fn cli_diagnose_reports_problems_files_and_diagnosis() {
    let server = MockServer::start().await;
    mount_run(&server, 100, "completed", Some("failure")).await;
    mount_run_jobs(&server, 100, ci_steps()).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/500/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "   Compiling widget v0.1.0\nerror[E0425]: cannot find value `foo` in this scope\n --> src/lib.rs:12:5\n  |\n12 |     foo();\n   |     ^^^ not found in this scope\ntest tests::it_works ... FAILED\nthread 'tests::it_works' panicked at src/main.rs:3:5:\nassertion `left == right` failed\n",
        ))
        .mount(&server)
        .await;

    let out = run_actions(&server, &["diagnose", "100"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("CI diagnosis for run 100"), "{text}");
    assert!(text.contains("workflow:"), "{text}");
    assert!(text.contains("CI"), "{text}");
    assert!(text.contains("conclusion:"), "{text}");
    assert!(text.contains("failure"), "{text}");
    assert!(text.contains("Jobs"), "{text}");
    assert!(text.contains("build"), "{text}");
    assert!(text.contains("Detected problems"), "{text}");
    assert!(text.contains("[ERROR]"), "{text}");
    assert!(text.contains("src/lib.rs:12"), "{text}");
    assert!(text.contains("Suggested investigation files"), "{text}");
    assert!(text.contains("Diagnosis"), "{text}");

    let out = run_actions(&server, &["diagnose", "100", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["run"]["id"], 100);
    assert_eq!(v["run"]["state"], "failure");
    assert_eq!(v["jobs"][0]["name"], "build");
    assert_eq!(v["jobs"][0]["failed_steps"], json!(["cargo test"]));
    assert_eq!(v["jobs"][0]["log_available"], true);
    assert_eq!(v["logs_available"], true);
    assert!(!v["problems"].as_array().unwrap().is_empty());
    let cats: Vec<&str> = v["problems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["category"].as_str().unwrap())
        .collect();
    assert!(cats.contains(&"compile"), "{cats:?}");
    assert!(cats.contains(&"test"), "{cats:?}");
    assert!(cats.contains(&"runtime"), "{cats:?}");
    let files: Vec<&str> = v["suggested_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert!(files.contains(&"src/lib.rs"), "{files:?}");
    assert!(files.contains(&"src/main.rs"), "{files:?}");
    assert!(!v["diagnosis"].as_str().unwrap().is_empty());
    assert!(!v["summary"].as_str().unwrap().is_empty());

    // Deterministic: a second run gives identical JSON.
    let out2 = run_actions(&server, &["diagnose", "100", "--json"]);
    assert_eq!(json_out(&out), json_out(&out2));
}

#[tokio::test]
async fn cli_diagnose_green_run_has_no_problems() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/200"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            200,
            10,
            "CI",
            "completed",
            Some("success"),
            "main",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/200/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "jobs": [job_json(600, 200, "build", "completed", Some("success"), "GitHub Actions 1", vec![])]
        })))
        .mount(&server)
        .await;

    let out = run_actions(&server, &["diagnose", "200", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["run"]["state"], "success");
    assert_eq!(v["problems"], json!([]));
    assert_eq!(v["logs_available"], false);

    let out = run_actions(&server, &["diagnose", "200"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("No problems detected"),
        "{}",
        stdout(&out)
    );
}

// ===========================================================================
// Common: formats, exit codes, repo resolution
// ===========================================================================

#[tokio::test]
async fn cli_rejects_unsupported_formats_and_maps_errors() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    // Error mocks are mounted before the generic runs mock so that wiremock
    // (first match wins) picks them for the runs/secrets/variables calls.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .respond_with(err(401, "Bad credentials"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/secrets"))
        .respond_with(err(403, "Resource not accessible by integration"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables"))
        .respond_with(err(422, "Validation Failed"))
        .mount(&server)
        .await;
    mount_recent_runs(&server).await;

    // Only text and json are supported.
    let out = run_actions(&server, &["workflows", "--format", "csv"]);
    assert_exit(&out, 2);
    let out = run_actions(&server, &["workflows", "--format", "ndjson"]);
    assert_exit(&out, 2);

    // `--format json` and `--pretty` work like `--json`.
    let out = run_actions(&server, &["workflows", "--format", "json", "--pretty"]);
    assert_ok(&out);
    let txt = stdout(&out);
    assert!(txt.contains("\n  \"items\""), "{txt}");
    let v: Value = serde_json::from_str(&txt).unwrap();
    assert_eq!(v["count"], 2);

    // 401 → Unauthorized → exit 1.
    let out = run_actions(&server, &["runs"]);
    assert_exit(&out, 1);
    assert!(stderr(&out).contains("Bad credentials"), "{}", stderr(&out));

    // 403 → exit 1.
    let out = run_actions(&server, &["secrets", "list"]);
    assert_exit(&out, 1);

    // 404 → NotFound → exit 2.
    let out = run_actions(&server, &["run", "view", "999"]);
    assert_exit(&out, 2);

    // 422 → Validation → exit 2.
    let out = run_actions(&server, &["variables", "list"]);
    assert_exit(&out, 2);
}

#[tokio::test]
async fn cli_subcommand_repo_overrides_global_and_remote() {
    let server = MockServer::start().await;
    mount_workflow_list(&server).await;
    mount_workflow_yaml(&server).await;
    mount_recent_runs(&server).await;

    // Subcommand-level `--repo` wins over the global `--repo`.
    let out = Command::new(bin())
        .args([
            "git",
            "actions",
            "workflows",
            "--repo",
            "acme/widgets",
            "--json",
        ])
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
}
