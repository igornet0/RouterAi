//! Additional CLI end-to-end tests for `rtools git issue`.
//!
//! Complements `tests/github_issues.rs` with text output, JSON shape and
//! exit-code coverage for the remaining subcommands. Every HTTP request goes
//! to an in-process `wiremock` server.

#[path = "common/github_fixtures.rs"]
mod fixtures;

use std::process::Command;

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run_issue(server: &MockServer, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.arg("git").arg("issue").args(args);
    cmd.arg("--repo").arg("acme/widgets");
    cmd.arg("--api-url").arg(server.uri());
    cmd.env("GITHUB_TOKEN", "test-token");
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    cmd.env("NO_COLOR", "1");
    cmd.output().unwrap()
}

/// Like [`run_issue`] but with `--workspace <dir>` so workspace-relative
/// `--body-file`/`--file` paths resolve inside an isolated temp directory.
fn run_issue_in(
    workspace: &std::path::Path,
    server: &MockServer,
    args: &[&str],
) -> std::process::Output {
    let mut full = args.to_vec();
    let ws = workspace.to_str().unwrap();
    full.extend_from_slice(&["--workspace", ws]);
    run_issue(server, &full)
}

async fn mount_list_empty(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn cli_list_text_output_has_table_header() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            1,
            "open",
            "First issue"
        )])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["list"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("#1") || stdout.contains("1"), "{stdout}");
    assert!(stdout.contains("First issue"), "{stdout}");
    assert!(stdout.contains("OPEN"), "{stdout}");
    assert!(stdout.contains("@alice"), "{stdout}");
    // Plain text output must not contain ANSI escape sequences.
    assert!(!stdout.contains('\x1b'), "unexpected ANSI in {stdout:?}");
}

#[tokio::test]
async fn cli_list_filters_out_pull_requests() {
    let server = MockServer::start().await;
    let mut pr = issue_json(2, "open", "A pull request");
    pr["pull_request"] = json!({ "url": "https://api.github.com/repos/acme/widgets/pulls/2" });
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([issue_json(1, "open", "A real issue"), pr])),
        )
        .mount(&server)
        .await;
    let out = run_issue(&server, &["list", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 1);
    assert_eq!(v["items"][0]["title"], "A real issue");
}

#[tokio::test]
async fn cli_list_limit_is_honoured_after_filtering_pull_requests() {
    let server = MockServer::start().await;
    let mut pr = issue_json(2, "open", "A pull request");
    pr["pull_request"] = json!({ "url": "https://api.github.com/repos/acme/widgets/pulls/2" });
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr,
            issue_json(1, "open", "A real issue"),
            issue_json(3, "open", "Another real issue"),
            issue_json(4, "open", "Third real issue"),
        ])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["list", "--limit", "2", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["number"], 1);
    assert_eq!(v["items"][1]["number"], 3);
}

#[tokio::test]
async fn cli_list_empty_text_output_is_clear() {
    let server = MockServer::start().await;
    mount_list_empty(&server).await;
    let out = run_issue(&server, &["list"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.to_lowercase().contains("no issues"),
        "expected empty-state message, got {stdout:?}"
    );
}

#[tokio::test]
async fn cli_list_pretty_json_is_indented() {
    let server = MockServer::start().await;
    mount_list_empty(&server).await;
    let out = run_issue(&server, &["list", "--json", "--pretty"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\n  "), "expected pretty output: {stdout}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["count"], 0);
    assert!(v["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn cli_list_page_flag_forwards_page_param() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(wiremock::matchers::query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            7,
            "open",
            "Page two issue"
        )])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["list", "--page", "2", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["items"][0]["number"], 7);
}

#[tokio::test]
async fn cli_list_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(wiremock::matchers::query_param("page", "2"))
        .and(wiremock::matchers::query_param("per_page", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            issue_json(7, "open", "Page two issue"),
            issue_json(8, "open", "Another page two issue"),
        ])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["list", "--page", "2", "--limit", "0", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["number"], 7);
    assert_eq!(v["items"][1]["number"], 8);
}

#[tokio::test]
async fn cli_view_shows_comments_and_url() {
    let server = MockServer::start().await;
    mount_issue_get(&server, 5, issue_json(5, "open", "Detailed issue")).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/5/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([comment_json(
                100,
                "bob",
                "Thanks for the report!"
            )])),
        )
        .mount(&server)
        .await;
    let out = run_issue(&server, &["view", "5"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("#5"), "{stdout}");
    assert!(stdout.contains("Detailed issue"), "{stdout}");
    assert!(
        stdout.contains("https://github.com/acme/widgets/issues/5"),
        "{stdout}"
    );
    assert!(stdout.contains("bob"), "{stdout}");
    assert!(stdout.contains("Thanks for the report!"), "{stdout}");
    assert!(stdout.contains("bug"), "{stdout}");
    assert!(stdout.contains("Some **markdown** body"), "{stdout}");
}

#[tokio::test]
async fn cli_create_text_output_mentions_created_issue() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_json(12, "open", "Brand new")))
        .mount(&server)
        .await;
    let out = run_issue(
        &server,
        &["create", "--title", "Brand new", "--body", "hello"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("created"), "{stdout}");
    assert!(stdout.contains("#12"), "{stdout}");
    assert!(
        stdout.contains("https://github.com/acme/widgets/issues/12"),
        "{stdout}"
    );
}

#[tokio::test]
async fn cli_create_json_uses_issue_envelope() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_json(12, "open", "Brand new")))
        .mount(&server)
        .await;
    let out = run_issue(
        &server,
        &[
            "create",
            "--title",
            "Brand new",
            "--body",
            "hello",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["issue"]["number"], 12);
    assert_eq!(v["issue"]["title"], "Brand new");
}

