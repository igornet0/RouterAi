//! Integration tests for the GitHub Issues integration (`rtools git issue`).
//!
//! Every HTTP interaction goes to an in-process `wiremock` server — no real
//! GitHub token or network access is required.

#[path = "common/github_fixtures.rs"]
mod fixtures;

use std::fs;
use std::process::Command;
use std::time::Duration;

use fixtures::*;
use serde_json::{json, Value};
use tempfile::TempDir;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rtools::github::client::{extract_page_param, parse_next_link};
use rtools::github::comment::{CommentCreateOptions, CommentListOptions, CommentService};
use rtools::github::config::{GitHubConfig, GitHubConfigFile};
use rtools::github::error::GitHubError;
use rtools::github::format::{to_json, OutputFormatter};
use rtools::github::issue::{IssueListOptions, IssueSearchOptions, IssueState, IssueUpdate};
use rtools::github::types::{GhIssue, IssueJson, IssueListJson};
use rtools::github::{GitHubClient, GitHubService, IssueCreateOptions, IssueService};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

// ===========================================================================
// 1. RepositoryResolver
// ===========================================================================

#[test]
fn resolver_unit_url_parsing_variants() {
    use rtools::github::{parse_remote_url, GitHubRepository};
    // HTTPS / SSH / SCP-like URL forms.
    let variants = [
        (
            "https://github.com/igornet0/RouterAi",
            "igornet0",
            "RouterAi",
        ),
        (
            "https://github.com/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        ),
        (
            "git@github.com:igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        ),
        (
            "ssh://git@github.com/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        ),
        (
            "ssh://git@github.com:22/igornet0/RouterAi",
            "igornet0",
            "RouterAi",
        ),
    ];
    for (url, owner, name) in variants {
        let r = parse_remote_url(url).unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!((r.owner.as_str(), r.name.as_str()), (owner, name));
    }
    let slug = GitHubRepository::parse_slug("owner/repo").unwrap();
    assert_eq!(slug.full_name(), "owner/repo");
    assert!(parse_remote_url("https://gitlab.com/x/y").is_err());
}

#[tokio::test]
async fn resolver_cli_uses_git_remote_http_and_ssh() {
    for remote in [
        "https://github.com/acme/widgets.git",
        "git@github.com:acme/widgets.git",
    ] {
        let dir = TempDir::new().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("origin", remote).unwrap();
        let server = MockServer::start().await;
        // The remote points at github.com, so override the API endpoint via
        // `--api-url` to keep the request on the mock server.
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/issues"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&server)
            .await;
        let out = Command::new(bin())
            .args(["git", "issue", "list", "--json"])
            .arg("--workspace")
            .arg(dir.path())
            .arg("--api-url")
            .arg(server.uri())
            .env("GITHUB_TOKEN", "test-token")
            .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "remote {remote}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["repository"], "acme/widgets");
    }
}

#[test]
fn resolver_cli_errors_for_non_github_remote() {
    let dir = TempDir::new().unwrap();
    let repo = git2::Repository::init(dir.path()).unwrap();
    repo.remote("origin", "https://gitlab.com/acme/widgets.git")
        .unwrap();
    let out = Command::new(bin())
        .args(["git", "issue", "list"])
        .arg("--workspace")
        .arg(dir.path())
        .env_remove("GITHUB_TOKEN")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not hosted on GitHub"), "{stderr}");
}

// ===========================================================================
// 2. IssueService (wiremock)
// ===========================================================================

#[tokio::test]
async fn issue_list_filters_and_serializes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("state", "closed"))
        .and(query_param("creator", "alice"))
        .and(query_param("assignee", "bob"))
        .and(query_param("labels", "bug,help wanted"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            7,
            "closed",
            "Closed issue"
        ),])))
        .mount(&server)
        .await;

    let svc = service(&server);
    let items = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                state: IssueState::Closed,
                author: Some("alice".into()),
                assignee: Some("bob".into()),
                labels: vec!["bug".into(), "help wanted".into()],
                milestone: None,
                creator: None,
                mentioned: None,
                sort: None,
                direction: None,
                limit: 10,
                page: Some(1),
            },
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 7);
    assert_eq!(items[0].state, "closed");
    assert_eq!(items[0].author, "alice");
    assert_eq!(items[0].assignees, vec!["bob"]);
    assert_eq!(items[0].labels, vec!["bug"]);
    assert_eq!(items[0].milestone, None);
    assert_eq!(items[0].url, "https://github.com/acme/widgets/issues/7");
    assert!(!items[0].is_pull_request);
}

#[tokio::test]
async fn issue_list_filters_out_pull_requests_from_service() {
    let server = MockServer::start().await;
    let mut pr = issue_json(9, "open", "PR masquerading as issue");
    pr["pull_request"] = json!({ "url": "https://api.github.com/repos/acme/widgets/pulls/9" });
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([issue_json(1, "open", "Real issue"), pr])),
        )
        .mount(&server)
        .await;
    let client = GitHubClient::build(
        &server.uri(),
        Some(zeroize::Zeroizing::new("test-token".into())),
        Duration::from_secs(5),
    )
    .unwrap();
    let svc = IssueService::new(client);
    let repo = rtools::github::GitHubRepository::parse_slug("acme/widgets").unwrap();
    let items = svc.list(&repo, &IssueListOptions::default()).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 1);
    assert!(!items[0].is_pull_request);
}

#[tokio::test]
async fn issue_list_defaults_to_open() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("state", "open"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            1,
            "open",
            "Open issue"
        ),])))
        .mount(&server)
        .await;
    let svc = service(&server);
    let items = svc
        .list(&test_repo(), &IssueListOptions::default())
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].state, "open");
}

#[tokio::test]
async fn issue_view_returns_detail() {
    let server = MockServer::start().await;
    mount_issue_get(&server, 42, issue_json(42, "open", "Answer everything")).await;
    let svc = service(&server);
    let issue = svc.view(&test_repo(), 42).await.unwrap();
    assert_eq!(issue.number, 42);
    assert_eq!(issue.title, "Answer everything");
    assert!(issue.body.contains("**markdown**"));
}

#[tokio::test]
async fn issue_create_posts_body_and_parses_response() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues"))
        .and(header("authorization", "Bearer test-token"))
        .and(body_json(json!({
            "title": "New bug",
            "body": "Details",
            "labels": ["bug"],
            "assignees": ["bob"],
            "milestone": 3
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_json(10, "open", "New bug")))
        .mount(&server)
        .await;
    let svc = service(&server);
    let created = svc
        .create(
            &test_repo(),
            &IssueCreateOptions {
                title: "New bug".into(),
                body: Some("Details".into()),
                labels: vec!["bug".into()],
                assignees: vec!["bob".into()],
                milestone: Some(3),
            },
        )
        .await
        .unwrap();
    assert_eq!(created.issue.number, 10);
    assert_eq!(created.url, "https://github.com/acme/widgets/issues/10");
}

#[tokio::test]
async fn issue_create_requires_title() {
    let server = MockServer::start().await;
    let svc = service(&server);
    let err = svc
        .create(&test_repo(), &IssueCreateOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn issue_edit_patches_only_given_fields() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/5"))
        .and(body_json(json!({ "title": "Renamed" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(5, "open", "Renamed")))
        .mount(&server)
        .await;
    let svc = service(&server);
    let issue = svc
        .edit(
            &test_repo(),
            5,
            &IssueUpdate {
                title: Some("Renamed".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(issue.title, "Renamed");
}

#[tokio::test]
async fn issue_edit_rejects_empty_update() {
    let server = MockServer::start().await;
    let svc = service(&server);
    let err = svc
        .edit(&test_repo(), 5, &IssueUpdate::default())
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }));
}

#[tokio::test]
async fn issue_close_and_reopen() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/3"))
        .and(body_json(
            json!({ "state": "closed", "state_reason": "not_planned" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(3, "closed", "Closed")))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/4"))
        .and(body_json(json!({ "state": "open" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(4, "open", "Reopened")))
        .mount(&server)
        .await;
    let svc = service(&server);
    let closed = svc
        .close(&test_repo(), 3, Some("not_planned"))
        .await
        .unwrap();
    assert_eq!(closed.state, "closed");
    let reopened = svc.reopen(&test_repo(), 4).await.unwrap();
    assert_eq!(reopened.state, "open");
}

#[tokio::test]
async fn issue_search_adds_repo_and_issue_qualifiers() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .and(query_param(
            "q",
            "memory leak repo:acme/widgets is:issue state:open",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "total_count": 1, "items": [issue_json(9, "open", "Memory leak")] }),
        ))
        .mount(&server)
        .await;
    let svc = service(&server);
    let items = svc
        .search(
            &test_repo(),
            &IssueSearchOptions {
                query: "memory leak".into(),
                state: Some(IssueState::Open),
                type_: rtools::github::SearchType::Issue,
                reason: None,
                limit: 10,
                page: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 9);
}

#[tokio::test]
async fn issue_labels_add_and_remove() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/2/labels"))
        .and(body_json(json!({ "labels": ["bug", "triage"] })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([ { "name": "bug" }, { "name": "triage" } ])),
        )
        .mount(&server)
        .await;
    mount_issue_get(&server, 2, issue_json(2, "open", "Labeled with two labels")).await;
    let svc = service(&server);
    let issue = svc
        .label(&test_repo(), 2, &["bug".into(), "triage".into()])
        .await
        .unwrap();
    assert_eq!(issue.labels, vec!["bug"]);

    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/issues/2/labels/bug"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    svc.unlabel(&test_repo(), 2, &["bug".into()]).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    let delete_seen = requests.iter().any(|r| {
        r.method == wiremock::http::Method::DELETE
            && r.url.path() == "/repos/acme/widgets/issues/2/labels/bug"
    });
    assert!(delete_seen, "DELETE issue label request not sent");
    // The repository label must NOT be deleted (that would remove it repo-wide).
    let repo_label_deleted = requests.iter().any(|r| {
        r.method == wiremock::http::Method::DELETE
            && r.url.path() == "/repos/acme/widgets/labels/bug"
    });
    assert!(
        !repo_label_deleted,
        "unlabel must not delete the repository label"
    );
}

#[tokio::test]
async fn issue_labels_url_encodes_spaces() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/2/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    mount_issue_get(&server, 2, issue_json(2, "open", "Labeled")).await;
    let svc = service(&server);
    svc.label(&test_repo(), 2, &["good first issue".into()])
        .await
        .unwrap();
}

#[tokio::test]
async fn issue_list_labels_paginates() {
    let server = MockServer::start().await;
    let page2_url = format!("{}/repos/acme/widgets/labels?page=2", server.uri());
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page2_url}>; rel=\"next\""))
                .set_body_json(json!([ { "name": "bug", "color": "d73a4a" } ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "enhancement", "color": "a2eeef", "description": "New feature" }
        ])))
        .mount(&server)
        .await;
    let svc = service(&server);
    let labels = svc.list_labels(&test_repo(), 0).await.unwrap();
    assert_eq!(labels.len(), 2);
    assert_eq!(labels[0].name, "bug");
    assert_eq!(labels[1].description.as_deref(), Some("New feature"));
}

