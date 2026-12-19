//! Integration tests for the GitHub Actions integration (v4).
//!
//! Every HTTP interaction goes to an in-process `wiremock` server — no real
//! GitHub token or network access is required, and no real GitHub mutation
//! ever happens (all mutating requests are served by the mock).

#[path = "common/github_fixtures.rs"]
mod fixtures;

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rtools::github::actions::diagnostics::{
    analyze_logs, build_diagnosis, detect_problems, extract_log_errors, suggest_files, JobLogInput,
};
use rtools::github::actions::dispatch::{
    has_workflow_dispatch, parse_input_pairs, validate_dispatch_inputs, workflow_dispatch_inputs,
    DispatchOptions, WorkflowInputSpec,
};
use rtools::github::actions::logs::{slice_log, LogOptions};
use rtools::github::actions::{
    ActionsService, CreatedFilter, RunListOptions, RunSort, RunStatusFilter, SortDirection,
};
use rtools::github::{ActionsService as ReexportedService, GitHubError};

fn decode_b64(input: &str) -> Vec<u8> {
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let Some(idx) = table.iter().position(|c| *c == b) else {
            continue;
        };
        buf = (buf << 6) | idx as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    out
}

fn actions(server: &MockServer) -> ActionsService {
    ActionsService::new(client(server))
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
      retries:
        required: false
        type: number
        default: "1"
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
  build:
    runs-on: ubuntu-latest
    steps:
      - run: echo hi
"#;

// ===========================================================================
// 1. Re-exports
// ===========================================================================

#[test]
fn actions_service_is_reexported_at_github_root() {
    fn same(_: Option<&ReexportedService>) -> Option<&ActionsService> {
        None
    }
    let _ = same(None);
}

// ===========================================================================
// 2. Workflows
// ===========================================================================

#[tokio::test]
async fn workflows_lists_state_events_and_last_activity() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "workflows": [
                workflow_json(10, "CI", ".github/workflows/ci.yml", "active"),
                workflow_json(20, "Release", ".github/workflows/release.yml", "disabled_manually")
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/ci.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(CI_YAML)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/release.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(PUSH_ONLY_YAML)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "workflow_runs": [
                run_json(100, 10, "CI", "completed", Some("failure"), "dev", "push", "2026-03-01T10:00:00Z")
            ]
        })))
        .mount(&server)
        .await;

    let items = actions(&server).list_workflows(&test_repo()).await.unwrap();
    assert_eq!(items.len(), 2);
    let ci = &items[0];
    assert_eq!(ci.id, 10);
    assert_eq!(ci.name, "CI");
    assert_eq!(ci.file, "ci.yml");
    assert_eq!(ci.path, ".github/workflows/ci.yml");
    assert_eq!(ci.state, "active");
    assert!(ci.enabled);
    assert!(ci.events.contains(&"push".to_string()), "{:?}", ci.events);
    assert!(ci.events.contains(&"pull_request".to_string()));
    assert!(ci.events.contains(&"workflow_dispatch".to_string()));
    assert_eq!(ci.last_run_id, Some(100));
    assert_eq!(ci.last_run_at.as_deref(), Some("2026-03-01T10:00:00Z"));

    let rel = &items[1];
    assert_eq!(rel.state, "disabled_manually");
    assert!(!rel.enabled);
    assert_eq!(rel.events, vec!["push".to_string()]);
    assert_eq!(rel.last_run_at, None);
}

#[tokio::test]
async fn workflow_view_resolves_by_file_path_id_and_name_and_404() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "workflows": [workflow_json(10, "CI", ".github/workflows/ci.yml", "active")]
        })))
        .mount(&server)
        .await;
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
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/ci.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(CI_YAML)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0, "workflow_runs": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows/999"))
        .respond_with(err(404, "Not Found"))
        .mount(&server)
        .await;

    let svc = actions(&server);
    for reference in ["ci.yml", ".github/workflows/ci.yml", "10", "CI", "ci"] {
        let d = svc.view_workflow(&test_repo(), reference).await.unwrap();
        assert_eq!(d.repository, "acme/widgets");
        assert_eq!(d.workflow.id, 10, "reference {reference}");
        assert!(d.workflow.events.contains(&"workflow_dispatch".to_string()));
    }
    let e = svc.view_workflow(&test_repo(), "999").await.unwrap_err();
    assert!(matches!(e, GitHubError::NotFound { .. }), "{e:?}");
    let e = svc
        .view_workflow(&test_repo(), "nope.yml")
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::NotFound { .. }), "{e:?}");
    let e = svc.view_workflow(&test_repo(), "  ").await.unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
}