#[tokio::test]
async fn cli_comment_json_uses_comment_envelope() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(comment_json(
            55,
            "alice",
            "Nice work",
        )))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["comment", "1", "Nice work", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["issue"], 1);
    assert_eq!(v["comment"]["id"], 55);
    assert_eq!(v["comment"]["body"], "Nice work");
}

#[tokio::test]
async fn cli_create_body_file_and_milestone_and_labels() {
    let dir = tempfile::TempDir::new().unwrap();
    let body_file = dir.path().join("body.md");
    std::fs::write(&body_file, "## Heading\n\n- item\n").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([ { "number": 9, "title": "v1.0" } ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues"))
        .and(body_json(json!({
            "title": "With file",
            "body": "## Heading\n\n- item\n",
            "labels": ["bug", "docs"],
            "assignees": ["bob"],
            "milestone": 9
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_json(21, "open", "With file")))
        .mount(&server)
        .await;
    let out = run_issue_in(
        dir.path(),
        &server,
        &[
            "create",
            "--title",
            "With file",
            "--body-file",
            "body.md",
            "--labels",
            "bug,docs",
            "--assignees",
            "bob",
            "--milestone",
            "v1.0",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["issue"]["number"], 21);
}

#[tokio::test]
async fn cli_edit_updates_labels_assignees_milestone_and_state_reason() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([ { "number": 3, "title": "v2" } ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/8"))
        .and(body_json(json!({
            "labels": ["bug"],
            "assignees": ["carol"],
            "milestone": 3,
            "state": "closed",
            "state_reason": "not_planned"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(
            8,
            "closed",
            "Edited extensively",
        )))
        .mount(&server)
        .await;
    let out = run_issue(
        &server,
        &[
            "edit",
            "8",
            "--labels",
            "bug",
            "--assignees",
            "carol",
            "--milestone",
            "v2",
            "--state",
            "closed",
            "--state-reason",
            "not_planned",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["issue"]["number"], 8);
    assert_eq!(v["issue"]["state"], "closed");
}

#[tokio::test]
async fn cli_edit_milestone_none_clears_milestone() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/8"))
        .and(body_json(json!({ "milestone": null })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(
            8,
            "open",
            "No milestone",
        )))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["edit", "8", "--milestone", "none", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn cli_edit_state_reason_without_closed_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_issue(
        &server,
        &[
            "edit",
            "8",
            "--state",
            "open",
            "--state-reason",
            "completed",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("state-reason"), "{stderr}");
}

#[tokio::test]
async fn cli_close_and_reopen_text_output() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/3"))
        .and(body_json(json!({ "state": "closed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(3, "closed", "To close")))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["close", "3"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("closed"), "{stdout}");
    assert!(stdout.contains("#3"), "{stdout}");

    let server2 = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/3"))
        .and(body_json(json!({ "state": "open" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(3, "open", "Reopened")))
        .mount(&server2)
        .await;
    let out = run_issue(&server2, &["reopen", "3"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("reopened"), "{stdout}");
}

#[tokio::test]
async fn cli_close_rejects_invalid_reason() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["close", "3", "--reason", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("reason"), "{stderr}");
}

#[tokio::test]
async fn cli_search_json_and_text() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .and(wiremock::matchers::query_param(
            "q",
            "leak repo:acme/widgets is:issue state:closed",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "incomplete_results": false,
            "items": [ issue_json(4, "closed", "Fixed leak") ]
        })))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["search", "leak", "--state", "closed", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 4);

    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "incomplete_results": false,
            "items": [ issue_json(4, "open", "Fixed leak") ]
        })))
        .mount(&server2)
        .await;
    let out = run_issue(&server2, &["search", "leak"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Fixed leak"), "{stdout}");
}

#[tokio::test]
async fn cli_no_color_is_accepted_and_forbidden_does_not_color_when_piped() {
    let server = MockServer::start().await;
    mount_list_empty(&server).await;
    let out = run_issue(&server, &["list", "--no-color"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!String::from_utf8_lossy(&out.stdout).contains('\x1b'));
}

#[tokio::test]
async fn cli_create_interactive_flag_without_tty_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["create", "--title", "T", "--interactive"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("TTY") || stderr.contains("tty"), "{stderr}");
}

#[tokio::test]
async fn cli_search_empty_query_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["search"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.to_lowercase().contains("query") || stderr.contains("usage"),
        "{stderr}"
    );
}

#[tokio::test]
async fn cli_comments_text_and_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            comment_json(100, "alice", "First comment"),
            comment_json(101, "bob", "Second comment"),
        ])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["comments", "1", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["issue"], 1);
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["author"], "alice");
    assert_eq!(v["items"][0]["body"], "First comment");

    let out = run_issue(&server, &["comments", "1"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("First comment"), "{stdout}");
    assert!(stdout.contains("Second comment"), "{stdout}");
}

#[tokio::test]
async fn cli_label_unlabel_assign_unassign_text_output() {
    let server = MockServer::start().await;
    let labeled =
        json!([ { "name": "bug", "color": "d73a4a" }, { "name": "triage", "color": "ededed" } ]);
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/2/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(labeled))
        .mount(&server)
        .await;
    // BUG-13: `issue unlabel` removes the label from the issue, not from the
    // repository. The mock only accepts the issue-scoped delete path.
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/issues/2/labels/bug"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    mock_issue_multiple_gets(&server, 2, issue_json(2, "open", "Labeled")).await;

    let out = run_issue(&server, &["label", "2", "--label", "bug,triage"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("labeled"), "{stdout}");
    assert!(stdout.contains("#2"), "{stdout}");

    let out = run_issue(&server, &["unlabel", "2", "--label", "bug"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("unlabeled"), "{stdout}");

    let server2 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/6/assignees"))
        .and(body_json(json!({ "assignees": ["bob"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(6, "open", "Assigned")))
        .mount(&server2)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/issues/6/assignees"))
        .and(body_json(json!({ "assignees": ["bob"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(6, "open", "Assigned")))
        .mount(&server2)
        .await;
    mock_issue_multiple_gets(&server2, 6, issue_json(6, "open", "Assigned")).await;

    let out = run_issue(&server2, &["assign", "6", "--assignee", "bob"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("assigned"), "{stdout}");

    let out = run_issue(&server2, &["unassign", "6", "--assignee", "bob"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("unassigned"), "{stdout}");
}

async fn mock_issue_multiple_gets(server: &MockServer, number: u64, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/issues/{number}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn cli_labels_text_and_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "bug", "color": "d73a4a", "description": "Something isn't working" },
            { "name": "docs", "color": "0075ca" }
        ])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["labels", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["name"], "bug");
    assert_eq!(v["items"][0]["color"], "d73a4a");

    let out = run_issue(&server, &["labels"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("bug"), "{stdout}");
    assert!(stdout.contains("docs"), "{stdout}");
}

#[tokio::test]
async fn cli_http_404_displays_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/404"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({
            "message": "Not Found",
            "documentation_url": "https://docs.github.com/rest"
        })))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["view", "404"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error:"), "{stderr}");
    assert!(stderr.contains("Not Found"), "{stderr}");
}

#[tokio::test]
async fn cli_http_401_displays_api_error_with_exit_one() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "message": "Bad credentials"
        })))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["list"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("Bad credentials"), "{stderr}");
    assert!(!stderr.contains("test-token"), "token leaked: {stderr}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("test-token"));
}

#[tokio::test]
async fn cli_quiet_suppresses_error_output() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/9"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["view", "9", "--quiet"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn cli_csv_format_is_rejected() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["list", "--format", "csv"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("csv"), "{stderr}");
}

#[tokio::test]
async fn cli_comment_stdin_is_preserved_when_piped() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .and(body_json(json!({ "body": "Line one\n\nLine two\n" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(comment_json(
            55,
            "alice",
            "Line one\n\nLine two",
        )))
        .mount(&server)
        .await;
    let mut child = Command::new(bin())
        .args(["git", "issue", "comment", "1"])
        .arg("--repo")
        .arg("acme/widgets")
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(b"Line one\n\nLine two\n").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn cli_comment_empty_stdin_is_usage_error() {
    let server = MockServer::start().await;
    let mut child = Command::new(bin())
        .args(["git", "issue", "comment", "1"])
        .arg("--repo")
        .arg("acme/widgets")
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("empty"), "{stderr}");
}

#[tokio::test]
async fn cli_help_subcommand_works_for_new_commands() {
    for sub in [
        "list", "view", "create", "edit", "close", "reopen", "search", "comment", "comments",
        "label", "unlabel", "assign", "unassign", "labels",
    ] {
        let out = Command::new(bin())
            .args(["git", "issue", sub, "--help"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "help failed for {sub}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("--json"),
            "{sub} help missing --json: {stdout}"
        );
        assert!(
            stdout.contains("--repo"),
            "{sub} help missing --repo: {stdout}"
        );
    }
}

// ===========================================================================
// `rtools git github check` / `rtools git repo info|url`
// ===========================================================================

fn run_git(server_uri: Option<&str>, args: &[&str], token: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.arg("git").args(args);
    if let Some(uri) = server_uri {
        cmd.arg("--api-url").arg(uri);
    }
    match token {
        Some(t) => {
            cmd.env("GITHUB_TOKEN", t);
        }
        None => {
            cmd.env_remove("GITHUB_TOKEN");
        }
    }
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    cmd.env("NO_COLOR", "1");
    cmd.output().unwrap()
}

async fn mount_check_ok(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "current_user_url": "https://api.github.com/user"
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "login": "octocat",
            "html_url": "https://github.com/octocat"
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets",
            "html_url": "https://github.com/acme/widgets",
            "private": false,
            "default_branch": "main"
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn cli_github_check_success_text_and_json() {
    let server = MockServer::start().await;
    mount_check_ok(&server).await;

    let out = run_git(
        Some(&server.uri()),
        &["github", "check", "--repo", "acme/widgets"],
        Some("good-token"),
    );
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("(ok)"), "{stdout}");
    assert!(stdout.contains("Token: valid, user: octocat"), "{stdout}");
    assert!(stdout.contains("Repository: acme/widgets (ok)"), "{stdout}");
    assert!(stdout.contains("Status: ok"), "{stdout}");
    assert!(!stdout.contains("good-token"), "token leaked: {stdout}");

    let out = run_git(
        Some(&server.uri()),
        &["github", "check", "--repo", "acme/widgets", "--json"],
        Some("good-token"),
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "ok");
    assert_eq!(v["api_reachable"], true);
    assert_eq!(v["token_present"], true);
    assert_eq!(v["token_valid"], true);
    assert_eq!(v["username"], "octocat");
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["repository_accessible"], true);
    assert!(v["message"].is_null());
}

#[tokio::test]
async fn cli_github_check_invalid_token_reports_error_and_exit_one() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({
            "message": "Bad credentials"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets"
        })))
        .mount(&server)
        .await;

    let out = run_git(
        Some(&server.uri()),
        &["github", "check", "--repo", "acme/widgets", "--json"],
        Some("secret-bad-token"),
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("secret-bad-token"),
        "token leaked: {stderr}"
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "error");
    assert_eq!(v["api_reachable"], true);
    assert_eq!(v["token_present"], true);
    assert_eq!(v["token_valid"], false);
    assert!(v["username"].is_null());
    // The public repo is still reported as accessible.
    assert_eq!(v["repository_accessible"], true);
    assert!(v["message"].as_str().unwrap().contains("rejected"));
}

#[tokio::test]
async fn cli_github_check_malformed_explicit_repo_is_rejected() {
    // An explicit `--repo` that is not `owner/repo` must be a usage error
    // (exit 2), not silently treated as "no repository requested".
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let out = run_git(
        Some(&server.uri()),
        &["github", "check", "--repo", "not-a-repo", "--json"],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(
        out.stdout.is_empty(),
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("error:"), "{stderr}");
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.is_empty(),
        "no API request expected for malformed --repo"
    );
}

#[tokio::test]
async fn cli_github_check_missing_token_is_unauthenticated_public_mode() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets"
        })))
        .mount(&server)
        .await;

    let out = run_git(
        Some(&server.uri()),
        &["github", "check", "--repo", "acme/widgets", "--json"],
        None,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "unauthenticated");
    assert_eq!(v["token_present"], false);
    assert_eq!(v["token_valid"], false);
    assert_eq!(v["repository_accessible"], true);
}