#[tokio::test]
async fn issue_assign_and_unassign() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/6/assignees"))
        .and(body_json(json!({ "assignees": ["bob"] })))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_json(6, "open", "Assigned")))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/issues/6/assignees"))
        .and(body_json(json!({ "assignees": ["bob"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(6, "open", "Unassigned")))
        .mount(&server)
        .await;
    mount_issue_get(&server, 6, issue_json(6, "open", "Assigned")).await;
    let svc = service(&server);
    let issue = svc.assign(&test_repo(), 6, &["bob".into()]).await.unwrap();
    assert_eq!(issue.assignees, vec!["bob"]);
    svc.unassign(&test_repo(), 6, &["bob".into()])
        .await
        .unwrap();
    let reqs = server.received_requests().await.unwrap();
    assert!(reqs
        .iter()
        .any(|r| r.method == wiremock::http::Method::DELETE
            && r.url.path() == "/repos/acme/widgets/issues/6/assignees"));
}

// ===========================================================================
// 3. CommentService
// ===========================================================================

#[tokio::test]
async fn comment_create_preserves_markdown() {
    let server = MockServer::start().await;
    let md = "## Heading\n\n- item **bold**\n\n```rust\nfn main() {}\n```\n";
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .and(body_json(json!({ "body": md })))
        .respond_with(ResponseTemplate::new(201).set_body_json(comment_json(100, "bob", md)))
        .mount(&server)
        .await;
    let svc = CommentService::new(client(&server));
    let c = svc
        .create(
            &test_repo(),
            1,
            &CommentCreateOptions {
                body: md.to_string(),
            },
        )
        .await
        .unwrap();
    assert_eq!(c.body, md);
    assert_eq!(c.author, "bob");
}

#[tokio::test]
async fn comment_create_rejects_empty_body() {
    let server = MockServer::start().await;
    let svc = CommentService::new(client(&server));
    for body in ["", "   \n\t ", "\n\n"] {
        let err = svc
            .create(
                &test_repo(),
                1,
                &CommentCreateOptions {
                    body: body.to_string(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, GitHubError::Validation { .. }), "{body:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn comment_list_paginates_and_respects_limit() {
    let server = MockServer::start().await;
    let page2_url = format!(
        "{}/repos/acme/widgets/issues/1/comments?per_page=2&page=2",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page2_url}>; rel=\"next\""))
                .set_body_json(json!([
                    comment_json(1, "alice", "first"),
                    comment_json(2, "bob", "second"),
                ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([comment_json(3, "carol", "third")])),
        )
        .mount(&server)
        .await;
    let svc = CommentService::new(client(&server));
    let all = svc
        .list(
            &test_repo(),
            1,
            &CommentListOptions {
                limit: 0,
                page: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(),
        vec!["first", "second", "third"]
    );
    // Limit smaller than a single page.
    let limited = svc
        .list(
            &test_repo(),
            1,
            &CommentListOptions {
                limit: 1,
                page: Some(1),
            },
        )
        .await
        .unwrap();
    assert_eq!(limited.len(), 1);
}

#[tokio::test]
async fn comment_list_forbidden_maps_to_unauthorized() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "message": "Resource not accessible by personal access token"
        })))
        .mount(&server)
        .await;
    let svc = CommentService::new(client(&server));
    let err = svc
        .list(
            &test_repo(),
            1,
            &CommentListOptions {
                limit: 10,
                page: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Unauthorized { status: 403, .. }));
    assert!(err.to_string().contains("Resource not accessible"));
}

// ===========================================================================
// 4. Serialization of GitHub API payloads
// ===========================================================================

#[test]
fn gh_issue_deserializes_full_payload_and_tolerates_extras() {
    let payload = json!({
        "number": 1,
        "title": "T",
        "body": null,
        "state": "open",
        "user": { "login": "alice", "extra_field": true },
        "assignees": [ { "login": "bob" } ],
        "labels": [ { "name": "bug", "color": "d73a4a", "description": null } ],
        "milestone": { "number": 2, "title": "v1", "state": "open" },
        "created_at": "2026-01-02T03:04:05Z",
        "updated_at": "2026-01-03T04:05:06Z",
        "html_url": "https://github.com/o/r/issues/1",
        "comments": 3,
        "pull_request": null,
        "unknown_future_field": { "nested": [1, 2, 3] }
    });
    let gh: GhIssue = serde_json::from_value(payload).unwrap();
    let out = IssueJson::from_api(&gh);
    assert_eq!(out.author, "alice");
    assert_eq!(out.body, "");
    assert_eq!(out.milestone.as_deref(), Some("v1"));
    assert_eq!(out.assignees, vec!["bob"]);
    assert!(!out.is_pull_request);
}

#[test]
fn issue_json_roundtrip_is_stable() {
    let server_payload = issue_json(12, "open", "Stable");
    let gh: GhIssue = serde_json::from_value(server_payload).unwrap();
    let issue = IssueJson::from_api(&gh);
    let v = serde_json::to_value(&issue).unwrap();
    // Stable keys.
    for key in [
        "number",
        "title",
        "state",
        "author",
        "assignees",
        "labels",
        "created_at",
        "updated_at",
        "closed_at",
        "body",
        "url",
        "is_pull_request",
    ] {
        assert!(v.get(key).is_some(), "missing key {key}");
    }
    assert_eq!(v["number"], 12);
    assert_eq!(v["author"], "alice");
    // Round-trip.
    let back: IssueJson = serde_json::from_value(v).unwrap();
    assert_eq!(back, issue);
}

#[test]
fn list_envelope_serializes_stably() {
    let gh: GhIssue = serde_json::from_value(issue_json(1, "open", "One")).unwrap();
    let list = IssueListJson {
        repository: "acme/widgets".into(),
        count: 1,
        items: vec![IssueJson::from_api(&gh)],
    };
    let v: Value = serde_json::from_str(&to_json(&list, false).unwrap()).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 1);
    // `--pretty` produces indented output with the same content.
    let pretty = to_json(&list, true).unwrap();
    assert!(pretty.contains('\n'));
    let pv: Value = serde_json::from_str(&pretty).unwrap();
    assert_eq!(v, pv);
}

#[test]
fn json_output_is_compact_without_pretty() {
    let f = OutputFormatter::plain();
    let list = IssueListJson {
        repository: "acme/widgets".into(),
        count: 0,
        items: vec![],
    };
    let text = f.issue_table(&list);
    assert!(text.contains("No issues found"));
}

// ===========================================================================
// 5. HTTP errors
// ===========================================================================

async fn status_err(server: &MockServer, status: u16, body: Value) -> GitHubError {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
    service(server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error")
}

#[tokio::test]
async fn http_401_unauthorized() {
    let server = MockServer::start().await;
    let err = status_err(&server, 401, json!({ "message": "Bad credentials" })).await;
    assert!(matches!(err, GitHubError::Unauthorized { status: 401, .. }));
    assert!(err.to_string().contains("Bad credentials"));
}

#[tokio::test]
async fn http_404_not_found() {
    let server = MockServer::start().await;
    let err = status_err(&server, 404, json!({ "message": "Not Found" })).await;
    assert!(matches!(err, GitHubError::NotFound { status: 404, .. }));
    assert!(err.to_string().contains("Not Found"));
}

#[tokio::test]
async fn http_422_validation() {
    let server = MockServer::start().await;
    let err = status_err(
        &server,
        422,
        json!({ "message": "Validation Failed", "errors": [{ "message": "Invalid label" }] }),
    )
    .await;
    assert!(matches!(err, GitHubError::Validation { status: 422, .. }));
    assert!(err.to_string().contains("Invalid label"));
}

#[tokio::test]
async fn http_500_has_plain_fallback_message() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(ResponseTemplate::new(500).set_body_string("oops"))
        .mount(&server)
        .await;
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    match err {
        GitHubError::Api { status: 500, .. } => {}
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn http_rate_limit_403_with_reset() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("x-ratelimit-reset", "9999999999")
                .set_body_json(json!({ "message": "API rate limit exceeded" })),
        )
        .mount(&server)
        .await;
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    match err {
        GitHubError::RateLimited {
            status,
            retry_after_seconds,
        } => {
            assert_eq!(status, 403);
            assert!(retry_after_seconds > 0);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(err.to_string().contains("rate limit"));
}

#[tokio::test]
async fn http_rate_limit_429_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "45")
                .set_body_json(json!({ "message": "secondary rate limit" })),
        )
        .mount(&server)
        .await;
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    assert!(matches!(
        err,
        GitHubError::RateLimited {
            status: 429,
            retry_after_seconds: 45
        }
    ));
}

#[tokio::test]
async fn http_403_forbidden_with_reset_header_is_unauthorized_not_rate_limited() {
    let server = MockServer::start().await;
    let reset = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3000)
        .to_string();
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("x-ratelimit-remaining", "4999")
                .insert_header("x-ratelimit-reset", reset.as_str())
                .set_body_json(json!({ "message": "Resource not accessible by integration" })),
        )
        .mount(&server)
        .await;
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    assert!(
        matches!(err, GitHubError::Unauthorized { status: 403, .. }),
        "403 forbidden must not become RateLimited: {err:?}"
    );
    assert!(!err.to_string().contains("rate limit"));
}

#[tokio::test]
async fn http_get_retries_transient_503_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(fixtures::issue_json(99, "open", "Recovered")),
        )
        .mount(&server)
        .await;
    let issue = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect("second attempt should succeed");
    assert_eq!(issue.title, "Recovered");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2, "GET must be retried once after 503");
}

