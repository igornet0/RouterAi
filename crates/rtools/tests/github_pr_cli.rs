//! CLI end-to-end tests for `rtools git pr` (v3: Pull Request Management).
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

/// Run `rtools git pr <args> --repo acme/widgets --api-url <uri>` with a test
/// token and stdin closed (non-interactive).
fn run_pr(server: &MockServer, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.arg("git").arg("pr").args(args);
    cmd.arg("--repo").arg("acme/widgets");
    cmd.arg("--api-url").arg(server.uri());
    cmd.env("GITHUB_TOKEN", "test-token");
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    cmd.env("NO_COLOR", "1");
    cmd.stdin(Stdio::null());
    cmd.output().unwrap()
}

/// Like [`run_pr`] but with `--workspace <dir>` so workspace-relative
/// `--body-file` paths resolve inside an isolated temp directory.
fn run_pr_in(
    workspace: &std::path::Path,
    server: &MockServer,
    args: &[&str],
) -> std::process::Output {
    let mut full = args.to_vec();
    let ws = workspace.to_str().unwrap();
    full.extend_from_slice(&["--workspace", ws]);
    run_pr(server, &full)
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

fn json_out(out: &std::process::Output) -> Value {
    assert_ok(out);
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", stdout(out)))
}

async fn mount_pr_get(server: &MockServer, payload: Value) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(payload))
        .mount(server)
        .await;
}

// ===========================================================================
// list
// ===========================================================================

#[tokio::test]
async fn cli_list_text_and_json() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "open"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_json(42, "open", "Add network monitor"),
            pr_json(43, "draft", "Draft cleanup")
        ])))
        .mount(&server)
        .await;

    let out = run_pr(&server, &["list"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("#42"), "{text}");
    assert!(text.contains("Add network monitor"), "{text}");
    assert!(text.contains("OPEN"), "{text}");
    assert!(text.contains("DRAFT"), "{text}");
    assert!(text.contains("@alice"), "{text}");
    assert!(text.contains("feature/network-monitor → dev"), "{text}");
    assert!(!text.contains('\x1b'), "unexpected ANSI: {text:?}");

    let out = run_pr(&server, &["list", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["number"], 42);
    assert_eq!(v["items"][0]["state"], "open");
    assert_eq!(v["items"][0]["head"], "feature/network-monitor");
    assert_eq!(v["items"][0]["base"], "dev");
    assert_eq!(v["items"][0]["reviewers"], json!(["carol"]));
    assert_eq!(v["items"][0]["labels"], json!(["enhancement"]));
    assert_eq!(v["items"][1]["state"], "draft");
    assert_eq!(v["items"][1]["draft"], true);

    // `--json --pretty` is indented.
    let pretty = run_pr(&server, &["list", "--json", "--pretty"]);
    assert_ok(&pretty);
    let ptxt = stdout(&pretty);
    assert!(ptxt.contains("\n  \"items\""), "{ptxt}");
    let pv: Value = serde_json::from_str(&ptxt).unwrap();
    assert_eq!(pv["count"], 2);
}

#[tokio::test]
async fn cli_list_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    let pulls = json!([
        pr_json(42, "open", "Add network monitor"),
        pr_json(43, "draft", "Draft cleanup")
    ]);
    for per_page in ["1", "2", "100"] {
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/pulls"))
            .and(query_param("page", "2"))
            .and(query_param("per_page", per_page))
            .respond_with(ResponseTemplate::new(200).set_body_json(pulls.clone()))
            .mount(&server)
            .await;
    }
    // `--page 2 --limit 0` returns the whole page, not an empty list.
    let v = json_out(&run_pr(
        &server,
        &["list", "--page", "2", "--limit", "0", "--json"],
    ));
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["number"], 42);
    assert_eq!(v["items"][1]["number"], 43);

    // In page mode the CLI returns the server's page as-is: `--limit` only
    // sizes `per_page` (1 here), it does not post-filter the page.
    let v = json_out(&run_pr(
        &server,
        &["list", "--page", "2", "--limit", "1", "--json"],
    ));
    assert_eq!(v["count"], 2);
}