#[tokio::test]
async fn cli_github_check_repository_not_found_exits_one() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "login": "octocat" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/missing"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;

    let out = run_git(
        Some(&server.uri()),
        &["github", "check", "--repo", "acme/missing"],
        Some("good-token"),
    );
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Token: valid, user: octocat"), "{stdout}");
    assert!(
        stdout.contains("Repository: acme/missing (failed)"),
        "{stdout}"
    );
    assert!(stdout.contains("not found or not accessible"), "{stdout}");
    assert!(stdout.contains("Status: error"), "{stdout}");
}

#[tokio::test]
async fn cli_github_check_unreachable_api_exits_one() {
    // Bind a listener and drop it so the port refuses connections.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let out = run_git(
        Some(&format!("http://{addr}")),
        &["github", "check", "--repo", "acme/widgets", "--json"],
        Some("good-token"),
    );
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "error");
    assert_eq!(v["api_reachable"], false);
    assert_eq!(v["token_valid"], false);
    assert!(v["message"].as_str().unwrap().contains("not reachable"));
}

#[tokio::test]
async fn cli_github_check_uses_git_remote_when_repo_omitted() {
    let dir = tempfile::TempDir::new().unwrap();
    let repo = git2::Repository::init(dir.path()).unwrap();
    repo.remote("origin", "git@github.com:acme/widgets.git")
        .unwrap();
    let server = MockServer::start().await;
    mount_check_ok(&server).await;
    let mut cmd = Command::new(bin());
    cmd.args(["git", "github", "check", "--json", "--workspace"])
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri());
    cmd.env("GITHUB_TOKEN", "good-token");
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["repository_accessible"], true);
}