#[tokio::test]
async fn http_get_retry_is_bounded_on_persistent_503() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .mount(&server)
        .await;
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    assert!(matches!(err, GitHubError::Api { status: 503, .. }));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3, "retry attempts must be bounded");
}

#[tokio::test]
async fn http_post_is_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(503).set_body_string("unavailable"))
        .mount(&server)
        .await;
    let err = service(&server)
        .create(
            &test_repo(),
            &IssueCreateOptions {
                title: "x".into(),
                body: None,
                labels: vec![],
                assignees: vec![],
                milestone: None,
            },
        )
        .await
        .expect_err("expected error");
    assert!(matches!(err, GitHubError::Api { status: 503, .. }));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1, "non-idempotent POST must not be retried");
}

#[tokio::test]
async fn http_get_does_not_sleep_when_retry_after_exceeds_cap() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "45")
                .set_body_json(json!({ "message": "secondary rate limit" })),
        )
        .mount(&server)
        .await;
    let started = std::time::Instant::now();
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    assert!(matches!(
        err,
        GitHubError::RateLimited {
            status: 429,
            retry_after_seconds: 45
        }
    ));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "client must not block for Retry-After longer than its retry cap"
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn http_get_retries_429_with_zero_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .set_body_json(json!({ "message": "secondary rate limit" })),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(fixtures::issue_json(99, "open", "After 429")),
        )
        .mount(&server)
        .await;
    let issue = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect("retry after 429 should succeed");
    assert_eq!(issue.title, "After 429");
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn http_send_json_opt_and_or_empty_reject_invalid_json() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/7/cancel"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>proxy error</html>"))
        .mount(&server)
        .await;
    let client = GitHubClient::with_base_and_token(&server.uri(), "t").unwrap();
    let err = client
        .send_json_or_empty(
            reqwest::Method::POST,
            "/repos/acme/widgets/actions/runs/7/cancel",
        )
        .await
        .expect_err("non-JSON body must be a decode error");
    assert!(matches!(err, GitHubError::Decode(_)), "{err:?}");
    let err = client
        .send_json_opt::<Value>(
            reqwest::Method::POST,
            "/repos/acme/widgets/actions/runs/7/cancel",
        )
        .await
        .expect_err("non-JSON body must be a decode error");
    assert!(matches!(err, GitHubError::Decode(_)), "{err:?}");
}

#[tokio::test]
async fn http_send_json_opt_accepts_empty_and_valid_bodies() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/7/cancel"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/actions/runs/8/cancel"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "queued" })))
        .mount(&server)
        .await;
    let client = GitHubClient::with_base_and_token(&server.uri(), "t").unwrap();
    let empty = client
        .send_json_opt::<Value>(
            reqwest::Method::POST,
            "/repos/acme/widgets/actions/runs/7/cancel",
        )
        .await
        .expect("204 is not an error");
    assert!(empty.is_none());
    let value = client
        .send_json_opt::<Value>(
            reqwest::Method::POST,
            "/repos/acme/widgets/actions/runs/8/cancel",
        )
        .await
        .expect("valid JSON decodes")
        .expect("some value");
    assert_eq!(value["status"], "queued");
}

#[tokio::test]
async fn http_malformed_json_is_decode_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{not json"))
        .mount(&server)
        .await;
    let err = service(&server)
        .view(&test_repo(), 99)
        .await
        .expect_err("expected error");
    assert!(matches!(err, GitHubError::Decode(_)));
}

#[tokio::test]
async fn http_timeout_is_reported() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/99"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(600))
                .set_body_json(issue_json(99, "open", "Slow")),
        )
        .mount(&server)
        .await;
    let client = GitHubClient::build(
        server.uri().as_str(),
        Some(zeroize::Zeroizing::new("test-token".into())),
        Duration::from_millis(100),
    )
    .unwrap();
    let svc = IssueService::new(client);
    let err = svc.view(&test_repo(), 99).await.expect_err("timeout");
    assert!(matches!(err, GitHubError::Timeout { .. }), "{err:?}");
}

#[tokio::test]
async fn token_is_sent_as_bearer_and_never_in_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1"))
        .and(header("authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;
    let svc = service(&server);
    let err = svc.view(&test_repo(), 1).await.unwrap_err();
    assert!(!err.to_string().contains("test-token"));
    assert!(!format!("{err:?}").contains("test-token"));
    // The server did receive the Authorization header.
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(
        reqs[0]
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        "Bearer test-token"
    );
}

#[tokio::test]
async fn missing_token_is_allowed_for_public_reads() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(1, "open", "Public")))
        .mount(&server)
        .await;
    let client = GitHubClient::build(server.uri().as_str(), None, Duration::from_secs(5)).unwrap();
    let svc = IssueService::new(client);
    let issue = svc.view(&test_repo(), 1).await.unwrap();
    assert_eq!(issue.number, 1);
    let reqs = server.received_requests().await.unwrap();
    assert!(reqs[0].headers.get("authorization").is_none());
}

// ===========================================================================
// 6. Pagination
// ===========================================================================

#[tokio::test]
async fn pagination_follows_link_header_across_pages() {
    let server = MockServer::start().await;
    let page2 = format!("{}/repos/acme/widgets/issues?page=2", server.uri());
    let page3 = format!("{}/repos/acme/widgets/issues?page=3", server.uri());
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!("<{page2}>; rel=\"next\", <{page3}>; rel=\"last\""),
                )
                .set_body_json(json!([
                    issue_json(1, "open", "one"),
                    issue_json(2, "open", "two"),
                ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page3}>; rel=\"next\""))
                .set_body_json(json!([issue_json(3, "open", "three")])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("page", "3"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([issue_json(4, "open", "four")])),
        )
        .mount(&server)
        .await;

    let svc = service(&server);
    let all = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 0,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|i| i.number).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );

    let limited = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 3,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(limited.len(), 3);

    // Explicit single page stops after that page.
    let one_page = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 30,
                page: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(one_page.len(), 2);
}

#[test]
fn pagination_helpers_parse_link_and_page() {
    let h = "<https://api.github.com/x?page=2>; rel=\"next\", <https://api.github.com/x?page=9>; rel=\"last\"";
    let next = parse_next_link(h).unwrap();
    assert_eq!(extract_page_param(&next), Some(2));
    assert_eq!(
        parse_next_link("<https://api.github.com/x?page=9>; rel=\"last\""),
        None
    );
}

#[tokio::test]
async fn pagination_stops_on_empty_page_without_link() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let svc = service(&server);
    let labels = svc.list_labels(&test_repo(), 0).await.unwrap();
    assert!(labels.is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

// ===========================================================================
// 6b. PAG-001 regressions: `--page N` combined with `--limit 0`
// ===========================================================================

/// `--page N --limit 0` must return the whole requested page (never an empty
/// list) for every list command, while `--page N --limit K` still truncates.
#[tokio::test]
async fn pag_001_issue_list_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    // `per_page` mirrors the requested limit (1..=100), and every page
    // carries the same three issues so the assertions only depend on what the
    // client does with the response.
    let issues = json!([
        issue_json(11, "open", "eleven"),
        issue_json(12, "open", "twelve"),
        issue_json(13, "open", "thirteen"),
    ]);
    for per_page in ["1", "2", "100"] {
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/issues"))
            .and(query_param("per_page", per_page))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(issues.clone()))
            .mount(&server)
            .await;
    }
    let svc = service(&server);
    // limit 0 + page 2 → whole page (3 items), never an empty list.
    let page = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 0,
                page: Some(2),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|i| i.number).collect::<Vec<_>>(),
        vec![11, 12, 13]
    );
    // limit 2 + page 2 → truncated to 2 items.
    let limited = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 2,
                page: Some(2),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        limited.iter().map(|i| i.number).collect::<Vec<_>>(),
        vec![11, 12]
    );
    // limit 0 + an empty page → empty list, no error.
    let server_empty = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("page", "9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server_empty)
        .await;
    let none = service(&server_empty)
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 0,
                page: Some(9),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(none.is_empty());
}

#[tokio::test]
async fn pag_001_issue_search_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 3,
            "incomplete_results": false,
            "items": [
                issue_json(21, "open", "a"),
                issue_json(22, "open", "b"),
                issue_json(23, "open", "c")
            ]
        })))
        .mount(&server)
        .await;
    let svc = service(&server);
    let page = svc
        .search(
            &test_repo(),
            &IssueSearchOptions {
                query: "bug".into(),
                type_: rtools::github::issue::SearchType::Issue,
                state: None,
                reason: None,
                limit: 0,
                page: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|i| i.number).collect::<Vec<_>>(),
        vec![21, 22, 23]
    );
}

#[tokio::test]
async fn pag_001_comment_list_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    let comments = json!([
        comment_json(11, "alice", "first"),
        comment_json(12, "bob", "second"),
        comment_json(13, "carol", "third"),
    ]);
    for per_page in ["1", "2", "100"] {
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/issues/1/comments"))
            .and(query_param("per_page", per_page))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(comments.clone()))
            .mount(&server)
            .await;
    }
    let svc = CommentService::new(client(&server));
    let page = svc
        .list(
            &test_repo(),
            1,
            &CommentListOptions {
                limit: 0,
                page: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(),
        vec!["first", "second", "third"]
    );
    let limited = svc
        .list(
            &test_repo(),
            1,
            &CommentListOptions {
                limit: 2,
                page: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(limited.len(), 2);
}

#[tokio::test]
async fn pag_001_label_list_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    let labels = json!([
        label_api_json("bug", "d73a4a", None),
        label_api_json("docs", "0075ca", None),
        label_api_json("enhancement", "a2eeef", None),
    ]);
    for per_page in ["1", "2", "100"] {
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/labels"))
            .and(query_param("per_page", per_page))
            .and(query_param("page", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(labels.clone()))
            .mount(&server)
            .await;
    }
    let svc = rtools::github::LabelService::new(client(&server));
    let page = svc.list(&test_repo(), 0, Some(2)).await.unwrap();
    assert_eq!(
        page.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        vec!["bug", "docs", "enhancement"]
    );
    let limited = svc.list(&test_repo(), 2, Some(2)).await.unwrap();
    assert_eq!(limited.len(), 2);
}

#[tokio::test]
async fn pag_001_milestone_list_page_with_limit_zero_returns_whole_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(query_param("state", "open"))
        .and(query_param("per_page", "100"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            milestone_json(11, "v1.1", "open", 0, 0),
            milestone_json(12, "v1.2", "open", 0, 0),
        ])))
        .mount(&server)
        .await;
    let svc = rtools::github::MilestoneService::new(client(&server));
    let page = svc
        .list(&test_repo(), IssueState::Open, 0, Some(2))
        .await
        .unwrap();
    assert_eq!(
        page.iter().map(|m| m.number).collect::<Vec<_>>(),
        vec![11, 12]
    );
}