#[tokio::test]
async fn cli_list_empty_text_output_is_clear() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let out = run_pr(&server, &["list"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(
        text.contains("No pull requests found in acme/widgets."),
        "{text}"
    );
}

#[tokio::test]
async fn cli_list_validation_errors_exit_2() {
    let server = MockServer::start().await;
    for bad in [
        vec!["list", "--state", "bogus"],
        vec!["list", "--sort", "size"],
        vec!["list", "--direction", "sideways"],
        vec!["list", "--limit", "notanumber"],
    ] {
        let out = run_pr(&server, &bad);
        assert_eq!(out.status.code(), Some(2), "args {bad:?}: {}", stderr(&out));
    }
    // Validation happens before any HTTP request.
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_list_rejects_unsupported_format() {
    let server = MockServer::start().await;
    let out = run_pr(&server, &["list", "--format", "csv"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("not supported"), "{}", stderr(&out));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_list_applies_multiple_labels_and_client_filters() {
    let server = MockServer::start().await;
    let mut both = pr_json(42, "open", "Both labels");
    both["labels"] = json!([{ "name": "enhancement" }, { "name": "needs-tests" }]);
    let mut other = pr_json(43, "open", "Other PR");
    other["labels"] = json!([{ "name": "enhancement" }]);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([both, other])))
        .mount(&server)
        .await;
    let out = run_pr(
        &server,
        &[
            "list",
            "--state",
            "all",
            "--label",
            "enhancement",
            "--label",
            "needs-tests",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 42);
}

#[tokio::test]
async fn cli_global_repo_before_subcommand_is_honoured() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let out = Command::new(bin())
        .args([
            "git",
            "--repo",
            "acme/widgets",
            "pr",
            "list",
            "--api-url",
            &server.uri(),
        ])
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
        .output()
        .unwrap();
    assert_ok(&out);
    assert!(stdout(&out).contains("acme/widgets"), "{}", stdout(&out));
}

// ===========================================================================
// view / diff / commits / files
// ===========================================================================

#[tokio::test]
async fn cli_view_text_and_json() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add network monitor")).await;

    let out = run_pr(&server, &["view", "42"]);
    assert_ok(&out);
    let text = stdout(&out);
    for needle in [
        "#42",
        "Add network monitor",
        "url:",
        "https://github.com/acme/widgets/pull/42",
        "@alice",
        "feature/network-monitor → dev",
        "@carol",
        "enhancement",
        "mergeable",
        "OPEN",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in:\n{text}");
    }

    let out = run_pr(&server, &["view", "42", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["pull_request"]["number"], 42);
    assert_eq!(v["pull_request"]["title"], "Add network monitor");
    assert_eq!(v["pull_request"]["mergeable"], true);
    assert_eq!(v["pull_request"]["mergeable_state"], "clean");
    assert_eq!(v["pull_request"]["changed_files"], 2);
    assert_eq!(v["pull_request"]["additions"], 42);
    assert_eq!(v["pull_request"]["deletions"], 7);
    assert_eq!(v["pull_request"]["comments"], 2);
}

#[tokio::test]
async fn cli_view_404_exits_2_and_zero_is_2() {
    let server = MockServer::start().await;
    let out = run_pr(&server, &["view", "42"]);
    // 404 → NotFound → exit 2 (distinct message from other failures).
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("not found"), "{}", stderr(&out));
    assert!(!stderr(&out).is_empty());

    let out = run_pr(&server, &["view", "0"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
}

#[tokio::test]
async fn cli_diff_text_json_and_truncation() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/files"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([pr_file_json("src/main.rs", "modified")])),
        )
        .mount(&server)
        .await;

    let out = run_pr(&server, &["diff", "42"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(
        text.contains("diff --git a/src/main.rs b/src/main.rs"),
        "{text}"
    );
    assert!(text.contains("+new line"), "{text}");

    let out = run_pr(&server, &["diff", "42", "--json", "--max-bytes", "40"]);
    let v = json_out(&out);
    assert_eq!(v["pull_request"], 42);
    assert_eq!(v["truncated"], true);
    assert_eq!(v["max_bytes"], 40);
    assert!(v["patch"].as_str().unwrap().len() <= 40);
    assert!(
        v["patch"].as_str().unwrap().starts_with("diff --git"),
        "{v}"
    );

    // 0 = unlimited, not truncated.
    let out = run_pr(&server, &["diff", "42", "--json", "--max-bytes", "0"]);
    let v = json_out(&out);
    assert_eq!(v["truncated"], false);
    assert!(v["patch"].as_str().unwrap().contains("+new line"));
}

#[tokio::test]
async fn cli_commits_and_files_json_and_text() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/commits"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([pr_commit_json(
                "1111111111111111111111111111111111111111",
                "Add monitor\n\nDetails here"
            )])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/files"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([pr_file_json("src/main.rs", "modified")])),
        )
        .mount(&server)
        .await;

    let out = run_pr(&server, &["commits", "42", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["pull_request"], 42);
    assert_eq!(v["count"], 1);
    assert_eq!(
        v["items"][0]["sha"],
        "1111111111111111111111111111111111111111"
    );
    assert_eq!(v["items"][0]["message"], "Add monitor\n\nDetails here");

    let out = run_pr(&server, &["commits", "42"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("1111111"), "{text}");
    assert!(text.contains("Add monitor"), "{text}");

    let out = run_pr(&server, &["files", "42", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["count"], 1);
    assert_eq!(v["total_additions"], 10);
    assert_eq!(v["total_deletions"], 2);
    assert_eq!(v["items"][0]["filename"], "src/main.rs");
    assert_eq!(v["items"][0]["status"], "modified");

    let out = run_pr(&server, &["files", "42"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("src/main.rs"), "{text}");
    assert!(text.contains("+10"), "{text}");
    assert!(text.contains("-2"), "{text}");
}

// ===========================================================================
// create
// ===========================================================================

#[tokio::test]
async fn cli_create_with_all_flags_creates_pr() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(body_json(json!({
            "title": "Add network monitor",
            "body": "Monitors the network.",
            "head": "feature/network-monitor",
            "base": "dev",
            "draft": true,
            "milestone": 3
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pr_json(
            42,
            "draft",
            "Add network monitor",
        )))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/42/labels"))
        .and(body_json(
            json!({ "labels": ["enhancement", "needs-tests"] }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/42"))
        .and(body_json(json!({ "assignees": ["bob"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/requested_reviewers"))
        .and(body_json(json!({ "reviewers": ["carol", "dave"] })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "draft",
            "Add network monitor",
        )))
        .mount(&server)
        .await;
    // Milestone reference "3" → GET /milestones (number match).
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 3, "title": "v3.0", "state": "open" }
        ])))
        .mount(&server)
        .await;

    let out = run_pr(
        &server,
        &[
            "create",
            "--title",
            "Add network monitor",
            "--body",
            "Monitors the network.",
            "--head",
            "feature/network-monitor",
            "--base",
            "dev",
            "--draft",
            "--reviewers",
            "carol,dave",
            "--assignees",
            "bob",
            "--labels",
            "enhancement,needs-tests",
            "--milestone",
            "3",
        ],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("pull request created"), "{text}");
    assert!(text.contains("#42"), "{text}");
    assert!(
        text.contains("https://github.com/acme/widgets/pull/42"),
        "{text}"
    );

    // JSON variant exercises the same path.
    let out = run_pr(
        &server,
        &[
            "create",
            "--title",
            "Add network monitor",
            "--body",
            "Monitors the network.",
            "--head",
            "feature/network-monitor",
            "--base",
            "dev",
            "--draft",
            "--reviewers",
            "carol,dave",
            "--assignees",
            "bob",
            "--labels",
            "enhancement,needs-tests",
            "--milestone",
            "3",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["pull_request"]["number"], 42);
    assert_eq!(v["pull_request"]["state"], "draft");
}

#[tokio::test]
async fn cli_create_without_flags_in_non_tty_is_usage_error() {
    let server = MockServer::start().await;
    let out = run_pr(&server, &["create"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("--title"), "{err}");
    assert!(err.contains("TTY"), "{err}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_create_missing_head_or_title_is_usage_error_and_422_is_validation() {
    let server = MockServer::start().await;
    let out = run_pr(&server, &["create", "--title", "Only title"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--head"), "{}", stderr(&out));

    let out = run_pr(&server, &["create", "--head", "feature/x", "--base", "dev"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("--title"), "{}", stderr(&out));
    assert!(server.received_requests().await.unwrap().is_empty());

    // 422 from GitHub maps to Validation → exit 2.
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(
            ResponseTemplate::new(422).set_body_json(
                json!({ "message": "Validation Failed: head branch does not exist" }),
            ),
        )
        .mount(&server)
        .await;
    let out = run_pr(
        &server,
        &["create", "--title", "T", "--head", "nope", "--base", "dev"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("head branch does not exist"),
        "{}",
        stderr(&out)
    );
}

#[tokio::test]
async fn cli_create_body_file_and_default_base_from_repo() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1,
            "name": "widgets",
            "full_name": "acme/widgets",
            "default_branch": "trunk",
            "html_url": "https://github.com/acme/widgets",
            "private": false,
            "owner": { "login": "acme" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(body_json(json!({
            "title": "From file",
            "body": "Body from a file.\n",
            "head": "feature/x",
            "base": "trunk"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pr_json(7, "open", "From file")))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let body_file = dir.path().join("body.md");
    std::fs::write(&body_file, "Body from a file.\n").unwrap();
    let out = run_pr_in(
        dir.path(),
        &server,
        &[
            "create",
            "--title",
            "From file",
            "--body-file",
            "body.md",
            "--head",
            "feature/x",
            "--json",
        ],
    );
    assert_ok(&out);
    let v = json_out(&out);
    assert_eq!(v["pull_request"]["number"], 7);
    assert_eq!(v["pull_request"]["base"], "dev"); // fixture base, but request used trunk
    let reqs = server.received_requests().await.unwrap();
    let post = reqs
        .iter()
        .find(|r| r.method == wiremock::http::Method::POST)
        .expect("POST /pulls sent");
    let body: Value = serde_json::from_slice(&post.body).unwrap();
    assert_eq!(body["base"], "trunk");
}

// ===========================================================================
// edit / close / reopen / ready / draft
// ===========================================================================

#[tokio::test]
async fn cli_edit_additive_flags_combine_with_current_state() {
    let server = MockServer::start().await;
    let mut current = pr_json(42, "open", "Add monitoring");
    current["labels"] = json!([{ "name": "enhancement" }, { "name": "needs-tests" }]);
    current["requested_reviewers"] = json!([{ "login": "carol" }]);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(current.clone()))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .and(body_json(json!({ "title": "Renamed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(current.clone()))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/issues/42/labels"))
        .and(body_json(json!({ "labels": ["enhancement", "docs"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/requested_reviewers"))
        .and(body_json(json!({ "reviewers": ["erin"] })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/pulls/42/requested_reviewers"))
        .and(body_json(json!({ "reviewers": ["carol"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let out = run_pr(
        &server,
        &[
            "edit",
            "42",
            "--title",
            "Renamed",
            "--remove-label",
            "needs-tests",
            "--add-label",
            "docs",
            "--add-reviewer",
            "erin",
            "--remove-reviewer",
            "carol",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["pull_request"]["number"], 42);
    let reqs = server.received_requests().await.unwrap();
    let paths: Vec<String> = reqs
        .iter()
        .map(|r| format!("{} {}", r.method.as_str(), r.url.path()))
        .collect();
    assert!(
        paths.contains(&"PATCH /repos/acme/widgets/pulls/42".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"PUT /repos/acme/widgets/issues/42/labels".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"POST /repos/acme/widgets/pulls/42/requested_reviewers".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"DELETE /repos/acme/widgets/pulls/42/requested_reviewers".to_string()),
        "{paths:?}"
    );
}

#[tokio::test]
async fn cli_edit_validation_errors_exit_2_before_requests() {
    let server = MockServer::start().await;
    let out = run_pr(&server, &["edit", "42"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("nothing to edit"), "{}", stderr(&out));

    assert!(server.received_requests().await.unwrap().is_empty());
    mount_pr_get(&server, pr_json(42, "open", "Add monitoring")).await;
    let out = run_pr(
        &server,
        &["edit", "42", "--labels", "a", "--add-label", "b"],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("cannot be combined"),
        "{}",
        stderr(&out)
    );
}

#[tokio::test]
async fn cli_close_and_reopen() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .and(body_json(json!({ "state": "closed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "closed",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/pulls/43"))
        .and(body_json(json!({ "state": "open" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(43, "open", "Reopened")))
        .mount(&server)
        .await;

    let out = run_pr(&server, &["close", "42"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("pull request closed"),
        "{}",
        stdout(&out)
    );
    assert!(stdout(&out).contains("(closed)"), "{}", stdout(&out));

    let out = run_pr(&server, &["reopen", "43", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["pull_request"]["number"], 43);
    assert_eq!(v["pull_request"]["state"], "open");
}

#[tokio::test]
async fn cli_ready_and_draft_use_graphql_and_refetch() {
    let server = MockServer::start().await;
    // Wiremock matches in the order mocks were mounted: the first GET returns
    // the draft state once, the POST GraphQL adds a more-specific mock, and
    // subsequent GETs (the refetch) fall through to the later open mock.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "draft", "Draft PR")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "markPullRequestReadyForReview": { "pullRequest": { "id": "PR_42", "number": 42, "isDraft": false } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "open", "Draft PR")))
        .mount(&server)
        .await;

    let out = run_pr(&server, &["ready", "42", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["pull_request"]["state"], "open");
    assert_eq!(v["pull_request"]["draft"], false);
    let gql = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/graphql")
        .expect("graphql request sent");
    let body: Value = serde_json::from_slice(&gql.body).unwrap();
    let query = body["query"].as_str().unwrap_or("");
    assert!(query.contains("markPullRequestReadyForReview"), "{query}");

    // Text output on a fresh server.
    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "draft", "Draft PR")))
        .up_to_n_times(1)
        .mount(&server2)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "markPullRequestReadyForReview": { "pullRequest": { "id": "PR_42", "number": 42, "isDraft": false } } }
        })))
        .mount(&server2)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "open", "Draft PR")))
        .mount(&server2)
        .await;
    let out = run_pr(&server2, &["ready", "42"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("marked ready for review"),
        "{}",
        stdout(&out)
    );
}

#[tokio::test]
async fn cli_ready_on_non_draft_is_rejected() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Already ready")).await;
    let out = run_pr(&server, &["ready", "42"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("not a draft"), "{}", stderr(&out));
}

#[tokio::test]
async fn cli_draft_on_open_pr_marks_draft_via_graphql() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "open", "Ready PR")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "convertPullRequestToDraft": { "pullRequest": { "id": "PR_42", "number": 42, "isDraft": true } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "draft", "Ready PR")))
        .mount(&server)
        .await;

    let out = run_pr(&server, &["draft", "42"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("converted to draft"),
        "{}",
        stdout(&out)
    );
    let gql = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/graphql")
        .expect("graphql request sent");
    let body: Value = serde_json::from_slice(&gql.body).unwrap();
    assert!(
        body["query"]
            .as_str()
            .unwrap_or("")
            .contains("convertPullRequestToDraft"),
        "{body}"
    );

    // Drafting an already-draft PR is rejected.
    let out = run_pr(&server, &["draft", "42"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("already a draft"), "{}", stderr(&out));
}

// ===========================================================================
// reviews
// ===========================================================================

#[tokio::test]
async fn cli_reviews_lists_reviews_and_comments() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_review_json(9, "carol", "APPROVED", "Looks good"),
            pr_review_json(10, "dave", "CHANGES_REQUESTED", "Please fix")
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([pr_review_comment_json(
                100,
                10,
                "src/main.rs",
                120,
                "Rename this"
            )])),
        )
        .mount(&server)
        .await;

    let out = run_pr(&server, &["reviews", "42", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["pull_request"], 42);
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["state"], "APPROVED");
    assert_eq!(v["items"][1]["state"], "CHANGES_REQUESTED");
    assert_eq!(v["comments"][0]["path"], "src/main.rs");
    assert_eq!(v["comments"][0]["line"], 120);

    let out = run_pr(&server, &["reviews", "42"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("APPROVED"), "{text}");
    assert!(text.contains("CHANGES_REQUESTED"), "{text}");
    assert!(text.contains("@carol"), "{text}");
    assert!(text.contains("src/main.rs"), "{text}");
    assert!(text.contains("Rename this"), "{text}");
}

#[tokio::test]
async fn cli_review_approve_and_request_changes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(json!({ "event": "APPROVE" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(pr_review_json(11, "bob", "APPROVED", "")),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(json!({
            "event": "REQUEST_CHANGES",
            "body": "Fix the null check"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_review_json(
            12,
            "bob",
            "CHANGES_REQUESTED",
            "Fix the null check",
        )))
        .mount(&server)
        .await;

    let out = run_pr(&server, &["review", "42", "--approve"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("APPROVED"), "{}", stdout(&out));

    let out = run_pr(
        &server,
        &[
            "review",
            "42",
            "--request-changes",
            "--body",
            "Fix the null check",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["review"]["state"], "CHANGES_REQUESTED");
    assert_eq!(v["review"]["body"], "Fix the null check");
}

#[tokio::test]
async fn cli_review_comment_and_inline_comment() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(json!({ "event": "COMMENT", "body": "Nice" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_review_json(
            13,
            "bob",
            "COMMENTED",
            "Nice",
        )))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(json!({
            "event": "COMMENT",
            "body": "Check the boundary",
            "comments": [{ "path": "src/main.rs", "line": 120, "side": "RIGHT", "body": "Check the boundary" }]
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(pr_review_json(14, "bob", "COMMENTED", "Check the boundary")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([pr_review_comment_json(
                101,
                14,
                "src/main.rs",
                120,
                "Check the boundary"
            )])),
        )
        .mount(&server)
        .await;

    let out = run_pr(&server, &["review", "42", "--comment", "--body", "Nice"]);
    assert_ok(&out);
    assert!(stdout(&out).contains("COMMENTED"), "{}", stdout(&out));

    let out = run_pr(
        &server,
        &[
            "review",
            "42",
            "--file",
            "src/main.rs",
            "--line",
            "120",
            "--body",
            "Check the boundary",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["review"]["state"], "COMMENTED");
    assert_eq!(v["comments"][0]["path"], "src/main.rs");
    assert_eq!(v["comments"][0]["line"], 120);
    assert_eq!(v["comments"][0]["side"], "RIGHT");
}

#[tokio::test]
async fn cli_review_validation_errors_exit_2_before_requests() {
    let server = MockServer::start().await;
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec!["review", "42", "--approve", "--comment"],
            "choose only one",
        ),
        (vec!["review", "42", "--request-changes"], "requires --body"),
        (
            vec!["review", "42", "--file", "src/main.rs", "--body", "x"],
            "--file requires --line",
        ),
        (
            vec!["review", "42", "--line", "10", "--body", "x"],
            "--line requires --file",
        ),
        (
            vec!["review", "42", "--file", "src/main.rs", "--line", "10"],
            "requires a non-empty --body",
        ),
    ];
    for (args, needle) in cases {
        let out = run_pr(&server, &args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "args {args:?}: {}",
            stderr(&out)
        );
        assert!(
            stderr(&out).contains(needle),
            "args {args:?}: {}",
            stderr(&out)
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_review_inline_422_shows_guidance() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "message": "Validation Failed",
            "errors": [{
                "resource": "PullRequestReviewComment",
                "field": "line",
                "code": "invalid",
                "message": "line must be part of the diff"
            }]
        })))
        .mount(&server)
        .await;
    let out = run_pr(
        &server,
        &[
            "review",
            "42",
            "--file",
            "src/main.rs",
            "--line",
            "9999",
            "--body",
            "Out of diff",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(err.contains("diff"), "{err}");
}

// ===========================================================================
// checks / status
// ===========================================================================

async fn mount_checks(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(42, "open", "Add monitor")))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/commits/1111111111111111111111111111111111111111/check-runs",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 3,
            "check_runs": [
                check_run_json(1, "build", "completed", Some("success")),
                check_run_json(2, "test", "completed", Some("failure")),
                check_run_json(3, "lint", "in_progress", None)
            ]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/acme/widgets/commits/1111111111111111111111111111111111111111/status",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "pending",
            "statuses": [status_json("ci/external", "pending")]
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn cli_checks_and_status_show_combined_report() {
    let server = MockServer::start().await;
    mount_checks(&server).await;

    let out = run_pr(&server, &["checks", "42"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("PR #42 — Checks"), "{text}");
    assert!(text.contains("failure"), "{text}");
    assert!(text.contains("build"), "{text}");
    assert!(text.contains("success"), "{text}");
    assert!(text.contains("test"), "{text}");
    assert!(text.contains("lint"), "{text}");
    assert!(text.contains("in_progress"), "{text}");
    assert!(text.contains("ci/external"), "{text}");
    assert!(
        text.contains("https://github.com/acme/widgets/actions/runs/1"),
        "{text}"
    );
    assert!(text.contains("1m00s"), "{text}");

    let out = run_pr(&server, &["checks", "42", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["overall_state"], "failure");
    assert_eq!(v["total"], 4);
    assert_eq!(v["check_runs"][0]["name"], "build");
    assert_eq!(v["check_runs"][0]["normalized_state"], "success");
    assert_eq!(v["check_runs"][2]["normalized_state"], "in_progress");
    assert_eq!(v["statuses"][0]["name"], "ci/external");
    assert_eq!(v["statuses"][0]["normalized_state"], "pending");

    // `status` is an alias of `checks`.
    let out = run_pr(&server, &["status", "42", "--json"]);
    assert_eq!(json_out(&out), v);
}

// ===========================================================================
// merge
// ===========================================================================

#[tokio::test]
async fn cli_merge_without_yes_requires_confirmation_and_does_not_merge() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    let out = run_pr(&server, &["merge", "42"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("explicit confirmation"),
        "{}",
        stderr(&out)
    );
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
    let reqs = server.received_requests().await.unwrap();
    assert!(
        reqs.iter().all(|r| r.method == wiremock::http::Method::GET),
        "no mutation must be sent without confirmation: {:?}",
        reqs.iter().map(|r| r.method.as_str()).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn cli_merge_with_yes_succeeds_and_sends_sha_guard() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .and(body_json(json!({
            "merge_method": "squash",
            "sha": "1111111111111111111111111111111111111111"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "sha": "abcdef1234567890abcdef1234567890abcdef12",
            "merged": true,
            "message": "Pull Request successfully merged"
        })))
        .mount(&server)
        .await;

    let out = run_pr(&server, &["merge", "42", "--method", "squash", "--yes"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("merged"), "{text}");
    assert!(text.contains("#42"), "{text}");
    assert!(text.contains("squash"), "{text}");
    assert!(
        text.contains("abcdef1234567890abcdef1234567890abcdef12"),
        "{text}"
    );

    let out = run_pr(
        &server,
        &["merge", "42", "--method", "squash", "--yes", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["merged"], true);
    assert_eq!(v["method"], "squash");
    assert_eq!(v["branch_deleted"], false);
    assert_eq!(v["pull_request"], 42);
}

#[tokio::test]
async fn cli_merge_delete_branch_deletes_remote_only_after_success() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "sha": "abcdef1234567890abcdef1234567890abcdef12",
            "merged": true,
            "message": "merged"
        })))
        .mount(&server)
        .await;
    // Branch ref path: feature/network-monitor → feature/network-monitor
    // (encoded segments, safe for wiremock path matching).
    Mock::given(method("DELETE"))
        .and(path(
            "/repos/acme/widgets/git/refs/heads/feature/network-monitor",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;

    let out = run_pr(
        &server,
        &["merge", "42", "--delete-branch", "--yes", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["branch_deleted"], true);
    assert_eq!(v["deleted_branch"], "feature/network-monitor");

    let reqs = server.received_requests().await.unwrap();
    let put_idx = reqs
        .iter()
        .position(|r| r.method == wiremock::http::Method::PUT)
        .expect("PUT merge");
    let del_idx = reqs
        .iter()
        .position(|r| r.method == wiremock::http::Method::DELETE)
        .expect("DELETE ref");
    assert!(put_idx < del_idx, "branch delete must happen after merge");
    // Only the remote ref is deleted; nothing touches local git branches.
    let deletes: Vec<_> = reqs
        .iter()
        .filter(|r| r.method == wiremock::http::Method::DELETE)
        .collect();
    assert_eq!(deletes.len(), 1);
    assert!(
        deletes[0].url.path().contains("/git/refs/heads/"),
        "{:?}",
        deletes[0].url
    );
    assert!(
        !deletes[0].url.path().contains("network-monitor-"),
        "local branch must not be deleted"
    );
}

#[tokio::test]
async fn cli_merge_delete_branch_not_called_when_merge_fails() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .respond_with(ResponseTemplate::new(405).set_body_json(json!({
            "message": "Pull Request is not mergeable"
        })))
        .mount(&server)
        .await;
    let out = run_pr(&server, &["merge", "42", "--delete-branch", "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    let reqs = server.received_requests().await.unwrap();
    assert!(
        reqs.iter()
            .all(|r| r.method != wiremock::http::Method::DELETE),
        "DELETE must not be sent when the merge failed"
    );
}

#[tokio::test]
async fn cli_merge_auto_and_disable_auto_use_graphql() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "enablePullRequestAutoMerge": {
                    "pullRequest": { "id": "PR_42", "number": 42, "autoMergeRequest": { "enabledAt": "2026-01-01T00:00:00Z", "mergeMethod": "SQUASH" } }
                }
            }
        })))
        .mount(&server)
        .await;

    let out = run_pr(
        &server,
        &["merge", "42", "--auto", "--method", "squash", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["auto_merge_enabled"], true);
    assert_eq!(v["auto_merge_disabled"], false);

    let out = run_pr(&server, &["merge", "42", "--auto", "--method", "squash"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("auto-merge enabled"),
        "{}",
        stdout(&out)
    );

    // No PUT /merge must happen for --auto.
    let reqs = server.received_requests().await.unwrap();
    assert!(reqs.iter().all(|r| r.method != wiremock::http::Method::PUT));
    let gql = reqs
        .iter()
        .find(|r| r.url.path() == "/graphql")
        .expect("graphql request sent");
    let body: Value = serde_json::from_slice(&gql.body).unwrap();
    let query = body["query"].as_str().unwrap_or("");
    assert!(query.contains("enablePullRequestAutoMerge"), "{query}");
}

#[tokio::test]
async fn cli_merge_disable_auto_sends_graphql_mutation() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "disablePullRequestAutoMerge": {
                    "pullRequest": { "id": "PR_42", "number": 42, "autoMergeRequest": null }
                }
            }
        })))
        .mount(&server)
        .await;
    let out = run_pr(&server, &["merge", "42", "--disable-auto", "--json"]);
    let v = json_out(&out);
    assert_eq!(v["auto_merge_disabled"], true);
    assert_eq!(v["auto_merge_enabled"], false);
    let gql = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/graphql")
        .expect("graphql request sent");
    let body: Value = serde_json::from_slice(&gql.body).unwrap();
    assert!(
        body["query"]
            .as_str()
            .unwrap_or("")
            .contains("disablePullRequestAutoMerge"),
        "{body}"
    );
}

#[tokio::test]
async fn cli_merge_flag_conflicts_exit_2_before_requests() {
    let server = MockServer::start().await;
    for (args, needle) in [
        (
            vec!["merge", "42", "--auto", "--disable-auto"],
            "mutually exclusive",
        ),
        (
            vec!["merge", "42", "--auto", "--delete-branch"],
            "cannot be combined",
        ),
        (
            vec!["merge", "42", "--method", "octopus", "--yes"],
            "invalid --method",
        ),
    ] {
        let out = run_pr(&server, &args);
        assert_eq!(
            out.status.code(),
            Some(2),
            "args {args:?}: {}",
            stderr(&out)
        );
        assert!(
            stderr(&out).to_lowercase().contains(needle),
            "args {args:?}: {}",
            stderr(&out)
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn cli_merge_precheck_errors_for_draft_closed_conflicts() {
    let server = MockServer::start().await;
    // draft
    let mut draft = pr_json(42, "draft", "Draft PR");
    draft["mergeable"] = json!(true);
    mount_pr_get(&server, draft).await;
    let out = run_pr(&server, &["merge", "42", "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("draft"), "{}", stderr(&out));

    // closed
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "closed", "Closed PR")).await;
    let out = run_pr(&server, &["merge", "42", "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("closed"), "{}", stderr(&out));

    // conflict
    let server = MockServer::start().await;
    let mut conflict = pr_json(42, "open", "Conflicted PR");
    conflict["mergeable"] = json!(false);
    conflict["mergeable_state"] = json!("dirty");
    mount_pr_get(&server, conflict).await;
    let out = run_pr(&server, &["merge", "42", "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(stderr(&out).contains("conflicts"), "{}", stderr(&out));

    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method == wiremock::http::Method::GET));
}

#[tokio::test]
async fn cli_merge_409_conflict_and_missing_token() {
    let server = MockServer::start().await;
    mount_pr_get(&server, pr_json(42, "open", "Add monitor")).await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "message": "Head branch was modified. Review and try the merge again."
        })))
        .mount(&server)
        .await;
    let out = run_pr(&server, &["merge", "42", "--yes"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("Head branch was modified"),
        "{}",
        stderr(&out)
    );

    // Missing token → 401 → exit 1.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
        )
        .mount(&server)
        .await;
    let out = Command::new(bin())
        .args(["git", "pr", "view", "42", "--repo", "acme/widgets"])
        .arg("--api-url")
        .arg(server.uri())
        .env_remove("GITHUB_TOKEN")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
}

#[tokio::test]
async fn cli_body_file_outside_workspace_is_rejected() {
    // SEC-11: `--body-file` must stay inside the workspace.
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("body.md");
    std::fs::write(&outside_file, "secret body").unwrap();
    let out = run_pr_in(
        dir.path(),
        &server,
        &[
            "create",
            "--title",
            "Outside",
            "--body-file",
            outside_file.to_str().unwrap(),
            "--head",
            "feature/x",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
    assert!(server.received_requests().await.unwrap().is_empty());
}
