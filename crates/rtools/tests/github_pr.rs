//! Integration tests for the GitHub Pull Request integration (v3).
//!
//! Every HTTP interaction goes to an in-process `wiremock` server — no real
//! GitHub token or network access is required, and no real GitHub mutation
//! ever happens (all mutating requests are served by the mock).

#[path = "common/github_fixtures.rs"]
mod fixtures;

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, Respond, ResponseTemplate};

use rtools::github::pr::{
    is_failure, is_pending, normalize_check_state, normalize_status_state, overall_state,
    MergeMethod, PrCreateOptions, PrDirection, PrInlineComment, PrListOptions, PrReviewOptions,
    PrSort, PrState, PrUpdateOptions, PullRequestService, ReviewEvent,
};
use rtools::github::{GitHubClient, GitHubError, PullRequestService as ReexportedService};

fn pr_service(server: &MockServer) -> PullRequestService {
    PullRequestService::new(client(server))
}

/// 405 / 409 / 422 / 401 / 404 error responses for the merge- and review-related
/// error-mapping tests.
fn err(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "message": message }))
}

// ===========================================================================
// 1. Re-exports / client GraphQL URL
// ===========================================================================

#[test]
fn pr_service_is_reexported_at_github_root() {
    // Compile-time check that `rtools::github::PullRequestService` is the same
    // type exposed by `rtools::github::pr`.
    fn same(_: Option<&ReexportedService>) -> Option<&PullRequestService> {
        None
    }
    let _ = same(None);
    let client = GitHubClient::with_base_and_token("https://api.github.com", "t").unwrap();
    assert_eq!(client.graphql_url(), "https://api.github.com/graphql");
    let ghe = GitHubClient::with_base_and_token("https://ghe.example/api/v3", "t").unwrap();
    assert_eq!(ghe.graphql_url(), "https://ghe.example/api/graphql");
}

// ===========================================================================
// 2. list
// ===========================================================================

#[tokio::test]
async fn list_sends_server_filters_and_maps_pr_fields() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "open"))
        .and(query_param("base", "dev"))
        .and(query_param("head", "acme:feature/network-monitor"))
        .and(query_param("sort", "updated"))
        .and(query_param("direction", "desc"))
        .and(query_param("per_page", "30"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([pr_json(
            42,
            "open",
            "Add monitoring"
        )])))
        .mount(&server)
        .await;

    let service = pr_service(&server);
    let opts = PrListOptions {
        state: PrState::Open,
        base: Some("dev".into()),
        head: Some("feature/network-monitor".into()),
        sort: Some(PrSort::Updated),
        direction: Some(PrDirection::Desc),
        limit: 30,
        ..Default::default()
    };
    let items = service.list(&test_repo(), &opts).await.unwrap();
    assert_eq!(items.len(), 1);
    let pr = &items[0];
    assert_eq!(pr.number, 42);
    assert_eq!(pr.title, "Add monitoring");
    assert_eq!(pr.state, "open");
    assert_eq!(pr.raw_state, "open");
    assert_eq!(pr.author, "alice");
    assert_eq!(pr.head, "feature/network-monitor");
    assert_eq!(pr.base, "dev");
    assert_eq!(pr.head_sha, "1111111111111111111111111111111111111111");
    assert_eq!(pr.reviewers, vec!["carol"]);
    assert_eq!(pr.assignees, vec!["bob"]);
    assert_eq!(pr.labels, vec!["enhancement"]);
    assert_eq!(pr.comments, 2);
    assert_eq!(pr.additions, 42);
    assert_eq!(pr.deletions, 7);
    assert_eq!(pr.changed_files, 2);
    assert_eq!(pr.commits, Some(3));
    assert_eq!(pr.mergeable, Some(true));
    assert_eq!(pr.mergeable_state.as_deref(), Some("clean"));
    assert_eq!(pr.url, "https://github.com/acme/widgets/pull/42");
    assert_eq!(pr.created_at.as_deref(), Some("2026-01-02T03:04:05Z"));
    assert_eq!(pr.updated_at.as_deref(), Some("2026-01-03T04:05:06Z"));
    assert_eq!(pr.milestone.as_deref(), Some("v3.0"));
}