/// Malformed `Link` headers must be treated as "no next page" (never followed,
/// never turned into an error) both for single-page and multi-page reads.
#[tokio::test]
async fn pag_001_malformed_link_header_is_ignored() {
    let malformed = [
        "garbage",
        "<>; rel=\"next\"",
        "<not a url>; rel=\"next\"",
        "<javascript:alert(1)>; rel=\"next\"",
        "<https://example.com/foreign?page=2>; rel=\"next\"",
        "<https://api.github.com/x?page=2>; rel=\"last\"",
        "<https://api.github.com/x?page=2>",
    ];
    for header in malformed {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/labels"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("link", header)
                    .set_body_json(json!([label_api_json("bug", "d73a4a", None)])),
            )
            .mount(&server)
            .await;
        let svc = rtools::github::LabelService::new(client(&server));
        // Full pagination: one page only, no follow-up request.
        let all = svc.list(&test_repo(), 0, None).await.unwrap();
        assert_eq!(all.len(), 1, "header {header:?}");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "header {header:?} must not trigger another page request"
        );
        // Single page via `--page`: has no next page.
        let page = svc.list(&test_repo(), 0, Some(1)).await.unwrap();
        assert_eq!(page.len(), 1, "header {header:?}");
    }
}

/// A `Link` header that points at a foreign host is not followed even when it
/// is syntactically valid.
#[tokio::test]
async fn pag_001_foreign_link_host_is_not_followed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", "<https://evil.example/steal?page=2>; rel=\"next\"")
                .set_body_json(json!([issue_json(1, "open", "one")])),
        )
        .mount(&server)
        .await;
    let svc = service(&server);
    let all = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                limit: 0,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// `--page N --limit 0` through the CLI prints the whole page (not an empty
/// list) as JSON for issue list, issue comments and label list.
#[tokio::test]
async fn pag_001_cli_page_with_limit_zero_prints_whole_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            issue_json(1, "open", "one"),
            issue_json(2, "open", "two"),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/1/comments"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            comment_json(1, "alice", "first"),
            comment_json(2, "bob", "second"),
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            label_api_json("bug", "d73a4a", None),
            label_api_json("docs", "0075ca", None),
        ])))
        .mount(&server)
        .await;

    let run = |args: &[&str]| {
        let output = Command::new(bin())
            .args(args)
            .env("GITHUB_TOKEN", "test-token")
            .env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let base = [
        "git",
        "issue",
        "list",
        "--repo",
        "acme/widgets",
        "--api-url",
    ];
    let mut args = base.to_vec();
    let uri = server.uri();
    args.extend([uri.as_str(), "--page", "1", "--limit", "0", "--json"]);
    let list = run(&args);
    assert_eq!(list["count"], 2);

    let uri = server.uri();
    let comments = run(&[
        "git",
        "issue",
        "comments",
        "1",
        "--repo",
        "acme/widgets",
        "--api-url",
        &uri,
        "--page",
        "1",
        "--limit",
        "0",
        "--json",
    ]);
    assert_eq!(comments["count"], 2);

    let uri = server.uri();
    let labels = run(&[
        "git",
        "label",
        "list",
        "--repo",
        "acme/widgets",
        "--api-url",
        &uri,
        "--page",
        "1",
        "--json",
    ]);
    assert_eq!(labels["count"], 2);
}

// ===========================================================================
// 7. CLI arguments
// ===========================================================================

#[test]
fn cli_issue_help_lists_all_subcommands() {
    let out = Command::new(bin())
        .args(["git", "issue", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for sub in [
        "list", "view", "create", "edit", "close", "reopen", "search", "comment", "comments",
        "label", "unlabel", "assign", "unassign", "labels",
    ] {
        assert!(s.contains(sub), "subcommand {sub:?} missing:\n{s}");
    }
}

#[test]
fn cli_list_help_has_required_flags() {
    let out = Command::new(bin())
        .args(["git", "issue", "list", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--state",
        "--author",
        "--assignee",
        "--label",
        "--limit",
        "--page",
        "--json",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in list --help:\n{s}"
        );
    }
}

#[test]
fn cli_create_help_has_required_flags() {
    let out = Command::new(bin())
        .args(["git", "issue", "create", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--title",
        "--body",
        "--labels",
        "--assignees",
        "--milestone",
    ] {
        assert!(
            s.contains(flag),
            "flag {flag:?} missing in create --help:\n{s}"
        );
    }
}

#[test]
fn cli_comment_help_has_file_flag() {
    let out = Command::new(bin())
        .args(["git", "issue", "comment", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("--file"), "flag --file missing:\n{s}");
}

#[tokio::test]
async fn cli_invalid_state_is_usage_error() {
    let server = MockServer::start().await;
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args([
            "git",
            "issue",
            "list",
            "--repo",
            "acme/widgets",
            "--state",
            "bogus",
        ])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid --state"));
}

#[test]
fn cli_unsupported_format_is_usage_error() {
    let out = Command::new(bin())
        .args([
            "git",
            "issue",
            "list",
            "--format",
            "csv",
            "--repo",
            "acme/widgets",
        ])
        .env("GITHUB_TOKEN", "test-token")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not supported"));
}

#[test]
fn cli_missing_required_label_flag_is_usage_error() {
    let out = Command::new(bin())
        .args(["git", "issue", "label", "1"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cli_non_numeric_issue_number_is_usage_error() {
    let out = Command::new(bin())
        .args(["git", "issue", "view", "abc"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn cli_token_from_env_is_not_printed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
        )
        .mount(&server)
        .await;
    let secret = "ghp_SUPERSECRETTOKEN123456";
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args(["git", "issue", "list", "--repo", "acme/widgets"])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", secret)
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!combined.contains(secret), "token leaked: {combined}");
}

#[tokio::test]
async fn cli_list_json_output_shape() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([issue_json(
            11,
            "open",
            "JSON issue"
        ),])))
        .mount(&server)
        .await;
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args(["git", "issue", "list", "--json", "--repo", "acme/widgets"])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 1);
    assert_eq!(v["items"][0]["number"], 11);
    assert_eq!(v["items"][0]["title"], "JSON issue");
    assert_eq!(v["items"][0]["state"], "open");
    assert_eq!(v["items"][0]["author"], "alice");
    assert_eq!(
        v["items"][0]["url"],
        "https://github.com/acme/widgets/issues/11"
    );
}

#[tokio::test]
async fn cli_view_text_output_contains_expected_fields() {
    let server = MockServer::start().await;
    mount_issue_get(&server, 42, issue_json(42, "open", "Detail issue")).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/42/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([comment_json(
                1,
                "carol",
                "**hello**"
            )])),
        )
        .mount(&server)
        .await;
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args(["git", "issue", "view", "42", "--repo", "acme/widgets"])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    for needle in [
        "#42",
        "Detail issue",
        "OPEN",
        "alice",
        "bob",
        "bug",
        "2026-01-02T03:04:05Z",
        "2026-01-03T04:05:06Z",
        "**markdown**",
        "@carol",
        "**hello**",
        "https://github.com/acme/widgets/issues/42",
    ] {
        assert!(s.contains(needle), "view output missing {needle:?}:\n{s}");
    }
}

#[tokio::test]
async fn cli_view_json_output_shape() {
    let server = MockServer::start().await;
    mount_issue_get(&server, 42, issue_json(42, "closed", "Closed detail")).await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues/42/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args([
            "git",
            "issue",
            "view",
            "42",
            "--json",
            "--repo",
            "acme/widgets",
        ])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["issue"]["number"], 42);
    assert_eq!(v["issue"]["state"], "closed");
    assert_eq!(v["comments"], json!([]));
}

#[tokio::test]
async fn cli_comment_from_file_preserves_markdown() {
    let server = MockServer::start().await;
    let md = "# Report\r\n\r\n- **bold** item\r\n";
    let expected = md.replace("\r\n", "\n");
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues/3/comments"))
        .and(body_json(json!({ "body": expected })))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(comment_json(55, "alice", &expected)),
        )
        .mount(&server)
        .await;
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("comment.md");
    fs::write(&file, md).unwrap();
    let out = Command::new(bin())
        .args([
            "git",
            "issue",
            "comment",
            "3",
            "--json",
            "--repo",
            "acme/widgets",
        ])
        .arg("--file")
        .arg(&file)
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["issue"], 3);
    assert_eq!(v["comment"]["body"], expected);
}

#[tokio::test]
async fn cli_comment_empty_body_is_usage_error() {
    let server = MockServer::start().await;
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args([
            "git",
            "issue",
            "comment",
            "3",
            "   ",
            "--repo",
            "acme/widgets",
        ])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("empty"));
}

#[tokio::test]
async fn cli_comment_file_missing_is_runtime_error() {
    let server = MockServer::start().await;
    let dir = TempDir::new().unwrap();
    let out = Command::new(bin())
        .args(["git", "issue", "comment", "3", "--repo", "acme/widgets"])
        .arg("--file")
        .arg(dir.path().join("nope.md"))
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot read"));
}

#[tokio::test]
async fn cli_create_non_interactive_without_title_is_usage_error() {
    let server = MockServer::start().await;
    let dir = TempDir::new().unwrap();
    // stdin is piped (not a TTY) in tests, so create must fail with code 2.
    let out = Command::new(bin())
        .args(["git", "issue", "create", "--repo", "acme/widgets"])
        .arg("--workspace")
        .arg(dir.path())
        .arg("--api-url")
        .arg(server.uri())
        .env("GITHUB_TOKEN", "test-token")
        .env("RTOOLS_GITHUB_CONFIG", "/nonexistent")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("--title"));
}