#[tokio::test]
async fn cli_repo_info_text_and_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets",
            "html_url": "https://github.com/acme/widgets",
            "description": "Widgets for everyone",
            "default_branch": "main",
            "private": false
        })))
        .mount(&server)
        .await;

    let out = run_git(
        Some(&server.uri()),
        &["repo", "info", "--repo", "acme/widgets"],
        None,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("acme/widgets"), "{stdout}");
    assert!(
        stdout.contains("https://github.com/acme/widgets"),
        "{stdout}"
    );
    assert!(stdout.contains("Widgets for everyone"), "{stdout}");
    assert!(stdout.contains("main"), "{stdout}");

    let out = run_git(
        Some(&server.uri()),
        &["repo", "info", "--repo", "acme/widgets", "--json"],
        None,
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["owner"], "acme");
    assert_eq!(v["name"], "widgets");
    assert_eq!(v["full_name"], "acme/widgets");
    assert_eq!(v["url"], "https://github.com/acme/widgets");
    assert_eq!(v["description"], "Widgets for everyone");
    assert_eq!(v["default_branch"], "main");
    assert_eq!(v["private"], false);
}

#[tokio::test]
async fn cli_repo_info_not_found_exits_two() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/missing"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;
    let out = run_git(
        Some(&server.uri()),
        &["repo", "info", "--repo", "acme/missing"],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not found"), "{stderr}");
}

#[test]
fn cli_repo_url_prints_url_and_json_from_git_remote() {
    for (remote, expected) in [
        (
            "https://github.com/igornet0/RouterAi.git",
            "https://github.com/igornet0/RouterAi",
        ),
        (
            "git@github.com:igornet0/RouterAi.git",
            "https://github.com/igornet0/RouterAi",
        ),
        (
            "ssh://git@github.com/igornet0/RouterAi.git",
            "https://github.com/igornet0/RouterAi",
        ),
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("origin", remote).unwrap();

        let mut cmd = Command::new(bin());
        cmd.args(["git", "repo", "url", "--workspace"])
            .arg(dir.path());
        cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "remote {remote}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            expected,
            "remote {remote}"
        );

        let mut cmd = Command::new(bin());
        cmd.args(["git", "repo", "url", "--json", "--workspace"])
            .arg(dir.path());
        cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
        let out = cmd.output().unwrap();
        assert!(out.status.success());
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["owner"], "igornet0");
        assert_eq!(v["name"], "RouterAi");
        assert_eq!(v["full_name"], "igornet0/RouterAi");
        assert_eq!(v["url"], expected);
    }
}