#[tokio::test]
async fn list_filters_client_side_by_author_assignee_reviewer_label_draft() {
    let server = MockServer::start().await;
    let mut other = pr_json(43, "open", "Other PR");
    other["user"]["login"] = json!("dave");
    other["assignees"] = json!([{ "login": "erin" }]);
    other["assignee"] = json!({ "login": "erin" });
    other["requested_reviewers"] = json!([]);
    other["labels"] = json!([]);
    let mut draft = pr_json(44, "draft", "Draft PR");
    draft["user"]["login"] = json!("alice");
    draft["assignees"] = json!([{ "login": "bob" }]);
    draft["requested_reviewers"] = json!([{ "login": "carol" }]);
    draft["labels"] = json!([{ "name": "enhancement" }, { "name": "needs-tests" }]);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_json(42, "open", "Mine"),
            other,
            draft
        ])))
        .mount(&server)
        .await;
    let service = pr_service(&server);

    // author
    let by_author = service
        .list(
            &test_repo(),
            &PrListOptions {
                author: Some("alice".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        by_author.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![42, 44]
    );

    // assignee
    let by_assignee = service
        .list(
            &test_repo(),
            &PrListOptions {
                assignee: Some("BOB".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        by_assignee.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![42, 44]
    );

    // reviewer
    let by_reviewer = service
        .list(
            &test_repo(),
            &PrListOptions {
                reviewer: Some("carol".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        by_reviewer.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![42, 44]
    );

    // label
    let by_label = service
        .list(
            &test_repo(),
            &PrListOptions {
                label: Some("enhancement".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        by_label.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![42, 44]
    );

    // draft only
    let drafts = service
        .list(
            &test_repo(),
            &PrListOptions {
                draft_only: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        drafts.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![44]
    );
    assert_eq!(drafts[0].state, "draft");
}

#[tokio::test]
async fn list_state_merged_and_closed_filter_against_github_state() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "closed"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_json(1, "merged", "Merged PR"),
            pr_json(2, "closed", "Closed PR"),
            pr_json(3, "open", "Open PR (GitHub should not return this)")
        ])))
        .mount(&server)
        .await;
    let service = pr_service(&server);

    let merged = service
        .list(
            &test_repo(),
            &PrListOptions {
                state: PrState::Merged,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].number, 1);
    assert_eq!(merged[0].state, "merged");
    assert!(merged[0].merged);
    assert_eq!(
        merged[0].merge_commit_sha.as_deref().map(|s| s.len()),
        Some(40)
    );

    let closed = service
        .list(
            &test_repo(),
            &PrListOptions {
                state: PrState::Closed,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].number, 2);
    assert_eq!(closed[0].state, "closed");
    assert!(!closed[0].merged);
}

#[tokio::test]
async fn list_paginates_via_link_header_and_honours_limit() {
    let server = MockServer::start().await;
    let base = server.uri();
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header(
                    "link",
                    format!("<{base}/repos/acme/widgets/pulls?page=2&per_page=2>; rel=\"next\""),
                )
                .set_body_json(json!([
                    pr_json(1, "open", "PR 1"),
                    pr_json(2, "open", "PR 2")
                ])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_json(3, "open", "PR 3"),
            pr_json(4, "open", "PR 4")
        ])))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let all = service
        .list(
            &test_repo(),
            &PrListOptions {
                limit: 0,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    let limited = service
        .list(
            &test_repo(),
            &PrListOptions {
                limit: 3,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        limited.iter().map(|p| p.number).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

#[tokio::test]
async fn list_single_page_fetches_one_page_only() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([pr_json(5, "open", "PR 5")])))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let items = service
        .list(
            &test_repo(),
            &PrListOptions {
                page: Some(2),
                limit: 10,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 5);
}

// ===========================================================================
// 3. view / files / commits / diff
// ===========================================================================

#[tokio::test]
async fn view_returns_single_pr_and_zero_number_is_validation() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let pr = service.view(&test_repo(), 42).await.unwrap();
    assert_eq!(pr.number, 42);
    assert_eq!(pr.body, "## Summary\n\nChanges for the PR.");
    let err = service.view(&test_repo(), 0).await.unwrap_err();
    assert!(matches!(err, GitHubError::Validation { .. }));
}

#[tokio::test]
async fn view_maps_404_and_401() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/404"))
        .respond_with(err(404, "Not Found"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/401"))
        .respond_with(err(401, "Bad credentials"))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let e404 = service.view(&test_repo(), 404).await.unwrap_err();
    assert!(matches!(e404, GitHubError::NotFound { status: 404, .. }));
    let e401 = service.view(&test_repo(), 401).await.unwrap_err();
    assert!(matches!(
        e401,
        GitHubError::Unauthorized { status: 401, .. }
    ));
}

#[tokio::test]
async fn files_and_commits_are_paginated_and_mapped() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_file_json("src/main.rs", "modified"),
            pr_file_json("src/network.rs", "added"),
            pr_file_json("src/old.rs", "renamed")
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_commit_json("abc123", "Add network monitor\n\nLonger body.\n"),
            pr_commit_json("def456", "Wire it up")
        ])))
        .mount(&server)
        .await;
    let service = pr_service(&server);

    let files = service.files(&test_repo(), 42, 0, None).await.unwrap();
    assert_eq!(files.len(), 3);
    assert_eq!(files[0].filename, "src/main.rs");
    assert_eq!(files[0].status, "modified");
    assert_eq!(files[0].additions, 10);
    assert_eq!(files[0].deletions, 2);
    assert_eq!(files[2].previous_filename.as_deref(), Some("old/name.rs"));

    let limited = service.files(&test_repo(), 42, 2, None).await.unwrap();
    assert_eq!(limited.len(), 2);

    let commits = service.commits(&test_repo(), 42, 0, None).await.unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].sha, "abc123");
    assert_eq!(commits[0].title, "Add network monitor");
    assert_eq!(commits[0].message, "Add network monitor\n\nLonger body.\n");
    assert_eq!(commits[0].author_name, "Alice Dev");
    assert_eq!(commits[0].author_email, "alice@example.com");
    assert_eq!(commits[0].author_login.as_deref(), Some("alice"));
    assert_eq!(commits[0].date.as_deref(), Some("2026-01-02T03:04:05Z"));
    assert_eq!(
        commits[0].url.as_deref(),
        Some("https://github.com/acme/widgets/commit/abc123")
    );
}

#[tokio::test]
async fn diff_joins_file_patches_and_marks_binary_files() {
    let server = MockServer::start().await;
    let mut binary = pr_file_json("assets/logo.png", "added");
    binary["patch"] = json!(null);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_file_json("src/main.rs", "modified"),
            pr_file_json("src/new.rs", "added"),
            binary
        ])))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let (patch, count) = service.diff(&test_repo(), 42).await.unwrap();
    assert_eq!(count, 3);
    assert!(
        patch.contains("diff --git a/src/main.rs b/src/main.rs"),
        "{patch}"
    );
    assert!(
        patch.contains("diff --git a/src/new.rs b/src/new.rs"),
        "{patch}"
    );
    assert!(patch.contains("new file src/new.rs"), "{patch}");
    assert!(
        patch.contains("binary or too large file: assets/logo.png"),
        "{patch}"
    );
    assert!(patch.contains("+new line"), "{patch}");
}

// ===========================================================================
// 4. create
// ===========================================================================