#[tokio::test]
async fn cli_create_and_close_json_roundtrip() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(issue_json(
            77,
            "open",
            "Created via CLI",
        )))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/77"))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(
            77,
            "closed",
            "Created via CLI",
        )))
        .mount(&server)
        .await;
    let dir = TempDir::new().unwrap();
    let run = |args: &[&str]| {
        let mut cmd = Command::new(bin());
        cmd.args(args)
            .arg("--workspace")
            .arg(dir.path())
            .arg("--api-url")
            .arg(server.uri())
            .env("GITHUB_TOKEN", "test-token")
            .env("RTOOLS_GITHUB_CONFIG", "/nonexistent");
        cmd.output().unwrap()
    };
    let created = run(&[
        "git",
        "issue",
        "create",
        "--title",
        "Created via CLI",
        "--json",
        "--repo",
        "acme/widgets",
    ]);
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let v: Value = serde_json::from_slice(&created.stdout).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["issue"]["number"], 77);

    let closed = run(&[
        "git",
        "issue",
        "close",
        "77",
        "--json",
        "--repo",
        "acme/widgets",
    ]);
    assert!(
        closed.status.success(),
        "{}",
        String::from_utf8_lossy(&closed.stderr)
    );
    let v: Value = serde_json::from_slice(&closed.stdout).unwrap();
    assert_eq!(v["changed"], true);
    assert_eq!(v["issue"]["state"], "closed");
}

// ===========================================================================
// 8. JSON output / stable structure & formatter
// ===========================================================================

#[test]
fn formatter_plain_table_has_no_ansi_escape() {
    let gh: GhIssue = serde_json::from_value(issue_json(1, "open", "Open one")).unwrap();
    let list = IssueListJson {
        repository: "acme/widgets".into(),
        count: 1,
        items: vec![IssueJson::from_api(&gh)],
    };
    let text = OutputFormatter::plain().issue_table(&list);
    assert!(
        !text.contains("\x1b["),
        "plain output must not contain ANSI codes"
    );
    assert!(text.contains("#1"));
    assert!(text.contains("OPEN"));
    assert!(text.contains("Open one"));
}

#[test]
fn formatter_colored_table_uses_status_colors() {
    use rtools::github::format::Color;
    let gh: GhIssue = serde_json::from_value(issue_json(1, "closed", "Closed one")).unwrap();
    let list = IssueListJson {
        repository: "acme/widgets".into(),
        count: 1,
        items: vec![IssueJson::from_api(&gh)],
    };
    let fmt = OutputFormatter::with_color(Color { enabled: true });
    let text = fmt.issue_table(&list);
    assert!(text.contains("\x1b[31mCLOSED\x1b[0m"), "{text}");
    let open: GhIssue = serde_json::from_value(issue_json(2, "open", "Open one")).unwrap();
    let list = IssueListJson {
        repository: "acme/widgets".into(),
        count: 1,
        items: vec![IssueJson::from_api(&open)],
    };
    assert!(fmt.issue_table(&list).contains("\x1b[32mOPEN\x1b[0m"));
}

#[test]
fn config_serialization_never_prints_token_in_debug() {
    let cfg = GitHubConfig::with_token("ghp_secret_value");
    assert!(!format!("{cfg:?}").contains("ghp_secret_value"));
    assert!(cfg.token().is_some());
    assert!(!cfg.api_base().ends_with('/'));
}

#[test]
fn config_file_and_env_precedence_via_cli_env() {
    // Explicit config file with a token; GITHUB_TOKEN must still win.
    let cfg_file = GitHubConfigFile {
        token: Some("file-token".into()),
        ..Default::default()
    };
    let resolved = rtools::github::config::resolve_token(&cfg_file, |k| {
        (k == "GITHUB_TOKEN").then(|| "env-token".into())
    });
    assert_eq!(resolved.as_deref(), Some("env-token"));
    assert!(GitHubConfig::from_file_and_env(Some(cfg_file))
        .token()
        .is_some());
}

#[test]
fn cli_usage_lists_scriptable_json_flag_for_every_subcommand() {
    for sub in [
        "list", "view", "create", "edit", "close", "reopen", "search", "comment", "comments",
        "label", "unlabel", "assign", "unassign", "labels",
    ] {
        let out = Command::new(bin())
            .args(["git", "issue", sub, "--help"])
            .output()
            .unwrap();
        assert!(out.status.success(), "issue {sub} --help failed");
        let s = String::from_utf8_lossy(&out.stdout);
        assert!(
            s.contains("--json"),
            "issue {sub} --help lacks --json:\n{s}"
        );
    }
}

// ===========================================================================
// 11. GitHubService (`github check`) and output formatter additions
// ===========================================================================

async fn mount_user(server: &MockServer, login: &str) {
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "login": login })))
        .mount(server)
        .await;
}

async fn mount_root(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(server)
        .await;
}

async fn mount_repo_ok(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets",
            "html_url": "https://github.com/acme/widgets",
            "default_branch": "main",
            "private": false
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn service_check_all_ok() {
    let server = MockServer::start().await;
    mount_root(&server).await;
    mount_user(&server, "octocat").await;
    mount_repo_ok(&server).await;
    let svc = GitHubService::new(client(&server));
    let check = svc.check(Some(&test_repo())).await;
    assert_eq!(check.status, "ok");
    assert!(check.api_reachable);
    assert!(check.token_present);
    assert!(check.token_valid);
    assert_eq!(check.username.as_deref(), Some("octocat"));
    assert_eq!(check.repository.as_deref(), Some("acme/widgets"));
    assert!(check.repository_accessible);
    assert!(check.message.is_none());
    assert!(check.passed());
}

#[tokio::test]
async fn service_check_invalid_token_reports_both_token_and_repo_state() {
    let server = MockServer::start().await;
    mount_root(&server).await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })),
        )
        .mount(&server)
        .await;
    mount_repo_ok(&server).await;
    let svc = GitHubService::new(client(&server));
    let check = svc.check(Some(&test_repo())).await;
    assert_eq!(check.status, "error");
    assert!(check.api_reachable);
    assert!(check.token_present);
    assert!(!check.token_valid);
    assert!(check.username.is_none());
    assert!(check.repository_accessible);
    assert!(check.message.as_deref().unwrap().contains("rejected"));
    assert!(!check.passed());
}

#[tokio::test]
async fn service_check_repository_forbidden_is_error() {
    let server = MockServer::start().await;
    mount_root(&server).await;
    mount_user(&server, "octocat").await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({ "message": "Forbidden" })))
        .mount(&server)
        .await;
    let svc = GitHubService::new(client(&server));
    let check = svc.check(Some(&test_repo())).await;
    assert_eq!(check.status, "error");
    assert!(check.token_valid);
    assert!(!check.repository_accessible);
    assert!(check.message.as_deref().unwrap().contains("not authorized"));
}

#[tokio::test]
async fn service_check_without_token_skips_user_endpoint() {
    let server = MockServer::start().await;
    mount_root(&server).await;
    mount_repo_ok(&server).await;
    // `/user` is not mounted: any request to it would 404 and fail the check.
    let bare = GitHubClient::build(&server.uri(), None, std::time::Duration::from_secs(5)).unwrap();
    let svc = GitHubService::new(bare);
    let check = svc.check(Some(&test_repo())).await;
    assert_eq!(check.status, "unauthenticated");
    assert!(!check.token_present);
    assert!(!check.token_valid);
    assert!(check.repository_accessible);
    assert!(check.passed());
}

#[tokio::test]
async fn service_check_without_repo_still_checks_api_and_token() {
    let server = MockServer::start().await;
    mount_root(&server).await;
    mount_user(&server, "octocat").await;
    let svc = GitHubService::new(client(&server));
    let check = svc.check(None).await;
    assert_eq!(check.status, "ok");
    assert!(check.repository.is_none());
    assert!(!check.repository_accessible);
}

#[tokio::test]
async fn service_check_handles_500_on_root_as_reachable() {
    // Any HTTP response proves API reachability; the token check then decides.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({ "message": "boom" })))
        .mount(&server)
        .await;
    mount_user(&server, "octocat").await;
    mount_repo_ok(&server).await;
    let svc = GitHubService::new(client(&server));
    let check = svc.check(Some(&test_repo())).await;
    assert!(check.api_reachable);
    assert_eq!(check.status, "ok");
}

#[tokio::test]
async fn service_repo_info_uses_api_metadata() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "full_name": "acme/widgets",
            "html_url": "https://github.com/acme/widgets",
            "description": "Widgets",
            "default_branch": "main",
            "private": true
        })))
        .mount(&server)
        .await;
    let svc = GitHubService::new(client(&server));
    let info = svc.repo_info(&test_repo()).await.unwrap();
    assert_eq!(info.owner, "acme");
    assert_eq!(info.name, "widgets");
    assert_eq!(info.full_name, "acme/widgets");
    assert_eq!(info.url, "https://github.com/acme/widgets");
    assert_eq!(info.description.as_deref(), Some("Widgets"));
    assert_eq!(info.default_branch.as_deref(), Some("main"));
    assert!(info.private);
}

#[tokio::test]
async fn service_repo_info_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;
    let svc = GitHubService::new(client(&server));
    let err = svc.repo_info(&test_repo()).await.unwrap_err();
    assert!(matches!(err, rtools::github::GitHubError::NotFound { .. }));
}

#[test]
fn repo_url_json_is_pure_and_stable() {
    let payload = rtools::github::repo_url_json(&test_repo());
    assert_eq!(payload.owner, "acme");
    assert_eq!(payload.name, "widgets");
    assert_eq!(payload.full_name, "acme/widgets");
    assert_eq!(payload.url, "https://github.com/acme/widgets");
    let v = serde_json::to_value(&payload).unwrap();
    assert_eq!(v["url"], "https://github.com/acme/widgets");
}