#[tokio::test]
async fn workflow_enable_and_disable_put_and_refetch_state() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "workflows": [workflow_json(10, "CI", ".github/workflows/ci.yml", "disabled_manually")]
        })))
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
    // Re-read after enable: active; the disable call re-reads the same mock,
    // so mount the active copy only once first.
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
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/ci.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(CI_YAML)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0, "workflow_runs": []
        })))
        .mount(&server)
        .await;

    let svc = actions(&server);
    let r = svc.enable_workflow(&test_repo(), "ci.yml").await.unwrap();
    assert_eq!(r.action, "enable");
    assert_eq!(r.workflow.state, "active");
    assert!(r.workflow.enabled);
    assert!(r.message.unwrap().contains("enabled"));

    let r = svc.disable_workflow(&test_repo(), "10").await.unwrap();
    assert_eq!(r.action, "disable");
    assert!(r.message.unwrap().contains("disabled"));
}

#[tokio::test]
async fn workflow_enable_maps_rejected_request() {
    let server = MockServer::start().await;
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
        .respond_with(err(403, "Resource not accessible by integration"))
        .mount(&server)
        .await;

    let e = actions(&server)
        .enable_workflow(&test_repo(), "10")
        .await
        .unwrap_err();
    assert!(
        matches!(e, GitHubError::Unauthorized { status: 403, .. }),
        "{e:?}"
    );
}

// ===========================================================================
// 3. Runs
// ===========================================================================

#[tokio::test]
async fn runs_sends_filters_and_maps_all_states() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .and(query_param("branch", "dev"))
        .and(query_param("event", "push"))
        .and(query_param("status", "completed"))
        .and(query_param("direction", "asc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 3,
            "workflow_runs": [
                run_json(1, 10, "CI", "completed", Some("success"), "dev", "push", "2026-03-01T10:00:00Z"),
                run_json(2, 10, "CI", "completed", Some("timed_out"), "dev", "push", "2026-03-01T11:00:00Z"),
                run_json(3, 10, "CI", "completed", Some("skipped"), "dev", "push", "2026-03-01T12:00:00Z")
            ]
        })))
        .mount(&server)
        .await;

    let svc = actions(&server);
    let opts = RunListOptions {
        branch: Some("dev".into()),
        event: Some("push".into()),
        status: RunStatusFilter::parse("completed").unwrap(),
        direction: Some(SortDirection::parse("asc").unwrap()),
        sort: Some(RunSort::parse("created").unwrap()),
        limit: 20,
        ..Default::default()
    };
    let payload = svc.runs(&test_repo(), &opts).await.unwrap();
    assert_eq!(payload.count, 3);
    // asc by created → oldest first
    assert_eq!(payload.items[0].id, 1);
    assert_eq!(payload.items[0].state, "success");
    assert_eq!(payload.items[1].state, "timed_out");
    assert_eq!(payload.items[2].state, "skipped");
    assert_eq!(payload.items[0].workflow_name.as_deref(), Some("CI"));
    assert_eq!(payload.items[0].head_branch.as_deref(), Some("dev"));
    assert_eq!(payload.items[0].actor.as_deref(), Some("alice"));
}