#[test]
fn cli_repo_url_repo_override_and_missing_remote_errors() {
    let dir = tempfile::TempDir::new().unwrap();
    // A non-git directory with an explicit --repo still works (no network).
    let out = run_git(
        None,
        &[
            "repo",
            "url",
            "--repo",
            "owner/project",
            "--workspace",
            dir.path().to_str().unwrap(),
        ],
        None,
    );
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "https://github.com/owner/project"
    );

    // Without --repo and without a git remote: exit 1 with a clear message.
    let out = run_git(
        None,
        &["repo", "url", "--workspace", dir.path().to_str().unwrap()],
        None,
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no GitHub remote found"), "{stderr}");
}

#[tokio::test]
async fn cli_comments_matches_documented_format() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/15/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {
                "id": 1,
                "body": "Fixed network discovery.",
                "user": { "login": "igornet0" },
                "created_at": "2026-12-19T10:30:00Z",
                "updated_at": "2026-12-19T10:30:00Z",
                "html_url": "https://github.com/acme/widgets/issues/15#issuecomment-1"
            },
            {
                "id": 2,
                "body": "Confirmed. Works correctly.",
                "user": { "login": "developer" },
                "created_at": "2026-12-19T11:45:00Z",
                "updated_at": "2026-12-19T11:45:00Z",
                "html_url": "https://github.com/acme/widgets/issues/15#issuecomment-2"
            }
        ])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["comments", "15"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let expected = "\
Issue #15 — Comments
[1] @igornet0
2026-12-19T10:30:00Z
Fixed network discovery.
https://github.com/acme/widgets/issues/15#issuecomment-1
--------------------------------
[2] @developer
2026-12-19T11:45:00Z
Confirmed. Works correctly.
https://github.com/acme/widgets/issues/15#issuecomment-2
--------------------------------
";
    assert_eq!(stdout, expected);
}

#[tokio::test]
async fn cli_comments_empty_shows_header_only() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/15/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["comments", "15"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Issue #15 — Comments\n(no comments)\n"
    );
}

#[tokio::test]
async fn cli_comment_flag_and_file_forms() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/15/comments"))
        .and(body_json(json!({ "body": "Fixed in latest commit" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(comment_json(
            9,
            "igornet0",
            "Fixed in latest commit",
        )))
        .mount(&server)
        .await;
    // Positional form from the plan: `issue comment 15 "Fixed in latest commit"`.
    let out = run_issue(&server, &["comment", "15", "Fixed in latest commit"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("#15"), "{stdout}");

    // --file form: Markdown is preserved verbatim; CRLF is normalized to LF.
    let file_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/15/comments"))
        .and(body_json(
            json!({ "body": "Fixed in latest commit\n\n- item 1\n- item 2" }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(comment_json(
            10,
            "igornet0",
            "Fixed in latest commit\n\n- item 1\n- item 2",
        )))
        .mount(&file_server)
        .await;

    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("comment.md");
    std::fs::write(&file, "Fixed in latest commit\n\n- item 1\n- item 2").unwrap();
    let out = run_issue_in(
        dir.path(),
        &file_server,
        &["comment", "15", "--file", "comment.md"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn cli_body_file_outside_workspace_is_rejected() {
    // SEC-11: `--body-file` and `--file` must stay inside the workspace.
    let server = MockServer::start().await;
    let dir = tempfile::TempDir::new().unwrap();
    let outside = tempfile::TempDir::new().unwrap();
    let outside_file = outside.path().join("body.md");
    std::fs::write(&outside_file, "secret body").unwrap();

    let out = run_issue_in(
        dir.path(),
        &server,
        &[
            "create",
            "--title",
            "Outside",
            "--body-file",
            outside_file.to_str().unwrap(),
        ],
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    let out = run_issue_in(
        dir.path(),
        &server,
        &["comment", "15", "--file", "../escape.md"],
    );
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_comment_empty_message_argument_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["comment", "15", "   "]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("empty"), "{stderr}");
}

#[tokio::test]
async fn cli_create_without_title_non_tty_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["create"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--title"), "{stderr}");
}

#[tokio::test]
async fn cli_github_check_rejects_csv_format() {
    let out = run_git(None, &["github", "check", "--format", "csv"], None);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("csv"), "{stderr}");
}

#[tokio::test]
async fn cli_repo_info_rejects_csv_format() {
    let out = run_git(
        None,
        &["repo", "info", "--repo", "acme/widgets", "--format", "csv"],
        None,
    );
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("csv"), "{stderr}");
}

#[tokio::test]
async fn cli_github_and_repo_help_works() {
    for sub in [
        &["github", "check"][..],
        &["repo", "info"][..],
        &["repo", "url"][..],
    ] {
        let out = Command::new(bin())
            .arg("git")
            .args(sub)
            .arg("--help")
            .output()
            .unwrap();
        assert!(out.status.success(), "help failed for {sub:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("--repo"), "{sub:?} help missing --repo");
        assert!(stdout.contains("--json"), "{sub:?} help missing --json");
    }
}

// ===========================================================================
// v1.1: global `rtools git --repo owner/repo` (before the subcommand)
// ===========================================================================

#[tokio::test]
async fn cli_global_repo_works_for_issue_list_before_subcommand() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            1,
            "open",
            "From global repo"
        )])))
        .mount(&server)
        .await;
    // No git remote and no `--repo` after the subcommand: only the global
    // flag before `issue list` identifies the repository.
    let dir = tempfile::TempDir::new().unwrap();
    let out = run_git(
        Some(&server.uri()),
        &[
            "--repo",
            "acme/widgets",
            "issue",
            "list",
            "--workspace",
            dir.path().to_str().unwrap(),
            "--json",
        ],
        Some("test-token"),
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["items"][0]["title"], "From global repo");
}

#[tokio::test]
async fn cli_global_repo_works_after_subcommand_and_subcommand_flag_wins() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/local/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            7,
            "open",
            "Local repo wins"
        )])))
        .mount(&server)
        .await;
    // The same flag works before and after the subcommand name, and clap also
    // accepts it in the trailing position after the subcommand's own flags.
    for args in [
        &["issue", "list", "--repo", "acme/local", "--json"][..],
        &["issue", "--repo", "acme/local", "list", "--json"][..],
        &["--repo", "acme/local", "issue", "list", "--json"][..],
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let mut full: Vec<&str> = args.to_vec();
        full.push("--workspace");
        full.push(dir.path().to_str().unwrap());
        let out = run_git(Some(&server.uri()), &full, Some("test-token"));
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["repository"], "acme/local");
    }
}