#[test]
fn formatter_comment_list_uses_numbered_blocks() {
    use rtools::github::{CommentJson, OutputFormatter};
    let comments = vec![
        CommentJson {
            id: Some(1),
            author: "igornet0".into(),
            created_at: Some("2026-12-19T10:30:00Z".into()),
            updated_at: None,
            body: "Fixed network discovery.".into(),
            url: Some("https://github.com/o/r/issues/15#issuecomment-1".into()),
        },
        CommentJson {
            id: Some(2),
            author: "developer".into(),
            created_at: Some("2026-12-19T11:45:00Z".into()),
            updated_at: None,
            body: "Line one\nLine two".into(),
            url: None,
        },
    ];
    let out = OutputFormatter::plain().comment_list("o/r", 15, &comments);
    assert!(out.starts_with("Issue #15 — Comments\n"), "{out}");
    assert!(
        out.contains("[1] @igornet0\n2026-12-19T10:30:00Z\nFixed network discovery.\n"),
        "{out}"
    );
    assert!(
        out.contains("https://github.com/o/r/issues/15#issuecomment-1\n"),
        "{out}"
    );
    assert!(
        out.contains("[2] @developer\n2026-12-19T11:45:00Z\nLine one\nLine two\n"),
        "{out}"
    );
    // Markdown/multi-line bodies are not indented or truncated.
    assert!(!out.contains("  Line"), "{out}");
    assert_eq!(out.matches("--------------------------------").count(), 2);
}

#[test]
fn formatter_github_check_and_repo_render() {
    use rtools::github::{GitHubCheckJson, OutputFormatter, RepoInfoJson, RepoUrlJson};
    let f = OutputFormatter::plain();
    let check = GitHubCheckJson {
        api_url: "https://api.github.com".into(),
        status: "ok".into(),
        api_reachable: true,
        token_present: true,
        token_valid: true,
        username: Some("octocat".into()),
        repository: Some("acme/widgets".into()),
        repository_accessible: true,
        message: None,
    };
    let text = f.github_check(&check);
    assert!(text.contains("API: https://api.github.com (ok)"), "{text}");
    assert!(text.contains("Token: valid, user: octocat"), "{text}");
    assert!(text.contains("Repository: acme/widgets (ok)"), "{text}");
    assert!(text.contains("Status: ok"), "{text}");

    let info = RepoInfoJson {
        owner: "acme".into(),
        name: "widgets".into(),
        full_name: "acme/widgets".into(),
        url: "https://github.com/acme/widgets".into(),
        description: Some("Widgets".into()),
        default_branch: Some("main".into()),
        private: false,
    };
    let text = f.repo_info(&info);
    assert!(text.contains("acme/widgets"), "{text}");
    assert!(text.contains("(public)"), "{text}");
    assert!(text.contains("Widgets"), "{text}");
    assert!(text.contains("main"), "{text}");

    let url = RepoUrlJson {
        owner: "acme".into(),
        name: "widgets".into(),
        full_name: "acme/widgets".into(),
        url: "https://github.com/acme/widgets".into(),
    };
    assert_eq!(f.repo_url(&url), "https://github.com/acme/widgets\n");
}

// ===========================================================================
// 12. MilestoneService / LabelService / IssueService v2 (wiremock)
// ===========================================================================

fn milestone_json(number: u64, title: &str, state: &str, open: u64, closed: u64) -> Value {
    json!({
        "number": number,
        "title": title,
        "state": state,
        "description": format!("Description for {title}"),
        "due_on": "2026-06-30T00:00:00Z",
        "open_issues": open,
        "closed_issues": closed,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-02T00:00:00Z",
        "closed_at": if state == "closed" { json!("2026-01-03T00:00:00Z") } else { json!(null) },
        "html_url": format!("https://github.com/acme/widgets/milestone/{number}")
    })
}

fn label_api_json(name: &str, color: &str, description: Option<&str>) -> Value {
    json!({ "name": name, "color": color, "description": description })
}

fn query_value(req: &wiremock::Request, key: &str) -> Option<String> {
    req.url
        .query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

#[tokio::test]
async fn milestone_list_paginates_and_sends_state_per_page_page() {
    let server = MockServer::start().await;
    let page2 = format!(
        "{}/repos/acme/widgets/milestones?state=all&per_page=100&page=2",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(query_param("state", "all"))
        .and(query_param("per_page", "100"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Link", format!("<{page2}>; rel=\"next\""))
                .set_body_json(json!([milestone_json(1, "v1.0", "open", 1, 4)])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(query_param("page", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([milestone_json(2, "v2.0", "closed", 0, 3)])),
        )
        .mount(&server)
        .await;

    let svc = rtools::github::MilestoneService::new(client(&server));
    let items = svc
        .list(&test_repo(), IssueState::All, 0, None)
        .await
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].number, 1);
    assert_eq!(items[0].title, "v1.0");
    assert_eq!(items[0].state, "open");
    assert_eq!(items[0].open_issues, 1);
    assert_eq!(items[0].closed_issues, 4);
    assert_eq!(items[0].due_on.as_deref(), Some("2026-06-30T00:00:00Z"));
    assert_eq!(
        items[0].url.as_deref(),
        Some("https://github.com/acme/widgets/milestone/1")
    );
    assert_eq!(items[1].number, 2);
    assert_eq!(items[1].state, "closed");
    assert_eq!(items[1].closed_at.as_deref(), Some("2026-01-03T00:00:00Z"));
}

#[tokio::test]
async fn milestone_list_page_and_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(query_param("state", "closed"))
        .and(query_param("per_page", "2"))
        .and(query_param("page", "3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            milestone_json(5, "a", "closed", 0, 1),
            milestone_json(6, "b", "closed", 0, 2),
            milestone_json(7, "c", "closed", 0, 3),
        ])))
        .mount(&server)
        .await;
    let svc = rtools::github::MilestoneService::new(client(&server));
    let items = svc
        .list(&test_repo(), IssueState::Closed, 2, Some(3))
        .await
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].number, 5);
    assert_eq!(items[1].number, 6);
}

#[tokio::test]
async fn milestone_view_create_edit_delete_requests() {
    let server = MockServer::start().await;
    let svc = rtools::github::MilestoneService::new(client(&server));

    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones/3"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(milestone_json(3, "v2.0", "open", 2, 1)),
        )
        .mount(&server)
        .await;
    let m = svc.view(&test_repo(), 3).await.unwrap();
    assert_eq!(m.number, 3);
    assert_eq!(m.title, "v2.0");
    assert_eq!(m.description.as_deref(), Some("Description for v2.0"));

    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(body_json(json!({
            "title": "v3.0",
            "state": "open",
            "description": "Next up",
            "due_on": "2026-12-31T00:00:00Z"
        })))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(milestone_json(4, "v3.0", "open", 0, 0)),
        )
        .mount(&server)
        .await;
    let created = svc
        .create(
            &test_repo(),
            &rtools::github::MilestoneCreateOptions {
                title: " v3.0 ".into(),
                state: Some("OPEN".into()),
                description: Some("Next up".into()),
                due_on: Some("2026-12-31T00:00:00Z".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(created.number, 4);
    assert_eq!(created.title, "v3.0");

    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/milestones/4"))
        .and(body_json(json!({
            "title": "v3.1",
            "state": "closed",
            "description": "Done",
            "due_on": null
        })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(milestone_json(4, "v3.1", "closed", 0, 5)),
        )
        .mount(&server)
        .await;
    let edited = svc
        .edit(
            &test_repo(),
            4,
            &rtools::github::MilestoneUpdateOptions {
                title: Some("v3.1".into()),
                state: Some("closed".into()),
                description: Some("Done".into()),
                due_on: Some("".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(edited.title, "v3.1");
    assert_eq!(edited.state, "closed");

    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/milestones/4"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    svc.delete(&test_repo(), 4).await.unwrap();
    let delete_seen = server.received_requests().await.unwrap().iter().any(|r| {
        r.method == wiremock::http::Method::DELETE
            && r.url.path() == "/repos/acme/widgets/milestones/4"
    });
    assert!(delete_seen, "DELETE milestone request not sent");
}

#[tokio::test]
async fn milestone_validation_errors_do_not_hit_network() {
    let server = MockServer::start().await;
    let svc = rtools::github::MilestoneService::new(client(&server));

    let err = svc.view(&test_repo(), 0).await.unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }), "{err:?}");
    let err = svc
        .create(
            &test_repo(),
            &rtools::github::MilestoneCreateOptions {
                title: "  ".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }), "{err:?}");
    let err = svc
        .create(
            &test_repo(),
            &rtools::github::MilestoneCreateOptions {
                title: "v1".into(),
                state: Some("all".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }), "{err:?}");
    let err = svc
        .edit(
            &test_repo(),
            1,
            &rtools::github::MilestoneUpdateOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }), "{err:?}");
    assert!(
        server.received_requests().await.unwrap().is_empty(),
        "validation errors must not perform HTTP requests"
    );
}