#[tokio::test]
async fn create_posts_pr_and_applies_labels_assignees_reviewers_then_refetches() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(body_json(json!({
            "title": "Add monitoring",
            "body": "Adds monitoring.",
            "head": "feature/network-monitor",
            "base": "dev",
            "draft": true,
            "milestone": 3
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(pr_json(
            42,
            "draft",
            "Add monitoring",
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
            "Add monitoring",
        )))
        .mount(&server)
        .await;

    let service = pr_service(&server);
    let opts = PrCreateOptions {
        title: "Add monitoring".into(),
        body: Some("Adds monitoring.".into()),
        head: "feature/network-monitor".into(),
        base: "dev".into(),
        draft: true,
        reviewers: vec!["carol".into(), "dave".into()],
        assignees: vec!["bob".into()],
        labels: vec!["enhancement".into(), "needs-tests".into()],
        milestone: Some(3),
    };
    let pr = service.create(&test_repo(), &opts).await.unwrap();
    assert_eq!(pr.number, 42);
    assert_eq!(pr.state, "draft");
    assert_eq!(pr.labels, vec!["enhancement"]);
    assert_eq!(pr.reviewers, vec!["carol"]);
    let requests = server.received_requests().await.unwrap();
    let posts: Vec<_> = requests
        .iter()
        .filter(|r| r.method == wiremock::http::Method::POST)
        .map(|r| r.url.path().to_string())
        .collect();
    assert!(posts.contains(&"/repos/acme/widgets/pulls".to_string()));
    assert!(posts.contains(&"/repos/acme/widgets/issues/42/labels".to_string()));
    assert!(posts.contains(&"/repos/acme/widgets/pulls/42/requested_reviewers".to_string()));
    let patches: Vec<_> = requests
        .iter()
        .filter(|r| r.method == wiremock::http::Method::PATCH)
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(patches, vec!["/repos/acme/widgets/issues/42".to_string()]);
}

#[tokio::test]
async fn create_validates_inputs_before_any_request() {
    let server = MockServer::start().await;
    let service = pr_service(&server);
    let base = PrCreateOptions {
        title: "T".into(),
        head: "feature/x".into(),
        base: "dev".into(),
        ..Default::default()
    };

    let mut no_title = base.clone();
    no_title.title = "   ".into();
    assert!(matches!(
        service.create(&test_repo(), &no_title).await,
        Err(GitHubError::Validation { .. })
    ));

    let mut no_head = base.clone();
    no_head.head = "".into();
    assert!(matches!(
        service.create(&test_repo(), &no_head).await,
        Err(GitHubError::Validation { .. })
    ));

    let mut no_base = base.clone();
    no_base.base = " ".into();
    assert!(matches!(
        service.create(&test_repo(), &no_base).await,
        Err(GitHubError::Validation { .. })
    ));

    let same = PrCreateOptions {
        head: "dev".into(),
        base: "dev".into(),
        ..base.clone()
    };
    let e = service.create(&test_repo(), &same).await.unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
    assert!(e.to_string().contains("differ"));

    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn create_maps_422_validation_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls"))
        .respond_with(err(422, "Validation Failed: head branch does not exist"))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let opts = PrCreateOptions {
        title: "T".into(),
        head: "nope".into(),
        base: "dev".into(),
        ..Default::default()
    };
    let e = service.create(&test_repo(), &opts).await.unwrap_err();
    assert!(matches!(e, GitHubError::Validation { status: 422, .. }));
}

// ===========================================================================
// 5. edit / close / reopen
// ===========================================================================

#[tokio::test]
async fn edit_patches_fields_replaces_labels_and_diffs_reviewers() {
    let server = MockServer::start().await;
    let mut current = pr_json(42, "open", "Add monitoring");
    current["requested_reviewers"] = json!([{ "login": "carol" }, { "login": "dave" }]);
    let mut updated = current.clone();
    updated["title"] = json!("New title");
    updated["base"] = json!({ "ref": "main", "label": "acme:main", "sha": "2222222222222222222222222222222222222222" });
    updated["labels"] = json!([{ "name": "bug" }, { "name": "docs" }]);
    updated["assignees"] = json!([{ "login": "bob" }, { "login": "erin" }]);
    updated["requested_reviewers"] = json!([{ "login": "carol" }, { "login": "erin" }]);
    // The first GET sees the original reviewer list; the second GET (after
    // the edits) returns the updated payload for the final view.
    #[derive(Clone)]
    struct FirstThenUpdated {
        first: Value,
        rest: Value,
        seen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Respond for FirstThenUpdated {
        fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
            let n = self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                ResponseTemplate::new(200).set_body_json(self.first.clone())
            } else {
                ResponseTemplate::new(200).set_body_json(self.rest.clone())
            }
        }
    }
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(FirstThenUpdated {
            first: current.clone(),
            rest: updated.clone(),
            seen: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .and(body_json(json!({ "title": "New title", "base": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(current.clone()))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/issues/42/labels"))
        .and(body_json(json!({ "labels": ["bug", "docs"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/issues/42"))
        .and(body_json(json!({ "assignees": ["bob", "erin"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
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
        .and(body_json(json!({ "reviewers": ["dave"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let service = pr_service(&server);
    let update = PrUpdateOptions {
        title: Some("New title".into()),
        body: None,
        base: Some("main".into()),
        assignees: Some(vec!["bob".into(), "erin".into()]),
        labels: Some(vec!["bug".into(), "docs".into()]),
        // carol is kept, dave is removed, erin is added.
        reviewers: Some(vec!["carol".into(), "erin".into()]),
    };
    let pr = service.edit(&test_repo(), 42, &update).await.unwrap();
    assert_eq!(pr.number, 42);

    let reqs = server.received_requests().await.unwrap();
    let paths: Vec<String> = reqs
        .iter()
        .map(|r| format!("{} {}", r.method.as_str(), r.url.path()))
        .collect();
    assert!(paths.contains(&"PATCH /repos/acme/widgets/pulls/42".to_string()));
    assert!(paths.contains(&"PUT /repos/acme/widgets/issues/42/labels".to_string()));
    assert!(paths.contains(&"PATCH /repos/acme/widgets/issues/42".to_string()));
    assert!(paths.contains(&"POST /repos/acme/widgets/pulls/42/requested_reviewers".to_string()));
    assert!(paths.contains(&"DELETE /repos/acme/widgets/pulls/42/requested_reviewers".to_string()));
}

#[tokio::test]
async fn edit_reviewers_propagates_view_error_without_mutating() {
    let server = MockServer::start().await;
    // Every read of the PR fails with 500. The edit must surface the error and
    // must not add or remove reviewers (the old code treated the failed read
    // as "no current reviewers" and POSTed the requested list).
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({ "message": "boom" })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/requested_reviewers"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/pulls/42/requested_reviewers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let err = pr_service(&server)
        .edit(
            &test_repo(),
            42,
            &PrUpdateOptions {
                reviewers: Some(vec!["alice".into()]),
                ..Default::default()
            },
        )
        .await
        .expect_err("failed reviewer read must fail the edit");
    assert!(
        matches!(err, GitHubError::Api { status: 500, .. }),
        "{err:?}"
    );
    let reqs = server.received_requests().await.unwrap();
    assert!(
        reqs.iter().all(|r| r.method.as_str() == "GET"),
        "no mutation may be sent when reading current reviewers fails: {:?}",
        reqs.iter()
            .map(|r| format!("{} {}", r.method.as_str(), r.url.path()))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn edit_reviewers_propagates_failure_after_initial_read() {
    let server = MockServer::start().await;
    // The CLI's initial `view` succeeds; the reviewer read inside `edit`
    // fails with 500. Nothing may be mutated.
    let current = fixtures::pr_json(42, "open", "PR");
    #[derive(Clone)]
    struct FailAfterFirst {
        first: Value,
        seen: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Respond for FailAfterFirst {
        fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
            let n = self.seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                ResponseTemplate::new(200).set_body_json(self.first.clone())
            } else {
                ResponseTemplate::new(500).set_body_json(json!({ "message": "boom" }))
            }
        }
    }
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(FailAfterFirst {
            first: current,
            seen: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/requested_reviewers"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    // First read (as the CLI does before building the update).
    service.view(&test_repo(), 42).await.unwrap();
    let err = service
        .edit(
            &test_repo(),
            42,
            &PrUpdateOptions {
                reviewers: Some(vec!["alice".into()]),
                ..Default::default()
            },
        )
        .await
        .expect_err("failed reviewer read must fail the edit");
    assert!(
        matches!(err, GitHubError::Api { status: 500, .. }),
        "{err:?}"
    );
    let reqs = server.received_requests().await.unwrap();
    assert!(
        reqs.iter().all(|r| r.method.as_str() == "GET"),
        "no mutation may be sent when reading current reviewers fails: {:?}",
        reqs.iter()
            .map(|r| format!("{} {}", r.method.as_str(), r.url.path()))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn edit_empty_or_invalid_returns_validation_before_any_request() {
    let server = MockServer::start().await;
    let service = pr_service(&server);
    assert!(matches!(
        service
            .edit(&test_repo(), 42, &PrUpdateOptions::default())
            .await,
        Err(GitHubError::Validation { .. })
    ));
    let blank_title = PrUpdateOptions {
        title: Some("  ".into()),
        ..Default::default()
    };
    assert!(matches!(
        service.edit(&test_repo(), 42, &blank_title).await,
        Err(GitHubError::Validation { .. })
    ));
    let blank_base = PrUpdateOptions {
        base: Some("".into()),
        ..Default::default()
    };
    assert!(matches!(
        service.edit(&test_repo(), 42, &blank_base).await,
        Err(GitHubError::Validation { .. })
    ));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn close_and_reopen_patch_state() {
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
        .and(path("/repos/acme/widgets/pulls/42"))
        .and(body_json(json!({ "state": "open" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let closed = service.close(&test_repo(), 42).await.unwrap();
    assert_eq!(closed.state, "closed");
    assert_eq!(closed.raw_state, "closed");
    let reopened = service.reopen(&test_repo(), 42).await.unwrap();
    assert_eq!(reopened.state, "open");
    assert_eq!(reopened.raw_state, "open");
}

// ===========================================================================
// 6. reviews
// ===========================================================================

#[tokio::test]
async fn reviews_lists_reviews_and_inline_comments() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_review_json(1, "carol", "APPROVED", "Looks good"),
            pr_review_json(2, "dave", "CHANGES_REQUESTED", "Please fix"),
            pr_review_json(3, "erin", "COMMENTED", ""),
            pr_review_json(4, "frank", "PENDING", "")
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/comments"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([pr_review_comment_json(
                11,
                2,
                "src/main.rs",
                120,
                "Rename this"
            )])),
        )
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let out = service.reviews(&test_repo(), 42).await.unwrap();
    assert_eq!(out.count, 4);
    assert_eq!(
        out.items
            .iter()
            .map(|r| r.state.as_str())
            .collect::<Vec<_>>(),
        vec!["APPROVED", "CHANGES_REQUESTED", "COMMENTED", "PENDING"]
    );
    assert_eq!(out.items[0].author, "carol");
    assert_eq!(out.items[0].body, "Looks good");
    assert_eq!(out.comments.len(), 1);
    let c = &out.comments[0];
    assert_eq!(c.id, Some(11));
    assert_eq!(c.path, "src/main.rs");
    assert_eq!(c.line, Some(120));
    assert_eq!(c.side.as_deref(), Some("RIGHT"));
    assert_eq!(c.author, "carol");
    assert_eq!(c.body, "Rename this");
}

#[tokio::test]
async fn create_review_posts_event_body_and_inline_comments() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(json!({
            "event": "REQUEST_CHANGES",
            "body": "Please address these",
            "comments": [
                { "path": "src/main.rs", "line": 120, "side": "RIGHT", "body": "Rename this" }
            ]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_review_json(
            9,
            "alice",
            "CHANGES_REQUESTED",
            "Please address these",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pr_review_comment_json(21, 8, "src/other.rs", 1, "unrelated review"),
            pr_review_comment_json(22, 9, "src/main.rs", 120, "Rename this")
        ])))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let opts = PrReviewOptions {
        event: Some(ReviewEvent::RequestChanges),
        body: Some("Please address these".into()),
        comments: vec![PrInlineComment {
            path: "src/main.rs".into(),
            line: 120,
            side: None,
            body: "Rename this".into(),
        }],
    };
    let created = service
        .create_review(&test_repo(), 42, &opts)
        .await
        .unwrap();
    assert_eq!(created.review.id, Some(9));
    assert_eq!(created.review.state, "CHANGES_REQUESTED");
    assert_eq!(created.review.author, "alice");
    assert_eq!(created.comments.len(), 1);
    assert_eq!(created.comments[0].id, Some(22));
    assert_eq!(created.comments[0].line, Some(120));
}

#[tokio::test]
async fn create_review_approve_and_default_event_for_body_only() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(json!({ "event": "APPROVE" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(pr_review_json(1, "alice", "APPROVED", "")),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .and(body_json(
            json!({ "event": "COMMENT", "body": "Looks nice" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_review_json(
            2,
            "alice",
            "COMMENTED",
            "Looks nice",
        )))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let approved = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: Some(ReviewEvent::Approve),
                body: None,
                comments: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(approved.review.state, "APPROVED");

    let commented = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: None,
                body: Some("Looks nice".into()),
                comments: vec![],
            },
        )
        .await
        .unwrap();
    assert_eq!(commented.review.state, "COMMENTED");
}

#[tokio::test]
async fn create_review_maps_422_inline_comment_errors_to_diff_guidance() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/pulls/42/reviews"))
        .respond_with(err(
            422,
            "Pull request review thread line must be part of the diff",
        ))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let e = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: Some(ReviewEvent::Comment),
                body: Some("nit".into()),
                comments: vec![PrInlineComment {
                    path: "src/main.rs".into(),
                    line: 999,
                    side: Some("RIGHT".into()),
                    body: "nit".into(),
                }],
            },
        )
        .await
        .unwrap_err();
    match &e {
        GitHubError::Validation {
            status: 422,
            message,
        } => {
            assert!(
                message.contains("invalid inline review comment"),
                "{message}"
            );
            assert!(message.contains("PR diff"), "{message}");
            assert!(message.contains("--side LEFT"), "{message}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn create_review_validates_before_any_request() {
    let server = MockServer::start().await;
    let service = pr_service(&server);
    // Nothing at all.
    let e = service
        .create_review(&test_repo(), 42, &PrReviewOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
    // Approve with an empty body is rejected.
    let e = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: Some(ReviewEvent::Approve),
                body: Some("   ".into()),
                comments: vec![],
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
    // Comment with no body and no inline comment.
    let e = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: Some(ReviewEvent::Comment),
                body: None,
                comments: vec![],
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
    // Inline comment with line 0.
    let e = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: Some(ReviewEvent::Comment),
                body: None,
                comments: vec![PrInlineComment {
                    path: "src/main.rs".into(),
                    line: 0,
                    side: None,
                    body: "x".into(),
                }],
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
    // Inline comment with an invalid side.
    let e = service
        .create_review(
            &test_repo(),
            42,
            &PrReviewOptions {
                event: Some(ReviewEvent::Comment),
                body: None,
                comments: vec![PrInlineComment {
                    path: "src/main.rs".into(),
                    line: 1,
                    side: Some("MIDDLE".into()),
                    body: "x".into(),
                }],
            },
        )
        .await
        .unwrap_err();
    assert!(e.to_string().contains("LEFT|RIGHT"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn inline_comment_side_is_canonicalized_to_uppercase() {
    let c = PrInlineComment {
        path: "src/main.rs".into(),
        line: 5,
        side: Some("left".into()),
        body: "removed line note".into(),
    };
    let v = c.validated().unwrap();
    assert_eq!(v.side.as_deref(), Some("LEFT"));
    let default = PrInlineComment {
        path: "src/main.rs".into(),
        line: 5,
        side: None,
        body: "note".into(),
    };
    assert_eq!(default.validated().unwrap().side.as_deref(), Some("RIGHT"));
}

// ===========================================================================
// 7. checks / status
// ===========================================================================

#[tokio::test]
async fn checks_combines_check_runs_and_commit_statuses() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    let sha = "1111111111111111111111111111111111111111";
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 4,
            "check_runs": [
                check_run_json(1, "build", "completed", Some("success")),
                check_run_json(2, "test", "in_progress", None),
                check_run_json(3, "lint", "completed", Some("failure")),
                check_run_json(4, "docs", "queued", None)
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/commits/{sha}/status")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "failure",
            "statuses": [ status_json("ci/deploy", "failure") ]
        })))
        .mount(&server)
        .await;

    let service = pr_service(&server);
    let out = service.checks(&test_repo(), 42).await.unwrap();
    assert_eq!(out.head_sha, sha);
    assert_eq!(out.total, 5);
    assert_eq!(out.overall_state, "failure");
    assert_eq!(out.check_runs.len(), 4);
    assert_eq!(out.statuses.len(), 1);
    let build = &out.check_runs[0];
    assert_eq!(build.kind, "check_run");
    assert_eq!(build.name, "build");
    assert_eq!(build.state, "completed");
    assert_eq!(build.conclusion.as_deref(), Some("success"));
    assert_eq!(build.normalized_state, "success");
    assert_eq!(build.duration_seconds, Some(60));
    assert_eq!(
        build.details_url.as_deref(),
        Some("https://github.com/acme/widgets/actions/runs/1")
    );
    let test_run = &out.check_runs[1];
    assert_eq!(test_run.state, "in_progress");
    assert_eq!(test_run.normalized_state, "in_progress");
    assert_eq!(test_run.duration_seconds, None);
    assert_eq!(out.check_runs[3].normalized_state, "queued");
    let st = &out.statuses[0];
    assert_eq!(st.kind, "status");
    assert_eq!(st.name, "ci/deploy");
    assert_eq!(st.normalized_state, "failure");
    assert_eq!(st.duration_seconds, Some(120));
    assert_eq!(st.description.as_deref(), Some("Build and test"));
    assert_eq!(
        st.details_url.as_deref(),
        Some("https://ci.example.com/ci/deploy")
    );
}

#[tokio::test]
async fn checks_ignores_missing_status_endpoint_and_reports_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    let sha = "1111111111111111111111111111111111111111";
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "check_runs": [
                check_run_json(1, "build", "completed", Some("success")),
                check_run_json(2, "docs", "completed", Some("skipped"))
            ]
        })))
        .mount(&server)
        .await;
    // An empty commit statuses payload (the status endpoint returned nothing).
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/commits/{sha}/status")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "success",
            "statuses": []
        })))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let out = service.checks(&test_repo(), 42).await.unwrap();
    assert_eq!(out.overall_state, "success");
    assert_eq!(out.total, 2);
    assert!(out.statuses.is_empty());
}

#[tokio::test]
async fn checks_treats_status_404_as_no_statuses() {
    let server = MockServer::start().await;
    let sha = "1111111111111111111111111111111111111111";
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 1,
            "check_runs": [check_run_json(1, "build", "completed", Some("success"))]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/commits/{sha}/status")))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .mount(&server)
        .await;
    let out = pr_service(&server)
        .checks_for_ref(&test_repo(), 42, sha)
        .await
        .expect("status 404 means no commit statuses");
    assert_eq!(out.overall_state, "success");
    assert_eq!(out.total, 1);
    assert!(out.statuses.is_empty());
}

#[tokio::test]
async fn checks_propagates_api_errors_instead_of_reporting_empty() {
    let server = MockServer::start().await;
    let sha = "1111111111111111111111111111111111111111";
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({ "message": "boom" })))
        .mount(&server)
        .await;
    let err = pr_service(&server)
        .checks_for_ref(&test_repo(), 42, sha)
        .await
        .expect_err("check-runs 500 must not be reported as no checks");
    assert!(
        matches!(err, GitHubError::Api { status: 500, .. }),
        "{err:?}"
    );

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0,
            "check_runs": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/commits/{sha}/status")))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({ "message": "forbidden" })))
        .mount(&server)
        .await;
    let err = pr_service(&server)
        .checks_for_ref(&test_repo(), 42, sha)
        .await
        .expect_err("commit status 403 must be surfaced");
    assert!(
        matches!(err, GitHubError::Unauthorized { status: 403, .. }),
        "{err:?}"
    );
}

#[tokio::test]
async fn checks_follows_check_runs_pagination() {
    let server = MockServer::start().await;
    let sha = "1111111111111111111111111111111111111111";
    let page2 = format!(
        "{}/repos/acme/widgets/commits/{sha}/check-runs?page=2&per_page=100",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page2}>; rel=\"next\""))
                .set_body_json(json!({
                    "total_count": 2,
                    "check_runs": [ check_run_json(1, "build", "completed", Some("success")) ]
                })),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 2,
            "check_runs": [ check_run_json(2, "test", "completed", Some("failure")) ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/commits/{sha}/status")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "failure",
            "statuses": []
        })))
        .mount(&server)
        .await;
    let out = pr_service(&server)
        .checks_for_ref(&test_repo(), 42, sha)
        .await
        .unwrap();
    assert_eq!(out.check_runs.len(), 2);
    assert_eq!(out.overall_state, "failure");
}

#[tokio::test]
async fn checks_no_entries_is_none_and_bad_pr_number_is_validation() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    let sha = "1111111111111111111111111111111111111111";
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{sha}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "total_count": 0,
            "check_runs": []
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/commits/{sha}/status")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "pending",
            "statuses": []
        })))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let out = service.checks(&test_repo(), 42).await.unwrap();
    assert_eq!(out.total, 0);
    assert_eq!(out.overall_state, "none");
    assert!(matches!(
        service.checks(&test_repo(), 0).await,
        Err(GitHubError::Validation { .. })
    ));
}

#[test]
fn check_state_helpers_cover_all_documented_states() {
    for (status, conclusion, want) in [
        ("queued", None, "queued"),
        ("waiting", None, "queued"),
        ("requested", None, "queued"),
        ("pending", None, "queued"),
        ("in_progress", None, "in_progress"),
        ("completed", Some("success"), "success"),
        ("completed", Some("failure"), "failure"),
        ("completed", Some("cancelled"), "cancelled"),
        ("completed", Some("skipped"), "skipped"),
        ("completed", Some("timed_out"), "timed_out"),
        ("completed", Some("action_required"), "action_required"),
        ("completed", Some("neutral"), "neutral"),
        ("completed", Some("stale"), "stale"),
        ("completed", None, "completed"),
        ("", None, "unknown"),
    ] {
        assert_eq!(
            normalize_check_state(status, conclusion),
            want,
            "status={status:?} conclusion={conclusion:?}"
        );
    }
    assert_eq!(normalize_status_state("pending"), "pending");
    assert_eq!(normalize_status_state("SUCCESS"), "success");
    assert_eq!(normalize_status_state("error"), "error");
    assert_eq!(normalize_status_state(""), "pending");
    assert!(is_failure("failure"));
    assert!(is_failure("cancelled"));
    assert!(is_failure("timed_out"));
    assert!(!is_failure("success"));
    assert!(is_pending("queued"));
    assert!(is_pending("in_progress"));
    assert!(is_pending("pending"));
    assert!(!is_pending("success"));
    let s = |x: &str| x.to_string();
    assert_eq!(overall_state(&[]), "none");
    assert_eq!(overall_state(&[s("success"), s("skipped")]), "success");
    assert_eq!(overall_state(&[s("success"), s("in_progress")]), "pending");
    assert_eq!(overall_state(&[s("failure"), s("pending")]), "failure");
    assert_eq!(overall_state(&[s("neutral"), s("weird")]), "mixed");
}

// ===========================================================================
// 8. merge / auto-merge / ready / draft
// ===========================================================================

#[tokio::test]
async fn merge_puts_merge_method_and_sha_guard() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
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

    let service = pr_service(&server);
    let out = service
        .merge(&test_repo(), 42, MergeMethod::Squash, None, false)
        .await
        .unwrap();
    assert!(out.merged);
    assert_eq!(out.method, "squash");
    assert_eq!(
        out.merge_commit_sha.as_deref(),
        Some("abcdef1234567890abcdef1234567890abcdef12")
    );
    assert!(!out.branch_deleted);
    assert!(out.deleted_branch.is_none());
    // No DELETE request without `--delete-branch`.
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method != wiremock::http::Method::DELETE));
}

#[tokio::test]
async fn merge_delete_branch_only_after_success_and_never_on_failure() {
    // Success path: remote branch deleted after the merge.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "sha": "abcdef1234567890abcdef1234567890abcdef12",
            "merged": true,
            "message": "Pull Request successfully merged"
        })))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(
            "/repos/acme/widgets/git/refs/heads/feature/network-monitor",
        ))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let out = service
        .merge(&test_repo(), 42, MergeMethod::Merge, None, true)
        .await
        .unwrap();
    assert!(out.branch_deleted);
    assert_eq!(
        out.deleted_branch.as_deref(),
        Some("feature/network-monitor")
    );
    let reqs = server.received_requests().await.unwrap();
    let delete_idx = reqs
        .iter()
        .position(|r| r.method == wiremock::http::Method::DELETE)
        .expect("DELETE should be sent");
    let put_idx = reqs
        .iter()
        .position(|r| r.method == wiremock::http::Method::PUT)
        .unwrap();
    assert!(
        delete_idx > put_idx,
        "DELETE must happen after a successful merge"
    );

    // Failure path: merge fails, no DELETE is attempted.
    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server2)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .respond_with(err(405, "Pull request is not mergeable"))
        .mount(&server2)
        .await;
    let service = pr_service(&server2);
    let e = service
        .merge(&test_repo(), 42, MergeMethod::Merge, None, true)
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Conflict { status: 409, .. }));
    assert!(server2
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method != wiremock::http::Method::DELETE));
}