#[tokio::test]
async fn cli_subcommand_repo_overrides_global_repo() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/global/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    // `/repos/acme/local/...` is not mounted: if the subcommand-level --repo
    // lost to the global one the request would hit the wrong path.
    Mock::given(method("GET"))
        .and(path("/repos/acme/local/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            3,
            "open",
            "Local override"
        )])))
        .mount(&server)
        .await;
    let dir = tempfile::TempDir::new().unwrap();
    let out = run_git(
        Some(&server.uri()),
        &[
            "--repo",
            "acme/global",
            "issue",
            "list",
            "--repo",
            "acme/local",
            "--workspace",
            dir.path().to_str().unwrap(),
            "--json",
        ],
        Some("test-token"),
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/local");
    assert_eq!(v["items"][0]["number"], 3);
}

#[test]
fn cli_global_repo_works_for_repo_url_and_check_and_repo_info() {
    // `repo url` needs no network: global flag before and after the
    // subcommand must yield the same URL.
    let dir = tempfile::TempDir::new().unwrap();
    for args in [
        vec![
            "--repo",
            "owner/project",
            "repo",
            "url",
            "--workspace",
            dir.path().to_str().unwrap(),
        ],
        vec![
            "repo",
            "url",
            "--repo",
            "owner/project",
            "--workspace",
            dir.path().to_str().unwrap(),
        ],
        vec![
            "--repo",
            "owner/project",
            "repo",
            "url",
            "--json",
            "--workspace",
            dir.path().to_str().unwrap(),
        ],
    ] {
        let out = run_git(None, &args, None);
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("https://github.com/owner/project"),
            "{args:?}: {stdout}"
        );
    }
}

#[tokio::test]
async fn cli_global_repo_works_for_github_check_and_repo_info() {
    let server = MockServer::start().await;
    mount_check_ok(&server).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets",
            "html_url": "https://github.com/acme/widgets",
            "description": "Widgets",
            "default_branch": "main",
            "private": false
        })))
        .mount(&server)
        .await;

    let dir = tempfile::TempDir::new().unwrap();
    let out = run_git(
        Some(&server.uri()),
        &[
            "--repo",
            "acme/widgets",
            "github",
            "check",
            "--workspace",
            dir.path().to_str().unwrap(),
            "--json",
        ],
        Some("test-token"),
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["status"], "ok");
    assert_eq!(v["repository"], "acme/widgets");

    let out = run_git(
        Some(&server.uri()),
        &[
            "repo",
            "info",
            "--workspace",
            dir.path().to_str().unwrap(),
            "--repo",
            "acme/widgets",
            "--json",
        ],
        None,
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["full_name"], "acme/widgets");

    // Global flag before the subcommand for `repo info` as well.
    let out = run_git(
        Some(&server.uri()),
        &[
            "--repo",
            "acme/widgets",
            "repo",
            "info",
            "--workspace",
            dir.path().to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["full_name"], "acme/widgets");
}

// ===========================================================================
// v2: milestone / label CRUD, extended issue list/search/edit
// ===========================================================================

fn run_family(server: &MockServer, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.arg("git").args(args);
    cmd.arg("--repo").arg("acme/widgets");
    cmd.arg("--api-url").arg(server.uri());
    cmd.env("GITHUB_TOKEN", "test-token");
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    cmd.env("NO_COLOR", "1");
    cmd.output().unwrap()
}

fn helper_milestone(number: u64, title: &str, state: &str) -> Value {
    json!({
        "number": number,
        "title": title,
        "state": state,
        "description": "Release notes",
        "due_on": "2026-06-30T00:00:00Z",
        "open_issues": 1,
        "closed_issues": 4,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-02T00:00:00Z",
        "closed_at": null,
        "html_url": format!("https://github.com/acme/widgets/milestone/{number}")
    })
}

fn query_param_of(req: &wiremock::Request, key: &str) -> Option<String> {
    req.url
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn cli_milestone_list_text_json_pretty_and_filters() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(wiremock::matchers::query_param("state", "closed"))
        .and(wiremock::matchers::query_param("per_page", "100"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            helper_milestone(3, "v2.0", "closed"),
            helper_milestone(4, "v2.1", "closed")
        ])))
        .mount(&server)
        .await;

    let out = run_family(
        &server,
        &["milestone", "list", "--state", "closed", "--limit", "0"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("#3"), "{stdout}");
    assert!(stdout.contains("v2.0"), "{stdout}");
    assert!(stdout.contains("CLOSED"), "{stdout}");
    assert!(stdout.contains("1/4 issues"), "{stdout}");
    assert!(stdout.contains("due 2026-06-30"), "{stdout}");
    assert!(
        stdout.contains("2 milestone(s) in acme/widgets"),
        "{stdout}"
    );
    assert!(!stdout.contains('\x1b'), "unexpected ANSI in {stdout:?}");

    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([helper_milestone(3, "v2.0", "open")])),
        )
        .mount(&server2)
        .await;
    let out = run_family(&server2, &["milestone", "list", "--json"]);
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 3);
    assert_eq!(v["items"][0]["title"], "v2.0");
    assert_eq!(v["items"][0]["open_issues"], 1);
    assert_eq!(v["items"][0]["closed_issues"], 4);
    assert_eq!(
        v["items"][0]["url"],
        "https://github.com/acme/widgets/milestone/3"
    );

    let out = run_family(&server2, &["milestone", "list", "--json", "--pretty"]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("\n  "), "expected pretty JSON: {stdout}");

    // Invalid state is a usage error (exit 2) before any request.
    let server3 = MockServer::start().await;
    let out = run_family(&server3, &["milestone", "list", "--state", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("state"));
}