#[tokio::test]
async fn milestone_and_label_status_mapping_409_403_404_422_429() {
    for (status, body, expected) in [
        (
            409,
            json!({ "message": "Milestone already exists" }),
            "conflict",
        ),
        (403, json!({ "message": "Forbidden" }), "unauthorized"),
        (404, json!({ "message": "Not Found" }), "not_found"),
        (422, json!({ "message": "Validation Failed" }), "validation"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/repos/acme/widgets/milestones"))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&server)
            .await;
        let svc = rtools::github::MilestoneService::new(client(&server));
        let err = svc
            .create(
                &test_repo(),
                &rtools::github::MilestoneCreateOptions {
                    title: "v1".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        match (expected, &err) {
            ("conflict", GitHubError::Conflict { status: s, .. }) => assert_eq!(*s, status),
            ("unauthorized", GitHubError::Unauthorized { status: s, .. }) => {
                assert_eq!(*s, status)
            }
            ("not_found", GitHubError::NotFound { status: s, .. }) => assert_eq!(*s, status),
            ("validation", GitHubError::Validation { status: s, .. }) => assert_eq!(*s, status),
            _ => panic!("unexpected error for {status}: {err:?}"),
        }
    }

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/labels"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "7")
                .set_body_json(json!({ "message": "rate limited" })),
        )
        .mount(&server)
        .await;
    let svc = rtools::github::LabelService::new(client(&server));
    let err = svc
        .create(
            &test_repo(),
            &rtools::github::LabelCreateOptions {
                name: "bug".into(),
                color: "FF0000".into(),
                description: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            GitHubError::RateLimited {
                retry_after_seconds: 7,
                ..
            }
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn label_service_list_view_create_edit_delete() {
    let server = MockServer::start().await;
    let svc = rtools::github::LabelService::new(client(&server));
    let repo = test_repo();

    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels"))
        .and(query_param("per_page", "100"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            label_api_json("bug", "d73a4a", Some("Something is broken")),
            label_api_json("good first issue", "7057ff", None),
        ])))
        .mount(&server)
        .await;
    let labels = svc.list(&repo, 0, None).await.unwrap();
    assert_eq!(labels.len(), 2);
    assert_eq!(labels[0].name, "bug");
    assert_eq!(labels[0].color.as_deref(), Some("d73a4a"));
    assert_eq!(
        labels[0].description.as_deref(),
        Some("Something is broken")
    );
    assert_eq!(labels[1].name, "good first issue");

    // A name with a space is percent-encoded in the path.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/labels/good%20first%20issue"))
        .respond_with(ResponseTemplate::new(200).set_body_json(label_api_json(
            "good first issue",
            "7057ff",
            None,
        )))
        .mount(&server)
        .await;
    let one = svc.view(&repo, "good first issue").await.unwrap();
    assert_eq!(one.name, "good first issue");

    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/labels"))
        .and(body_json(json!({
            "name": "bug",
            "color": "FF0000",
            "description": "Something is broken"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(label_api_json(
            "bug",
            "FF0000",
            Some("Something is broken"),
        )))
        .mount(&server)
        .await;
    let created = svc
        .create(
            &repo,
            &rtools::github::LabelCreateOptions {
                name: " bug ".into(),
                color: "#FF0000".into(),
                description: Some("Something is broken".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(created.name, "bug");
    assert_eq!(created.color.as_deref(), Some("FF0000"));

    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/labels/bug"))
        .and(body_json(json!({
            "new_name": "critical",
            "color": "CC0000",
            "description": "Must fix"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(label_api_json(
            "critical",
            "CC0000",
            Some("Must fix"),
        )))
        .mount(&server)
        .await;
    let edited = svc
        .edit(
            &repo,
            "bug",
            &rtools::github::LabelUpdateOptions {
                new_name: Some("critical".into()),
                new_color: Some("CC0000".into()),
                new_description: Some("Must fix".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(edited.name, "critical");
    assert_eq!(edited.color.as_deref(), Some("CC0000"));

    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/labels/critical"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    svc.delete(&repo, "critical").await.unwrap();
}

#[tokio::test]
async fn label_service_validation_errors() {
    let server = MockServer::start().await;
    let svc = rtools::github::LabelService::new(client(&server));
    for (name, color) in [
        ("", "FF0000"),
        ("bug", "red"),
        ("bug", "FFF"),
        ("bug", "GGGGGG"),
    ] {
        let err = svc
            .create(
                &test_repo(),
                &rtools::github::LabelCreateOptions {
                    name: name.into(),
                    color: color.into(),
                    description: None,
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, GitHubError::Validation { .. }),
            "{name}/{color}: {err:?}"
        );
    }
    let err = svc
        .edit(
            &test_repo(),
            "bug",
            &rtools::github::LabelUpdateOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }), "{err:?}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn issue_list_v2_query_params() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/issues"))
        .and(query_param("state", "all"))
        .and(query_param("milestone", "v2.0"))
        .and(query_param("creator", "alice"))
        .and(query_param("mentioned", "bob"))
        .and(query_param("sort", "comments"))
        .and(query_param("direction", "asc"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([issue_json(5, "open", "Filtered")])),
        )
        .mount(&server)
        .await;
    let svc = service(&server);
    let items = svc
        .list(
            &test_repo(),
            &IssueListOptions {
                state: IssueState::All,
                milestone: Some("v2.0".into()),
                creator: Some("alice".into()),
                mentioned: Some("bob".into()),
                sort: Some(rtools::github::IssueSort::Comments),
                direction: Some(rtools::github::SortDirection::Asc),
                ..IssueListOptions::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 5);
}

#[test]
fn issue_sort_and_direction_and_search_type_parsing() {
    use rtools::github::{IssueSort, SearchReason, SearchType, SortDirection};
    assert_eq!(IssueSort::parse("created").unwrap(), IssueSort::Created);
    assert_eq!(IssueSort::parse("UPDATED").unwrap(), IssueSort::Updated);
    assert_eq!(IssueSort::parse("comments").unwrap(), IssueSort::Comments);
    assert!(IssueSort::parse("bogus")
        .unwrap_err()
        .to_string()
        .contains("created|updated|comments"));
    assert_eq!(SortDirection::parse("asc").unwrap(), SortDirection::Asc);
    assert_eq!(SortDirection::parse("DESC").unwrap(), SortDirection::Desc);
    assert!(SortDirection::parse("up")
        .unwrap_err()
        .to_string()
        .contains("asc|desc"));
    assert_eq!(SearchType::parse("issue").unwrap(), SearchType::Issue);
    assert_eq!(SearchType::parse("pr").unwrap(), SearchType::Pr);
    assert_eq!(SearchType::parse("pull-request").unwrap(), SearchType::Pr);
    assert!(SearchType::parse("bogus")
        .unwrap_err()
        .to_string()
        .contains("issue|pr"));
    assert_eq!(
        SearchReason::parse("completed").unwrap(),
        SearchReason::Completed
    );
    assert_eq!(
        SearchReason::parse("not_planned").unwrap(),
        SearchReason::NotPlanned
    );
    assert!(SearchReason::parse("bogus")
        .unwrap_err()
        .to_string()
        .contains("completed|not_planned"));
}

#[tokio::test]
async fn issue_search_type_pr_uses_is_pr_and_keeps_pull_requests() {
    let server = MockServer::start().await;
    let mut pr = issue_json(12, "closed", "Fix memory leak");
    pr["pull_request"] = json!({ "url": "https://api.github.com/repos/acme/widgets/pulls/12" });
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "items": [pr]
        })))
        .mount(&server)
        .await;
    let svc = service(&server);
    let items = svc
        .search(
            &test_repo(),
            &IssueSearchOptions {
                query: "memory leak".into(),
                state: Some(IssueState::Closed),
                type_: rtools::github::SearchType::Pr,
                reason: Some(rtools::github::SearchReason::Completed),
                limit: 10,
                page: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 12);
    assert!(items[0].is_pull_request);
    let req = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.url.path() == "/search/issues")
        .unwrap();
    let q = query_value(&req, "q").unwrap();
    assert_eq!(
        q,
        "memory leak repo:acme/widgets is:pr state:closed reason:completed"
    );
    assert!(!q.contains("is:issue"), "{q}");
}

#[tokio::test]
async fn issue_search_issue_type_filters_prs_and_adds_reason() {
    let server = MockServer::start().await;
    let mut pr = issue_json(13, "closed", "PR");
    pr["pull_request"] = json!({ "url": "https://api.github.com/repos/acme/widgets/pulls/13" });
    Mock::given(method("GET"))
        .and(path("/search/issues"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "items": [issue_json(14, "closed", "Issue"), pr]
        })))
        .mount(&server)
        .await;
    let svc = service(&server);
    let items = svc
        .search(
            &test_repo(),
            &IssueSearchOptions {
                query: "crashes".into(),
                state: None,
                type_: rtools::github::SearchType::Issue,
                reason: Some(rtools::github::SearchReason::NotPlanned),
                limit: 10,
                page: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 14);
    let req = server.received_requests().await.unwrap()[0].clone();
    let q = query_value(&req, "q").unwrap();
    assert_eq!(q, "crashes repo:acme/widgets is:issue reason:not_planned");
}

#[tokio::test]
async fn issue_edit_additive_labels_merges_and_dedupes() {
    let server = MockServer::start().await;
    let mut current = issue_json(6, "open", "Additive");
    current["labels"] = json!([{ "name": "bug" }, { "name": "documentation" }]);
    mount_issue_get(&server, 6, current).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/6"))
        .respond_with(ResponseTemplate::new(200).set_body_json({
            let mut v = issue_json(6, "open", "Additive");
            v["labels"] = json!([{ "name": "bug" }, { "name": "critical" }]);
            v
        }))
        .mount(&server)
        .await;
    let svc = service(&server);
    let issue = svc
        .edit(
            &test_repo(),
            6,
            &IssueUpdate {
                add_labels: vec!["critical".into(), "BUG".into(), "critical".into()],
                remove_labels: vec!["Documentation".into(), "documentation".into()],
                ..IssueUpdate::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(issue.labels, vec!["bug", "critical"]);
    // Exactly one PATCH with the merged label set (no duplicates).
    let reqs = server.received_requests().await.unwrap();
    let patches: Vec<_> = reqs
        .iter()
        .filter(|r| r.method == wiremock::http::Method::PATCH)
        .collect();
    assert_eq!(patches.len(), 1);
    let body: Value = serde_json::from_slice(&patches[0].body).unwrap();
    assert_eq!(body, json!({ "labels": ["bug", "critical"] }));
}

#[tokio::test]
async fn issue_edit_additive_labels_only_remove() {
    let server = MockServer::start().await;
    let mut current = issue_json(7, "open", "Remove only");
    current["labels"] = json!([{ "name": "bug" }, { "name": "docs" }]);
    mount_issue_get(&server, 7, current).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/7"))
        .and(body_json(json!({ "labels": ["docs"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(issue_json(
            7,
            "open",
            "Remove only",
        )))
        .mount(&server)
        .await;
    let svc = service(&server);
    svc.edit(
        &test_repo(),
        7,
        &IssueUpdate {
            remove_labels: vec!["bug".into()],
            ..IssueUpdate::default()
        },
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn issue_edit_rejects_mixing_replace_and_additive_labels() {
    let server = MockServer::start().await;
    let svc = service(&server);
    let err = svc
        .edit(
            &test_repo(),
            1,
            &IssueUpdate {
                labels: Some(vec!["a".into()]),
                add_labels: vec!["b".into()],
                ..IssueUpdate::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }), "{err:?}");
    assert!(err.to_string().contains("--labels cannot be combined"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn resolve_milestone_ref_accepts_number_and_title() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/milestones"))
        .and(query_param("state", "all"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 3, "title": "v2.0" },
            { "number": 7, "title": "2026" }
        ])))
        .mount(&server)
        .await;
    let svc = service(&server);
    assert_eq!(
        svc.resolve_milestone_ref(&test_repo(), "3").await.unwrap(),
        3
    );
    assert_eq!(
        svc.resolve_milestone_ref(&test_repo(), "7").await.unwrap(),
        7
    );
    assert_eq!(
        svc.resolve_milestone_ref(&test_repo(), "v2.0")
            .await
            .unwrap(),
        3
    );
    // `2026` exists as a number? No: falls back to the title match (7).
    assert_eq!(
        svc.resolve_milestone_ref(&test_repo(), "2026")
            .await
            .unwrap(),
        7
    );
    let err = svc
        .resolve_milestone_ref(&test_repo(), "missing")
        .await
        .unwrap_err();
    assert!(matches!(err, GitHubError::NotFound { .. }), "{err:?}");
}

#[tokio::test]
async fn list_assignees_returns_logins() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/assignees"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "login": "alice" },
            { "login": "bob" }
        ])))
        .mount(&server)
        .await;
    let svc = service(&server);
    let logins = svc.list_assignees(&test_repo(), 0).await.unwrap();
    assert_eq!(logins, vec!["alice", "bob"]);
}

#[test]
fn formatter_milestone_and_label_outputs() {
    use rtools::github::types::{
        LabelResultJson, MilestoneJson, MilestoneListJson, MilestoneResultJson,
    };
    let f = OutputFormatter::plain();
    let m = MilestoneJson {
        number: 3,
        title: "v2.0".into(),
        state: "open".into(),
        description: Some("Second release".into()),
        due_on: Some("2026-06-30T00:00:00Z".into()),
        open_issues: 1,
        closed_issues: 4,
        created_at: Some("2026-01-01T00:00:00Z".into()),
        updated_at: Some("2026-01-02T00:00:00Z".into()),
        closed_at: None,
        url: Some("https://github.com/acme/widgets/milestone/3".into()),
    };
    let list = MilestoneListJson {
        repository: "acme/widgets".into(),
        count: 1,
        items: vec![m.clone()],
    };
    let text = f.milestone_list(&list);
    assert!(text.contains("#3"), "{text}");
    assert!(text.contains("OPEN"), "{text}");
    assert!(text.contains("v2.0"), "{text}");
    assert!(text.contains("1/4 issues"), "{text}");
    assert!(text.contains("due 2026-06-30"), "{text}");
    assert!(text.contains("1 milestone(s) in acme/widgets"), "{text}");
    assert!(!text.contains('\x1b'), "plain output has ANSI: {text:?}");

    let detail = f.milestone_detail("acme/widgets", &m);
    assert!(detail.starts_with("#3 OPEN  v2.0\n"), "{detail}");
    assert!(
        detail.contains("url:       https://github.com/acme/widgets/milestone/3"),
        "{detail}"
    );
    assert!(detail.contains("progress:  1 open, 4 closed"), "{detail}");
    assert!(
        detail.contains("due:       2026-06-30T00:00:00Z"),
        "{detail}"
    );
    assert!(detail.contains("repository: acme/widgets"), "{detail}");
    assert!(detail.contains("Description"), "{detail}");
    assert!(detail.contains("Second release"), "{detail}");

    let mut no_desc = m.clone();
    no_desc.description = None;
    assert!(f
        .milestone_detail("acme/widgets", &no_desc)
        .contains("(no description)"));

    let changed = f.milestone_changed("created", "acme/widgets", &m);
    assert_eq!(
        changed,
        "✓ milestone created in acme/widgets: #3 v2.0 (open)\n"
    );
    assert_eq!(
        f.milestone_deleted("acme/widgets", 3),
        "✓ milestone deleted in acme/widgets: #3\n"
    );

    let l = rtools::github::types::LabelJson {
        name: "bug".into(),
        color: Some("d73a4a".into()),
        description: Some("Something is broken".into()),
    };
    let llist = rtools::github::types::LabelListJson {
        repository: "acme/widgets".into(),
        count: 2,
        items: vec![
            l.clone(),
            rtools::github::types::LabelJson {
                name: "docs".into(),
                color: Some("0075ca".into()),
                description: None,
            },
        ],
    };
    let text = f.label_list(&llist);
    assert!(text.contains("bug"), "{text}");
    assert!(text.contains("#d73a4a"), "{text}");
    assert!(text.contains("Something is broken"), "{text}");
    assert!(text.contains("2 label(s) in acme/widgets"), "{text}");
    assert!(!text.contains('\x1b'), "plain output has ANSI: {text:?}");
    assert_eq!(
        f.label_detail("acme/widgets", &l),
        "bug  #d73a4a\n  repository: acme/widgets\n  description: Something is broken\n"
    );
    assert_eq!(
        f.label_changed("created", "acme/widgets", &l),
        "✓ label created in acme/widgets: bug #d73a4a\n"
    );
    assert_eq!(
        f.label_deleted("acme/widgets", "bug"),
        "✓ label deleted in acme/widgets: bug\n"
    );

    // Empty list states.
    assert!(f
        .label_list(&rtools::github::types::LabelListJson {
            repository: "acme/widgets".into(),
            count: 0,
            items: vec![]
        })
        .contains("No labels in acme/widgets."));
    assert!(f
        .milestone_list(&MilestoneListJson {
            repository: "acme/widgets".into(),
            count: 0,
            items: vec![]
        })
        .contains("No milestones found in acme/widgets."));

    // JSON envelopes serialize stably.
    let result = MilestoneResultJson {
        repository: "acme/widgets".into(),
        milestone: m.clone(),
    };
    let v: Value = serde_json::from_str(&to_json(&result, false).unwrap()).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["milestone"]["number"], 3);
    assert_eq!(v["milestone"]["open_issues"], 1);
    assert_eq!(
        v["milestone"]["url"],
        "https://github.com/acme/widgets/milestone/3"
    );
    let label_result = LabelResultJson {
        repository: "acme/widgets".into(),
        label: l.clone(),
    };
    let v: Value = serde_json::from_str(&to_json(&label_result, false).unwrap()).unwrap();
    assert_eq!(v["label"]["name"], "bug");
    assert_eq!(v["label"]["color"], "d73a4a");
    assert!(v["milestone"].is_null());
}

#[test]
fn formatter_error_colors_conflict_and_rate_limit() {
    use rtools::github::format::Color;
    let f = OutputFormatter::with_color(Color { enabled: true });
    let conflict = GitHubError::from_status(409, "already exists".into(), None);
    let text = f.error(&conflict);
    assert!(text.starts_with("\x1b[31m"), "{text:?}");
    assert!(
        text.contains("GitHub conflict (409): already exists"),
        "{text}"
    );
    let rate = GitHubError::from_status(
        429,
        "slow down".into(),
        Some(rtools::github::error::RateLimit {
            status: 429,
            retry_after_seconds: Some(5),
            remaining: Some(0),
        }),
    );
    let text = f.error(&rate);
    assert!(text.starts_with("\x1b[33m"), "{text:?}");
}

#[test]
fn cli_milestone_and_label_help_lists_subcommands_and_json() {
    for (family, subs) in [
        ("milestone", ["list", "view", "create", "edit", "delete"]),
        ("label", ["list", "view", "create", "edit", "delete"]),
    ] {
        let out = Command::new(bin())
            .args(["git", family, "--help"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let help = String::from_utf8_lossy(&out.stdout);
        for sub in subs {
            assert!(help.contains(sub), "{family} help lacks {sub}:\n{help}");
            let out = Command::new(bin())
                .args(["git", family, sub, "--help"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{family} {sub} --help failed");
            let s = String::from_utf8_lossy(&out.stdout);
            for flag in ["--json", "--pretty", "--no-color"] {
                assert!(s.contains(flag), "{family} {sub} --help lacks {flag}:\n{s}");
            }
        }
    }
}

// ===========================================================================
// SEC-03: redirect policy of the GitHub client
// ===========================================================================

#[test]
fn client_refuses_redirect_to_untrusted_host() {
    // SEC-03: a redirect away from the configured API host must be refused
    // explicitly, not followed, so the Authorization header can never be
    // replayed against a foreign host (and a hostile redirect fails fast).
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let api = MockServer::start().await;
        let foreign = MockServer::start().await;
        let foreign_uri = foreign.uri();
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/issues/1"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{foreign_uri}/steal")),
            )
            .mount(&api)
            .await;
        Mock::given(method("GET"))
            .and(path("/steal"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&foreign)
            .await;

        let client = GitHubClient::with_base_and_token(&api.uri(), "secret-token").unwrap();
        let err = client
            .get_json::<Value>("/repos/acme/widgets/issues/1", &[])
            .await
            .expect_err("redirect to a foreign host must be refused");
        let msg = err.to_string();
        assert!(
            msg.contains("untrusted host"),
            "expected explicit untrusted-host redirect error, got: {msg}"
        );
        let hits = foreign
            .received_requests()
            .await
            .expect("foreign server records requests");
        assert!(hits.is_empty(), "foreign host must not receive any request");
    });
}

#[test]
fn client_follows_redirect_within_trusted_host() {
    // SEC-03: a redirect that stays on the configured API host is followed.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let api = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/old"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/new"))
            .mount(&api)
            .await;
        Mock::given(method("GET"))
            .and(path("/new"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
            .mount(&api)
            .await;

        let client = GitHubClient::with_base_and_token(&api.uri(), "secret-token").unwrap();
        let value: Value = client.get_json("/old", &[]).await.unwrap();
        assert_eq!(value, json!({ "ok": true }));
    });
}

#[test]
fn client_streaming_redirect_to_untrusted_host_is_refused() {
    // SEC-03: the streaming client (used for release asset transfers) has the
    // same redirect policy, and it has an overall timeout instead of none.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let api = MockServer::start().await;
        let foreign = MockServer::start().await;
        let foreign_uri = foreign.uri();
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/releases/assets/7"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("Location", format!("{foreign_uri}/steal")),
            )
            .mount(&api)
            .await;
        Mock::given(method("GET"))
            .and(path("/steal"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"payload".to_vec()))
            .mount(&foreign)
            .await;

        let client = GitHubClient::with_base_and_token(&api.uri(), "secret-token").unwrap();
        let streaming = client.for_streaming().unwrap();
        let err = streaming
            .get_stream("/repos/acme/widgets/releases/assets/7", None)
            .await
            .expect_err("streaming redirect to a foreign host must be refused");
        let msg = err.to_string();
        assert!(
            msg.contains("untrusted host"),
            "expected explicit untrusted-host redirect error, got: {msg}"
        );
        let hits = foreign
            .received_requests()
            .await
            .expect("foreign server records requests");
        assert!(hits.is_empty(), "foreign host must not receive any request");
    });
}