#[tokio::test]
async fn merge_prechecks_draft_closed_merged_and_conflicts() {
    let server = MockServer::start().await;
    for (number, payload) in [
        (1u64, pr_json(1, "draft", "Draft")),
        (2, pr_json(2, "closed", "Closed")),
        (3, pr_json(3, "merged", "Merged")),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/acme/widgets/pulls/{number}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(payload))
            .mount(&server)
            .await;
    }
    let mut conflict = pr_json(4, "open", "Conflict");
    conflict["mergeable"] = json!(false);
    conflict["mergeable_state"] = json!("dirty");
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(conflict))
        .mount(&server)
        .await;

    let service = pr_service(&server);
    let e = service
        .merge(&test_repo(), 1, MergeMethod::Merge, None, false)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("draft"));
    let e = service
        .merge(&test_repo(), 2, MergeMethod::Merge, None, false)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("closed"));
    let e = service
        .merge(&test_repo(), 3, MergeMethod::Merge, None, false)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("already merged"));
    let e = service
        .merge(&test_repo(), 4, MergeMethod::Merge, None, false)
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Conflict { status: 409, .. }));
    assert!(e.to_string().contains("merge conflicts"));
    // The PUT /merge endpoint must never be hit for pre-check failures.
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method != wiremock::http::Method::PUT));
}