#[tokio::test]
async fn cli_milestone_view_text_and_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(helper_milestone(3, "v2.0", "open")))
        .mount(&server)
        .await;
    let out = run_family(&server, &["milestone", "view", "3"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("#3 OPEN  v2.0"), "{stdout}");
    assert!(stdout.contains("progress:  1 open, 4 closed"), "{stdout}");
    assert!(stdout.contains("Release notes"), "{stdout}");
    assert!(stdout.contains("acme/widgets"), "{stdout}");

    let out = run_family(&server, &["milestone", "view", "3", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["milestone"]["number"], 3);
    assert_eq!(v["milestone"]["description"], "Release notes");
}

#[tokio::test]
async fn cli_milestone_create_edit_delete() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(body_json(json!({
            "title": "v3.0",
            "description": "Next",
            "due_on": "2026-12-31T00:00:00Z"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(helper_milestone(9, "v3.0", "open")))
        .mount(&server)
        .await;
    let out = run_family(
        &server,
        &[
            "milestone",
            "create",
            "--title",
            "v3.0",
            "--description",
            "Next",
            "--due-on",
            "2026-12-31T00:00:00Z",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("milestone created in acme/widgets: #9 v3.0 (open)"),
        "{stdout}"
    );

    let out = run_family(
        &server,
        &["milestone", "create", "--title", "v3.0", "--json"],
    );
    let _ = out;

    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/milestones/9"))
        .and(body_json(json!({ "title": "v3.1", "due_on": null })))
        .respond_with(ResponseTemplate::new(200).set_body_json(helper_milestone(9, "v3.1", "open")))
        .mount(&server)
        .await;
    let out = run_family(
        &server,
        &[
            "milestone",
            "edit",
            "9",
            "--title",
            "v3.1",
            "--due-on",
            "",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["milestone"]["title"], "v3.1");

    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/milestones/9"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let out = run_family(&server, &["milestone", "delete", "9"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("milestone deleted in acme/widgets: #9"),
        "{stdout}"
    );

    let out = run_family(&server, &["milestone", "delete", "9", "--json"]);
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["deleted"], "milestone#9");
}

#[tokio::test]
async fn cli_milestone_conflict_exits_two_and_edit_requires_a_field() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/milestones"))
        .respond_with(
            ResponseTemplate::new(409)
                .set_body_json(json!({ "message": "Milestone already exists" })),
        )
        .mount(&server)
        .await;
    let out = run_family(&server, &["milestone", "create", "--title", "dup"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("GitHub conflict (409)"), "{stderr}");
    assert!(stderr.contains("Milestone already exists"), "{stderr}");

    let out = run_family(&server, &["milestone", "edit", "3"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing to edit"));

    let out = run_family(
        &server,
        &["milestone", "create", "--title", "x", "--state", "all"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("expected open|closed"));
}

#[tokio::test]
async fn cli_label_list_view_create_edit_delete_and_global_repo() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "bug", "color": "d73a4a", "description": "Something is broken" },
            { "name": "docs", "color": "0075ca", "description": null }
        ])))
        .mount(&server)
        .await;
    let out = run_family(&server, &["label", "list"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("bug"), "{stdout}");
    assert!(stdout.contains("#d73a4a"), "{stdout}");
    assert!(stdout.contains("Something is broken"), "{stdout}");
    assert!(stdout.contains("2 label(s) in acme/widgets"), "{stdout}");

    let out = run_family(&server, &["label", "list", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["name"], "bug");
    assert_eq!(v["items"][0]["color"], "d73a4a");

    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels/bug"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "name": "bug", "color": "d73a4a", "description": "Something is broken" }),
        ))
        .mount(&server)
        .await;
    let out = run_family(&server, &["label", "view", "bug"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.starts_with("bug  #d73a4a\n"), "{stdout}");
    assert!(
        stdout.contains("description: Something is broken"),
        "{stdout}"
    );

    let out = run_family(&server, &["label", "view", "bug", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["label"]["name"], "bug");

    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/labels"))
        .and(body_json(json!({
            "name": "triage",
            "color": "FF0000",
            "description": "Needs triage"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "name": "triage",
            "color": "FF0000",
            "description": "Needs triage"
        })))
        .mount(&server)
        .await;
    let out = run_family(
        &server,
        &[
            "label",
            "create",
            "--name",
            "triage",
            "--color",
            "#FF0000",
            "--description",
            "Needs triage",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("label created in acme/widgets: triage #FF0000"),
        "{stdout}"
    );

    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/labels/triage"))
        .and(body_json(
            json!({ "new_name": "triage-needed", "color": "CC0000" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "triage-needed",
            "color": "CC0000",
            "description": "Needs triage"
        })))
        .mount(&server)
        .await;
    let out = run_family(
        &server,
        &[
            "label",
            "edit",
            "triage",
            "--name-new",
            "triage-needed",
            "--color",
            "CC0000",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["label"]["name"], "triage-needed");
    assert_eq!(v["label"]["color"], "CC0000");

    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/labels/triage-needed"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let out = run_family(&server, &["label", "delete", "triage-needed"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout)
        .contains("label deleted in acme/widgets: triage-needed"));
    let out = run_family(&server, &["label", "delete", "triage-needed", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["deleted"], "label:triage-needed");

    // Global `rtools git --repo ...` applies to `label` and `milestone` too.
    let dir = tempfile::TempDir::new().unwrap();
    let out = run_git(
        Some(&server.uri()),
        &[
            "--repo",
            "acme/widgets",
            "label",
            "list",
            "--workspace",
            dir.path().to_str().unwrap(),
            "--json",
        ],
        Some("test-token"),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
}

#[tokio::test]
async fn cli_label_validation_errors_exit_two() {
    let server = MockServer::start().await;
    let out = run_family(
        &server,
        &["label", "create", "--name", "bug", "--color", "red"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("6-digit hex"));

    let out = run_family(&server, &["label", "edit", "bug"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing to edit"));

    let out = run_family(&server, &["label", "list"]);
    // No mock mounted: wiremock returns 404 -> NotFound -> exit 2.
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn cli_issue_list_v2_filters_are_forwarded() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(wiremock::matchers::query_param("milestone", "v2.0"))
        .and(wiremock::matchers::query_param("creator", "alice"))
        .and(wiremock::matchers::query_param("mentioned", "bob"))
        .and(wiremock::matchers::query_param("sort", "updated"))
        .and(wiremock::matchers::query_param("direction", "asc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            4,
            "open",
            "Filtered issue"
        )])))
        .mount(&server)
        .await;
    let out = run_issue(
        &server,
        &[
            "list",
            "--milestone",
            "v2.0",
            "--creator",
            "alice",
            "--mentioned",
            "bob",
            "--sort",
            "updated",
            "--direction",
            "asc",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 4);

    let out = run_issue(&server, &["list", "--sort", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("created|updated|comments"));
    let out = run_issue(&server, &["list", "--direction", "sideways"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("asc|desc"));
}

#[tokio::test]
async fn cli_issue_search_type_pr_and_reason() {
    let server = MockServer::start().await;
    let mut pr = issue_json(12, "closed", "Fix leak in PR");
    pr["pull_request"] = json!({ "url": "https://api.github.com/repos/acme/widgets/pulls/12" });
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "incomplete_results": false,
            "items": [pr]
        })))
        .mount(&server)
        .await;
    let out = run_issue(
        &server,
        &[
            "search",
            "leak",
            "--type",
            "pr",
            "--state",
            "closed",
            "--reason",
            "completed",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 12);
    assert_eq!(v["items"][0]["is_pull_request"], true);
    let req = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/search/issues")
        .unwrap();
    let q = query_param_of(&req, "q").unwrap();
    assert_eq!(
        q,
        "leak repo:acme/widgets is:pr state:closed reason:completed"
    );
    assert!(!q.contains("is:issue"), "{q}");
}

#[tokio::test]
async fn cli_issue_search_invalid_type_and_reason_are_usage_errors() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["search", "leak", "--type", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("issue|pr"));
    let out = run_issue(&server, &["search", "leak", "--reason", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("completed|not_planned"));
}

#[tokio::test]
async fn cli_issue_edit_additive_labels_and_mixed_labels_usage_error() {
    let server = MockServer::start().await;
    let mut current = issue_json(15, "open", "Label ops");
    current["labels"] = json!([{ "name": "bug" }, { "name": "documentation" }]);
    mount_issue_get(&server, 15, current).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/15"))
        .and(body_json(json!({ "labels": ["bug", "critical"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json({
            let mut v = issue_json(15, "open", "Label ops");
            v["labels"] = json!([{ "name": "bug" }, { "name": "critical" }]);
            v
        }))
        .mount(&server)
        .await;
    let out = run_issue(
        &server,
        &[
            "edit",
            "15",
            "--add-label",
            "critical",
            "--remove-label",
            "documentation",
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["issue"]["labels"], json!(["bug", "critical"]));

    // Mixing `--labels` with `--add-label` is a usage error (exit 2) and makes
    // no request.
    let server2 = MockServer::start().await;
    let out = run_issue(
        &server2,
        &[
            "edit",
            "15",
            "--labels",
            "bug,critical",
            "--add-label",
            "docs",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--labels cannot be combined"), "{stderr}");
    assert!(server2.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_issue_edit_milestone_by_number_and_clear() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(wiremock::matchers::query_param("state", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 3, "title": "v2.0" }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/15"))
        .and(body_json(json!({ "milestone": 3 })))
        .respond_with(ResponseTemplate::new(200).set_body_json({
            let mut v = issue_json(15, "open", "Milestoned");
            v["milestone"] = json!({ "number": 3, "title": "v2.0" });
            v
        }))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["edit", "15", "--milestone", "3", "--json"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["issue"]["milestone"], "v2.0");

    let server2 = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/15"))
        .and(body_json(json!({ "milestone": null })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(15, "open", "Cleared")))
        .mount(&server2)
        .await;
    let out = run_issue(&server2, &["edit", "15", "--milestone", "none"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn cli_issue_edit_conflict_exits_two() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/15"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({ "message": "Conflict" })))
        .mount(&server)
        .await;
    let out = run_issue(&server, &["edit", "15", "--title", "New title"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("GitHub conflict (409)"));
}

#[tokio::test]
async fn cli_issue_edit_without_flags_non_tty_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_issue(&server, &["edit", "15"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing to edit"));
}

#[tokio::test]
async fn cli_new_families_reject_csv_format() {
    let server = MockServer::start().await;
    for args in [
        &["milestone", "list", "--format", "csv"][..],
        &["label", "list", "--format", "ndjson"][..],
    ] {
        let out = run_family(&server, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("csv|ndjson"));
    }
}