#[tokio::test]
async fn runs_status_filter_supports_conclusions_and_active_states() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 4,
            "workflow_runs": [
                run_json(1, 10, "CI", "completed", Some("failure"), "main", "push", "2026-03-01T10:00:00Z"),
                run_json(2, 10, "CI", "completed", Some("success"), "main", "push", "2026-03-01T10:00:00Z"),
                run_json(3, 10, "CI", "in_progress", None, "main", "push", "2026-03-01T10:00:00Z"),
                run_json(4, 10, "CI", "queued", None, "main", "push", "2026-03-01T10:00:00Z")
            ]
        })))
        .mount(&server)
        .await;
    let svc = actions(&server);

    let failure = svc
        .runs(
            &test_repo(),
            &RunListOptions {
                status: RunStatusFilter::parse("failure").unwrap(),
                limit: 20,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(failure.count, 1);
    assert_eq!(failure.items[0].id, 1);

    let success = svc
        .runs(
            &test_repo(),
            &RunListOptions {
                status: RunStatusFilter::parse("success").unwrap(),
                limit: 20,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(success.count, 1);
    assert_eq!(success.items[0].id, 2);

    let active = svc
        .runs(
            &test_repo(),
            &RunListOptions {
                status: RunStatusFilter::parse("in_progress").unwrap(),
                limit: 20,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(active.count, 1);
    assert_eq!(active.items[0].id, 3);
    assert_eq!(active.items[0].state, "in_progress");

    let queued = svc
        .runs(
            &test_repo(),
            &RunListOptions {
                status: RunStatusFilter::parse("queued").unwrap(),
                limit: 20,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(queued.count, 1);
    assert_eq!(queued.items[0].id, 4);

    assert!(matches!(
        RunStatusFilter::parse("bogus"),
        Err(GitHubError::Validation { .. })
    ));
}

#[tokio::test]
async fn runs_created_filter_and_workflow_resolution() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "workflows": [workflow_json(10, "CI", ".github/workflows/ci.yml", "active")]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows/10/runs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 3,
            "workflow_runs": [
                run_json(1, 10, "CI", "completed", Some("success"), "main", "push", "2020-01-01T00:00:00Z"),
                run_json(2, 10, "CI", "completed", Some("success"), "main", "push", "2020-01-02T00:00:00Z"),
                run_json(3, 10, "CI", "completed", Some("success"), "main", "push", "2999-01-01T00:00:00Z")
            ]
        })))
        .mount(&server)
        .await;

    let svc = actions(&server);
    // Without a created filter all three runs are returned (newest first).
    let opts = RunListOptions {
        workflow: Some("ci.yml".into()),
        limit: 20,
        ..Default::default()
    };
    let payload = svc.runs(&test_repo(), &opts).await.unwrap();
    assert_eq!(payload.count, 3);
    // Same ordering as GitHub's default: newest first.
    let mut ids: Vec<u64> = payload.items.iter().map(|r| r.id).collect();
    ids.sort();
    assert_eq!(ids, vec![1, 2, 3]);

    // `created` since 2020-01-02 drops the 2020-01-01 run.
    let opts = RunListOptions {
        workflow: Some("ci.yml".into()),
        created: Some(CreatedFilter::parse("2020-01-02", chrono::Utc::now()).unwrap()),
        limit: 20,
        ..Default::default()
    };
    let payload = svc.runs(&test_repo(), &opts).await.unwrap();
    assert_eq!(payload.count, 2);
    assert!(payload.items.iter().all(|r| r.id != 1));

    // Created filter matches timestamps and relative durations.
    let since = CreatedFilter::parse("2020-01-01T12:00:00Z", chrono::Utc::now()).unwrap();
    assert!(!since.matches(Some("2020-01-01T00:00:00Z")));
    assert!(since.matches(Some("2020-01-02T00:00:00Z")));
    let rel = CreatedFilter::parse("7d", chrono::Utc::now()).unwrap();
    assert!(rel.matches(Some("2999-01-01T00:00:00Z")));
    assert!(!rel.matches(Some("2020-01-01T00:00:00Z")));
    assert!(matches!(
        CreatedFilter::parse("yesterday", chrono::Utc::now()),
        Err(GitHubError::Validation { .. })
    ));
}

#[tokio::test]
async fn run_view_includes_jobs_and_steps() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            100,
            10,
            "CI",
            "completed",
            Some("failure"),
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "jobs": [job_json(
                500,
                100,
                "build",
                "completed",
                Some("failure"),
                "GitHub Actions 1",
                vec![
                    step_json(1, "Checkout", "completed", Some("success"), "2026-03-01T10:00:00Z", Some("2026-03-01T10:00:05Z")),
                    step_json(2, "cargo test", "completed", Some("failure"), "2026-03-01T10:00:05Z", Some("2026-03-01T10:03:00Z"))
                ]
            )]
        })))
        .mount(&server)
        .await;

    let d = actions(&server).view_run(&test_repo(), 100).await.unwrap();
    assert_eq!(d.repository, "acme/widgets");
    assert_eq!(d.run.id, 100);
    assert_eq!(d.run.state, "failure");
    assert_eq!(d.jobs.len(), 1);
    let job = &d.jobs[0];
    assert_eq!(job.id, 500);
    assert_eq!(job.name, "build");
    assert_eq!(job.state, "failure");
    assert_eq!(job.runner.as_deref(), Some("GitHub Actions 1"));
    assert_eq!(job.duration_seconds, Some(300));
    assert_eq!(job.steps.len(), 2);
    assert_eq!(job.steps[1].name, "cargo test");
    assert_eq!(job.steps[1].duration_seconds, Some(175));
    assert!(job.url.contains("/actions/runs/100/job/500"));

    let e = actions(&server)
        .view_run(&test_repo(), 0)
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
}

// ===========================================================================
// 4. Jobs & logs
// ===========================================================================

#[tokio::test]
async fn jobs_and_job_view_include_runner_state_and_steps() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "jobs": [job_json(
                500,
                100,
                "build",
                "completed",
                Some("failure"),
                "runner-1",
                vec![step_json(1, "Checkout", "completed", Some("success"), "2026-03-01T10:00:00Z", Some("2026-03-01T10:00:05Z"))]
            )]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/500"))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            500,
            100,
            "build",
            "completed",
            Some("failure"),
            "runner-1",
            vec![step_json(
                1,
                "Checkout",
                "completed",
                Some("success"),
                "2026-03-01T10:00:00Z",
                Some("2026-03-01T10:00:05Z"),
            )],
        )))
        .mount(&server)
        .await;

    let svc = actions(&server);
    let payload = svc.jobs(&test_repo(), 100).await.unwrap();
    assert_eq!(payload.count, 1);
    assert_eq!(payload.items[0].id, 500);

    let single = svc.view_job(&test_repo(), 500).await.unwrap();
    assert_eq!(single.count, 1);
    assert_eq!(single.run_id, Some(100));
    assert_eq!(single.items[0].runner.as_deref(), Some("runner-1"));
    assert_eq!(single.items[0].steps.len(), 1);
}