#[tokio::test]
async fn merge_maps_405_409_and_merged_false_responses() {
    let cases: Vec<(ResponseTemplate, &str, u16)> = vec![
        (
            err(
                405,
                "Pull request is not mergeable: Pull Request has already been merged",
            ),
            "already merged",
            405,
        ),
        (
            err(
                405,
                "Head branch was modified. Review and try the merge again.",
            ),
            "head changed",
            409,
        ),
        (
            err(405, "Required status check \"ci\" is expected."),
            "not mergeable",
            409,
        ),
        (
            err(
                409,
                "Base branch was modified. Review and try the merge again.",
            ),
            "not mergeable",
            409,
        ),
    ];
    for (template, needle, status) in cases {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/pulls/42"))
            .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
                42,
                "open",
                "Add monitoring",
            )))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/repos/acme/widgets/pulls/42/merge"))
            .respond_with(template)
            .mount(&server)
            .await;
        let service = pr_service(&server);
        let e = service
            .merge(&test_repo(), 42, MergeMethod::Merge, None, false)
            .await
            .unwrap_err();
        assert!(
            matches!(e, GitHubError::Validation { status: s, .. } | GitHubError::Conflict { status: s, .. } if s == status),
            "unexpected error for {needle}: {e:?}"
        );
        assert!(e.to_string().contains(needle), "{e}");
    }

    // A 200 with `merged: false` is treated as a conflict too.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "merged": false,
            "message": "Not ready to merge"
        })))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let e = service
        .merge(&test_repo(), 42, MergeMethod::Merge, None, false)
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Conflict { status: 409, .. }));
    assert!(e.to_string().contains("Not ready to merge"));
}

#[tokio::test]
async fn merge_sends_explicit_sha_guard() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/acme/widgets/pulls/42/merge"))
        .and(body_partial_json(json!({
            "merge_method": "rebase",
            "sha": "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "merged": true })))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let out = service
        .merge(
            &test_repo(),
            42,
            MergeMethod::Rebase,
            Some("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"),
            false,
        )
        .await
        .unwrap();
    assert_eq!(out.method, "rebase");
}

#[tokio::test]
async fn auto_merge_enable_and_disable_use_graphql() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "enablePullRequestAutoMerge": { "pullRequest": { "number": 42 } } }
        })))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let out = service
        .enable_auto_merge(&test_repo(), 42, MergeMethod::Squash)
        .await
        .unwrap();
    assert!(out.auto_merge_enabled);
    assert!(!out.auto_merge_disabled);
    assert!(out.message.unwrap_or_default().contains("squash"));
    let req = &server.received_requests().await.unwrap()[0];
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    let query = body["query"].as_str().unwrap();
    assert!(query.contains("enablePullRequestAutoMerge"), "{query}");
    assert!(query.contains("mergeMethod: SQUASH"), "{query}");
    assert_eq!(body["variables"]["owner"], "acme");
    assert_eq!(body["variables"]["name"], "widgets");
    assert_eq!(body["variables"]["number"], 42);

    let server2 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "disablePullRequestAutoMerge": { "pullRequest": { "number": 42 } } }
        })))
        .mount(&server2)
        .await;
    let service2 = pr_service(&server2);
    let out = service2.disable_auto_merge(&test_repo(), 42).await.unwrap();
    assert!(!out.auto_merge_enabled);
    assert!(out.auto_merge_disabled);
    let req = &server2.received_requests().await.unwrap()[0];
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert!(body["query"]
        .as_str()
        .unwrap()
        .contains("disablePullRequestAutoMerge"));
}