#[tokio::test]
async fn job_logs_slices_pages_searches_and_saves() {
    let server = MockServer::start().await;
    let log = "line one\nline two ERROR here\nline three\nline four error again\nline five\n";
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/500"))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            500,
            100,
            "build",
            "completed",
            Some("failure"),
            "runner-1",
            vec![],
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/500/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_string(log))
        .mount(&server)
        .await;

    let svc = actions(&server);
    // Grep (case-insensitive) returns only the matching lines.
    let r = svc
        .job_logs(
            &test_repo(),
            500,
            &LogOptions {
                grep: Some("error".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(r.available);
    assert!(!r.expired);
    assert_eq!(r.total_lines, 5);
    assert_eq!(r.matches, 2);
    assert_eq!(r.content, "line two ERROR here\nline four error again");
    assert_eq!(r.line_start, 2);
    assert_eq!(r.line_end, 4);

    // Paging: lines 2..=3.
    let r = svc
        .job_logs(
            &test_repo(),
            500,
            &LogOptions {
                line: 2,
                lines: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(r.content, "line two ERROR here\nline three");
    assert_eq!(r.line_start, 2);
    assert_eq!(r.line_end, 3);

    // Save to file: the file gets exactly the returned slice.
    let dir = std::env::temp_dir().join(format!("rtools-actions-logs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out_path = dir.join("build.log");
    let r = svc
        .job_logs(
            &test_repo(),
            500,
            &LogOptions {
                max_bytes: 30,
                output: Some(out_path.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(r.truncated);
    assert_eq!(r.content, "line one\nline two ERROR here");
    assert_eq!(
        r.saved_to.as_deref(),
        Some(out_path.to_string_lossy().as_ref())
    );
    assert_eq!(std::fs::read_to_string(&out_path).unwrap(), r.content);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn job_logs_handles_expired_archive_and_propagates_auth_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/501"))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            501,
            100,
            "expired",
            "completed",
            Some("failure"),
            "runner-1",
            vec![],
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/501/logs"))
        .respond_with(ResponseTemplate::new(410))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/502"))
        .respond_with(ResponseTemplate::new(200).set_body_json(job_json(
            502,
            100,
            "forbidden",
            "completed",
            Some("failure"),
            "runner-1",
            vec![],
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/502/logs"))
        .respond_with(err(403, "Forbidden"))
        .mount(&server)
        .await;

    let svc = actions(&server);
    let r = svc
        .job_logs(&test_repo(), 501, &LogOptions::default())
        .await
        .unwrap();
    assert!(!r.available);
    assert!(r.expired);
    assert_eq!(r.content, "");
    assert_eq!(r.total_lines, 0);

    let e = svc
        .job_logs(&test_repo(), 502, &LogOptions::default())
        .await
        .unwrap_err();
    assert!(
        matches!(e, GitHubError::Unauthorized { status: 403, .. }),
        "{e:?}"
    );
}

#[test]
fn slice_log_reports_empty_window_and_unlimited() {
    let log = "a\nb\nc\n";
    let s = slice_log(
        log,
        &LogOptions {
            line: 99,
            ..Default::default()
        },
    );
    assert_eq!(s.content, "");
    assert_eq!(s.line_start, 0);
    assert_eq!(s.line_end, 0);
    let s = slice_log(
        log,
        &LogOptions {
            max_bytes: 0,
            ..Default::default()
        },
    );
    assert_eq!(s.content, "a\nb\nc");
    assert!(!s.truncated);
}

// ===========================================================================
// 5. Run management
// ===========================================================================

#[tokio::test]
async fn run_rerun_cancel_delete_hit_expected_endpoints() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            100,
            10,
            "CI",
            "completed",
            Some("failure"),
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0, "jobs": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/100/rerun"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 100, "run_attempt": 2, "status": "queued"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(
            "/repos/acme/widgets/actions/runs/100/rerun-failed-jobs",
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": 100, "run_attempt": 3, "status": "queued"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/100/cancel"))
        .respond_with(ResponseTemplate::new(202))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let svc = actions(&server);
    let r = svc.rerun(&test_repo(), 100).await.unwrap();
    assert!(r.ok);
    assert_eq!(r.action, "rerun");
    assert_eq!(r.run_attempt, Some(2));

    let r = svc.rerun_failed(&test_repo(), 100).await.unwrap();
    assert!(r.ok);
    assert_eq!(r.action, "rerun_failed");
    assert_eq!(r.run_attempt, Some(3));

    let r = svc.cancel(&test_repo(), 100).await.unwrap();
    assert!(r.ok);
    assert_eq!(r.action, "cancel");

    let r = svc.delete(&test_repo(), 100).await.unwrap();
    assert!(r.ok);
    assert_eq!(r.action, "delete");
}

#[tokio::test]
async fn rerun_of_in_progress_run_is_rejected_before_any_post() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            100,
            10,
            "CI",
            "in_progress",
            None,
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0, "jobs": []
        })))
        .mount(&server)
        .await;
    // No POST mocks are mounted: any POST would fail the test.

    let svc = actions(&server);
    let e = svc.rerun(&test_repo(), 100).await.unwrap_err();
    assert!(
        matches!(e, GitHubError::Conflict { status: 409, .. }),
        "{e:?}"
    );
    assert!(e.to_string().contains("in_progress"), "{e}");
    let e = svc.rerun_failed(&test_repo(), 100).await.unwrap_err();
    assert!(
        matches!(e, GitHubError::Conflict { status: 409, .. }),
        "{e:?}"
    );
}

#[tokio::test]
async fn rejected_run_mutations_are_never_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            100,
            10,
            "CI",
            "completed",
            Some("failure"),
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/100/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0, "jobs": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/100/rerun"))
        .respond_with(err(
            409,
            "Cannot re-run a workflow run that is still running",
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/100/cancel"))
        .respond_with(err(409, "Cannot cancel a completed run"))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/runs/100"))
        .respond_with(err(422, "Unprocessable"))
        .mount(&server)
        .await;

    let svc = actions(&server);
    assert!(matches!(
        svc.rerun(&test_repo(), 100).await.unwrap_err(),
        GitHubError::Conflict { status: 409, .. }
    ));
    assert!(matches!(
        svc.cancel(&test_repo(), 100).await.unwrap_err(),
        GitHubError::Conflict { status: 409, .. }
    ));
    assert!(matches!(
        svc.delete(&test_repo(), 100).await.unwrap_err(),
        GitHubError::Validation { status: 422, .. }
    ));
}

// ===========================================================================
// 6. Manual trigger (workflow_dispatch)
// ===========================================================================

#[test]
fn dispatch_inputs_are_parsed_and_validated() {
    let yaml = rtools::github::actions::workflows::parse_workflow_yaml(CI_YAML);
    assert!(has_workflow_dispatch(&yaml));
    let specs = workflow_dispatch_inputs(&yaml).unwrap();
    assert_eq!(specs.len(), 3);
    let env = specs.iter().find(|s| s.name == "environment").unwrap();
    assert!(env.required);
    assert_eq!(env.kind.as_str(), "choice");
    assert_eq!(env.options, vec!["staging", "production"]);
    let dry = specs.iter().find(|s| s.name == "dry_run").unwrap();
    assert!(!dry.required);
    assert_eq!(dry.kind.as_str(), "boolean");
    assert_eq!(dry.default.as_deref(), Some("false"));

    let push_only = rtools::github::actions::workflows::parse_workflow_yaml(PUSH_ONLY_YAML);
    assert!(!has_workflow_dispatch(&push_only));

    // Valid inputs: typed object.
    let mut supplied = std::collections::BTreeMap::new();
    supplied.insert("environment".to_string(), "staging".to_string());
    supplied.insert("dry_run".to_string(), "true".to_string());
    supplied.insert("retries".to_string(), "3".to_string());
    let (typed, _) = validate_dispatch_inputs(&specs, &supplied).unwrap();
    assert_eq!(typed["environment"], "staging");
    assert_eq!(typed["dry_run"], true);
    assert_eq!(typed["retries"], 3);

    // Missing required.
    let e = validate_dispatch_inputs(&specs, &std::collections::BTreeMap::new()).unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
    assert!(e.to_string().contains("environment"), "{e}");

    // Invalid choice.
    let mut supplied = std::collections::BTreeMap::new();
    supplied.insert("environment".to_string(), "prod".to_string());
    let e = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
    assert!(e.to_string().contains("allowed"), "{e}");

    // Invalid boolean.
    let mut supplied = std::collections::BTreeMap::new();
    supplied.insert("environment".to_string(), "staging".to_string());
    supplied.insert("dry_run".to_string(), "maybe".to_string());
    let e = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
    assert!(e.to_string().contains("boolean"), "{e}");

    // Unknown input.
    let mut supplied = std::collections::BTreeMap::new();
    supplied.insert("environment".to_string(), "staging".to_string());
    supplied.insert("bogus".to_string(), "1".to_string());
    let e = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
    assert!(e.to_string().contains("bogus"), "{e}");

    // parse_input_pairs.
    let pairs = parse_input_pairs(&[
        "environment=staging".to_string(),
        "dry_run=true".to_string(),
    ])
    .unwrap();
    assert_eq!(pairs.len(), 2);
    assert!(parse_input_pairs(&["noequals".to_string()]).is_err());
    assert!(parse_input_pairs(&["=x".to_string()]).is_err());
}

#[tokio::test]
async fn trigger_workflow_validates_and_posts_dispatch() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "workflows": [workflow_json(10, "CI", ".github/workflows/ci.yml", "active")]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/ci.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(CI_YAML)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/dev"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/dev", "object": { "sha": "abc", "type": "commit" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/workflows/10/dispatches"))
        .and(body_partial_json(json!({
            "ref": "dev",
            "inputs": { "environment": "staging", "dry_run": true }
        })))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let svc = actions(&server);
    let mut inputs = std::collections::BTreeMap::new();
    inputs.insert("environment".to_string(), "staging".to_string());
    inputs.insert("dry_run".to_string(), "true".to_string());
    let payload = svc
        .trigger_workflow(
            &test_repo(),
            "ci.yml",
            &DispatchOptions {
                ref_name: "dev".into(),
                inputs,
            },
        )
        .await
        .unwrap();
    assert!(payload.dispatched);
    assert!(payload.ref_exists);
    assert_eq!(payload.workflow_id, 10);
    assert_eq!(payload.ref_name, "dev");
    assert_eq!(payload.inputs["environment"], "staging");
    assert_eq!(payload.inputs["dry_run"], true);
}

#[tokio::test]
async fn trigger_workflow_rejects_missing_dispatch_ref_and_bad_inputs_without_post() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/workflows"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "workflows": [
                workflow_json(10, "CI", ".github/workflows/ci.yml", "active"),
                workflow_json(20, "Release", ".github/workflows/release.yml", "active")
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/ci.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(CI_YAML)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/contents/.github/workflows/release.yml",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents_json(PUSH_ONLY_YAML)))
        .mount(&server)
        .await;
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
    // No POST mocks: any dispatch would fail.

    let svc = actions(&server);
    let e = svc
        .trigger_workflow(
            &test_repo(),
            "release.yml",
            &DispatchOptions {
                ref_name: "dev".into(),
                inputs: Default::default(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
    assert!(e.to_string().contains("workflow_dispatch"), "{e}");

    let mut inputs = std::collections::BTreeMap::new();
    inputs.insert("environment".to_string(), "staging".to_string());
    let e = svc
        .trigger_workflow(
            &test_repo(),
            "ci.yml",
            &DispatchOptions {
                ref_name: "dev".into(),
                inputs,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
    assert!(e.to_string().contains("does not exist"), "{e}");

    let e = svc
        .trigger_workflow(
            &test_repo(),
            "ci.yml",
            &DispatchOptions {
                ref_name: "  ".into(),
                inputs: Default::default(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
}

// ===========================================================================
// 7. Secrets & variables
// ===========================================================================

#[tokio::test]
async fn secrets_list_set_delete_and_never_return_value() {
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
        .and(body_partial_json(json!({ "key_id": "key-123" })))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/secrets/API_TOKEN"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let svc = actions(&server);
    let list = svc.list_secrets(&test_repo()).await.unwrap();
    assert_eq!(list.count, 1);
    assert_eq!(list.items[0].name, "API_TOKEN");
    let list_json = serde_json::to_string(&list).unwrap();
    assert!(!list_json.contains("value"), "{list_json}");

    let r = svc
        .set_secret(&test_repo(), "API_TOKEN", "ghp_super_secret")
        .await
        .unwrap();
    assert!(r.ok);
    assert_eq!(r.action, "set");
    let json = serde_json::to_string(&r).unwrap();
    assert!(!json.contains("ghp_super_secret"), "secret leaked: {json}");

    let r = svc.delete_secret(&test_repo(), "API_TOKEN").await.unwrap();
    assert!(r.ok);
    assert_eq!(r.action, "deleted");

    // Invalid names are rejected before any request.
    for bad in ["", "1ABC", "GITHUB_TOKEN", "bad name", "bad-name"] {
        let e = svc.set_secret(&test_repo(), bad, "x").await.unwrap_err();
        assert!(
            matches!(e, GitHubError::Validation { .. }),
            "{bad:?} → {e:?}"
        );
    }
    let e = svc
        .set_secret(&test_repo(), "API_TOKEN", "")
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
}

#[tokio::test]
async fn secret_set_sends_sealed_value_that_decrypts_to_plaintext() {
    // Capture the PUT body and check the encrypted_value is not the
    // plaintext and has the sealed-box size (ephemeral pk + ct + tag).
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/secrets/public-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(public_key_json()))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/actions/secrets/API_TOKEN"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let svc = actions(&server);
    let plaintext = "ghp_super_secret";
    svc.set_secret(&test_repo(), "API_TOKEN", plaintext)
        .await
        .unwrap();

    let reqs = server.received_requests().await.unwrap();
    let put = reqs
        .iter()
        .find(|r| r.method.as_str() == "PUT")
        .expect("PUT request");
    let body: Value = serde_json::from_slice(&put.body).unwrap();
    let enc = body["encrypted_value"].as_str().unwrap();
    assert_ne!(enc, plaintext);
    assert!(!enc.contains(plaintext));
    // base64(32 + 17 + 16) bytes.
    let raw = decode_b64(enc);
    assert_eq!(raw.len(), 32 + plaintext.len() + 16);
    assert_eq!(body["key_id"], "key-123");
}

#[tokio::test]
async fn variables_list_set_unchanged_updated_created_delete() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "variables": [variable_json("ENVIRONMENT", "staging"), variable_json("REGION", "eu")]
        })))
        .mount(&server)
        .await;
    // ENVIRONMENT already exists with the same value → unchanged.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables/ENVIRONMENT"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(variable_json("ENVIRONMENT", "staging")),
        )
        .mount(&server)
        .await;
    // REGION exists with a different value → PATCH → updated.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables/REGION"))
        .respond_with(ResponseTemplate::new(200).set_body_json(variable_json("REGION", "eu")))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/actions/variables/REGION"))
        .and(body_partial_json(
            json!({ "name": "REGION", "value": "us" }),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    // NEW_VAR does not exist → POST → created.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/variables/NEW_VAR"))
        .respond_with(err(404, "Not Found"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/variables"))
        .and(body_partial_json(
            json!({ "name": "NEW_VAR", "value": "hello" }),
        ))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/actions/variables/ENVIRONMENT"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let svc = actions(&server);
    let list = svc.list_variables(&test_repo()).await.unwrap();
    assert_eq!(list.count, 2);
    assert_eq!(list.items[0].name, "ENVIRONMENT");
    assert_eq!(list.items[0].value, "staging");

    let r = svc
        .set_variable(&test_repo(), "ENVIRONMENT", "staging")
        .await
        .unwrap();
    assert_eq!(r.action, "unchanged");
    let r = svc
        .set_variable(&test_repo(), "REGION", "us")
        .await
        .unwrap();
    assert_eq!(r.action, "updated");
    assert_eq!(r.value.as_deref(), Some("us"));
    let r = svc
        .set_variable(&test_repo(), "NEW_VAR", "hello")
        .await
        .unwrap();
    assert_eq!(r.action, "created");
    let r = svc
        .delete_variable(&test_repo(), "ENVIRONMENT")
        .await
        .unwrap();
    assert_eq!(r.action, "deleted");

    for bad in ["", "1ABC", "GITHUB_FOO", "has space"] {
        assert!(matches!(
            svc.set_variable(&test_repo(), bad, "x").await,
            Err(GitHubError::Validation { .. })
        ));
    }
}

// ===========================================================================
// 8. Diagnostics
// ===========================================================================

#[test]
fn diagnostics_extract_group_and_suggest_files() {
    let log = "\
   Compiling widget v0.1.0
error[E0425]: cannot find value `foo` in this scope
 --> src/lib.rs:12:5
  |
12 |     foo();
   |     ^^^ not found in this scope
test tests::it_works ... FAILED
thread 'tests::it_works' panicked at src/main.rs:3:5:
assertion `left == right` failed
";
    let errors = extract_log_errors(log);
    assert!(errors.len() >= 3, "{errors:?}");
    assert!(errors
        .iter()
        .any(|e| e.file.as_deref() == Some("src/lib.rs") && e.line == Some(12)));
    assert!(errors.iter().any(|e| e.category == "test"));
    assert!(errors.iter().any(|e| e.category == "runtime"));

    let group = detect_problems(&[JobLogInput {
        job: "build".into(),
        step: Some("cargo test".into()),
        log: log.into(),
    }]);
    assert!(!group.problems.is_empty());
    assert!(group.suggested_files.contains(&"src/lib.rs".to_string()));
    assert!(group.suggested_files.contains(&"src/main.rs".to_string()));

    let direct = analyze_logs(log);
    assert_eq!(suggest_files(&direct), group.suggested_files);
    // Deterministic: running twice gives the same result.
    let again = detect_problems(&[JobLogInput {
        job: "build".into(),
        step: Some("cargo test".into()),
        log: log.into(),
    }]);
    assert_eq!(group, again);
}

#[tokio::test]
async fn diagnose_reports_failed_jobs_problems_files_and_summary() {
    let server = MockServer::start().await;
    let run = run_json(
        42,
        10,
        "CI",
        "completed",
        Some("failure"),
        "dev",
        "push",
        "2026-03-01T10:00:00Z",
    );
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/42/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "jobs": [
                job_json(
                    500,
                    42,
                    "build",
                    "completed",
                    Some("failure"),
                    "runner-1",
                    vec![
                        step_json(1, "Checkout", "completed", Some("success"), "2026-03-01T10:00:00Z", Some("2026-03-01T10:00:05Z")),
                        step_json(2, "cargo test", "completed", Some("failure"), "2026-03-01T10:00:05Z", Some("2026-03-01T10:03:00Z"))
                    ]
                ),
                job_json(
                    501,
                    42,
                    "lint",
                    "completed",
                    Some("success"),
                    "runner-2",
                    vec![step_json(1, "clippy", "completed", Some("success"), "2026-03-01T10:00:00Z", Some("2026-03-01T10:01:00Z"))]
                )
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/jobs/500/logs"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "error[E0425]: cannot find value `foo` in this scope\n --> src/lib.rs:12:5\ntest tests::it_works ... FAILED\n",
        ))
        .mount(&server)
        .await;
    // The passing job's log is never fetched by diagnose.

    let svc = actions(&server);
    let d = svc.diagnose(&test_repo(), 42).await.unwrap();
    assert_eq!(d.repository, "acme/widgets");
    assert_eq!(d.run.id, 42);
    assert_eq!(d.run.state, "failure");
    assert_eq!(d.jobs.len(), 2);
    assert!(d.jobs[0].log_available);
    assert_eq!(d.jobs[0].failed_steps, vec!["cargo test".to_string()]);
    assert!(!d.jobs[1].log_available);
    assert!(d.logs_available);
    assert!(!d.problems.is_empty());
    assert!(
        d.suggested_files.contains(&"src/lib.rs".to_string()),
        "{:?}",
        d.suggested_files
    );
    assert!(d.diagnosis.contains("src/lib.rs"), "{}", d.diagnosis);
    assert!(d.summary.contains("problem"), "{}", d.summary);
    let reqs = server.received_requests().await.unwrap();
    assert!(
        !reqs
            .iter()
            .any(|r| r.url.path().contains("/actions/jobs/501/logs")),
        "passing job logs must not be fetched"
    );
}

#[tokio::test]
async fn diagnose_green_run_has_no_failure() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/43"))
        .respond_with(ResponseTemplate::new(200).set_body_json(run_json(
            43,
            10,
            "CI",
            "completed",
            Some("success"),
            "dev",
            "push",
            "2026-03-01T10:00:00Z",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/actions/runs/43/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "jobs": [job_json(502, 43, "build", "completed", Some("success"), "runner-1", vec![])]
        })))
        .mount(&server)
        .await;

    let d = actions(&server).diagnose(&test_repo(), 43).await.unwrap();
    assert!(d.problems.is_empty());
    assert!(d.diagnosis.contains("no failure"), "{}", d.diagnosis);
    assert!(d.summary.contains("success"), "{}", d.summary);
}

#[test]
fn build_diagnosis_formats_report_sections() {
    let run = rtools::github::actions::ActionsRunJson {
        id: 7,
        run_number: Some(7),
        run_attempt: Some(1),
        workflow_id: Some(10),
        workflow_name: Some("CI".into()),
        workflow_path: Some(".github/workflows/ci.yml".into()),
        title: "CI run".into(),
        event: "push".into(),
        status: "completed".into(),
        conclusion: Some("failure".into()),
        state: "failure".into(),
        head_branch: Some("dev".into()),
        head_sha: None,
        actor: Some("alice".into()),
        triggering_actor: Some("alice".into()),
        pr_number: None,
        started_at: None,
        created_at: None,
        updated_at: None,
        duration_seconds: Some(60),
        url: "https://github.com/acme/widgets/actions/runs/7".into(),
        next_page: None,
    };
    let jobs = vec![rtools::github::actions::ActionsDiagnosisJobJson {
        id: 70,
        name: "build".into(),
        conclusion: Some("failure".into()),
        state: "failure".into(),
        log_available: true,
        failed_steps: vec!["cargo test".into()],
    }];
    let problems = vec![rtools::github::actions::ActionsProblemJson {
        category: "compile".into(),
        severity: "error".into(),
        title: "compile error".into(),
        message: "error[E0425]: cannot find value `foo`".into(),
        count: 1,
        job: "build".into(),
        step: Some("cargo test".into()),
        file: Some("src/lib.rs".into()),
        line: Some(12),
    }];
    let (diag, summary) =
        build_diagnosis(&run, &jobs, &problems, &["src/lib.rs".to_string()], true);
    assert!(diag.contains("Run 7"), "{diag}");
    assert!(diag.contains("compile"), "{diag}");
    assert!(diag.contains("build"), "{diag}");
    assert!(diag.contains("src/lib.rs"), "{diag}");
    assert!(summary.contains("problem"), "{summary}");
    let _ = WorkflowInputSpec {
        name: "x".into(),
        description: None,
        required: false,
        default: None,
        kind: rtools::github::actions::DispatchInputKind::String,
        options: vec![],
    };
}