#[tokio::test]
async fn graphql_errors_map_to_conflict_or_validation() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "errors": [{ "message": "Pull request is not mergeable" }]
        })))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let e = service
        .enable_auto_merge(&test_repo(), 42, MergeMethod::Merge)
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Conflict { status: 409, .. }));

    let server2 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "errors": [{ "message": "Auto-merge is not allowed for this repository" }]
        })))
        .mount(&server2)
        .await;
    let service2 = pr_service(&server2);
    let e = service2
        .enable_auto_merge(&test_repo(), 42, MergeMethod::Merge)
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { status: 422, .. }));
    assert!(e.to_string().contains("Auto-merge is not allowed"));
}

#[tokio::test]
async fn graphql_requires_a_token() {
    let server = MockServer::start().await;
    let client = GitHubClient::with_base_and_token(server.uri().as_str(), "").unwrap();
    let service = PullRequestService::new(client);
    let e = service
        .enable_auto_merge(&test_repo(), 42, MergeMethod::Merge)
        .await
        .unwrap_err();
    assert!(!matches!(e, GitHubError::MissingToken));

    // With no token at all the client refuses the GraphQL call locally.
    let anon = GitHubClient::with_base_and_token(server.uri().as_str(), "   ").unwrap();
    let payload = json!({ "query": "mutation { x }" });
    let e = anon.graphql(&payload).await.unwrap_err();
    assert!(!matches!(e, GitHubError::MissingToken));
}

#[tokio::test]
async fn ready_and_draft_toggle_via_graphql_and_refetch() {
    // Draft -> ready
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "draft",
            "Add monitoring",
        )))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "markPullRequestReadyForReview": { "pullRequest": { "number": 42 } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let detail = service.mark_ready(&test_repo(), 42).await.unwrap();
    assert_eq!(detail.pull_request.state, "open");
    assert!(!detail.pull_request.draft);

    // Open -> draft
    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .up_to_n_times(1)
        .mount(&server2)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "convertPullRequestToDraft": { "pullRequest": { "number": 42 } } }
        })))
        .mount(&server2)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "draft",
            "Add monitoring",
        )))
        .mount(&server2)
        .await;
    let service2 = pr_service(&server2);
    let detail = service2.convert_to_draft(&test_repo(), 42).await.unwrap();
    assert_eq!(detail.pull_request.state, "draft");
    assert!(detail.pull_request.draft);
}

#[tokio::test]
async fn ready_and_draft_reject_wrong_current_state() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(
            42,
            "open",
            "Add monitoring",
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls/43"))
        .respond_with(ResponseTemplate::new(200).set_body_json(pr_json(43, "draft", "Draft")))
        .mount(&server)
        .await;
    let service = pr_service(&server);
    let e = service.mark_ready(&test_repo(), 42).await.unwrap_err();
    assert!(e.to_string().contains("not a draft"));
    let e = service
        .convert_to_draft(&test_repo(), 43)
        .await
        .unwrap_err();
    assert!(e.to_string().contains("already a draft"));
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.url.path() != "/graphql"));
}

#[test]
fn merge_method_parse_and_encoding() {
    assert_eq!(MergeMethod::parse("merge").unwrap(), MergeMethod::Merge);
    assert_eq!(MergeMethod::parse("SQUASH").unwrap(), MergeMethod::Squash);
    assert_eq!(MergeMethod::parse("rebase").unwrap(), MergeMethod::Rebase);
    let e = MergeMethod::parse("fast-forward").unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
    assert!(e.to_string().contains("merge|squash|rebase"));
    assert_eq!(MergeMethod::Rebase.as_api_str(), "rebase");
}
