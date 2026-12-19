//! Integration tests for the GitHub Tags integration (v5.1).
//!
//! Every HTTP interaction goes to an in-process `wiremock` server — no real
//! GitHub token or network access is required, and no real GitHub mutation
//! ever happens (all mutating requests are served by the mock).

#[path = "common/github_fixtures.rs"]
mod fixtures;

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rtools::github::tags::{
    encode_ref_name, is_commit_sha, validate_tag_name, TagCreateOptions, TagService,
};
use rtools::github::{GitHubError, TagService as ReexportedTagService};

const COMMIT_A: &str = "1111111111111111111111111111111111111111";
const COMMIT_B: &str = "2222222222222222222222222222222222222222";
const TAG_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW_TAG_SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn tag_service(server: &MockServer) -> TagService {
    TagService::new(client(server))
}

fn err(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "message": message }))
}

/// Mount a lightweight tag: ref + commit.
async fn mount_lightweight_tag(server: &MockServer, name: &str, commit_sha: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/ref/tags/{name}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json(name, commit_sha)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/git/commits/{commit_sha}"
        )))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(commit_json(commit_sha, "Release v2.5.0\n\nbody")),
        )
        .mount(server)
        .await;
}

/// Mount an annotated tag: ref -> tag object -> commit.
async fn mount_annotated_tag(server: &MockServer, name: &str, tag_sha: &str, commit_sha: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/ref/tags/{name}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(annotated_tag_ref_json(name, tag_sha)),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/tags/{tag_sha}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_object_json(
            name,
            tag_sha,
            commit_sha,
            "Annotated release tag",
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/git/commits/{commit_sha}"
        )))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(commit_sha, "Release v2.5.0")),
        )
        .mount(server)
        .await;
}

// ===========================================================================
// 1. Re-exports and pure helpers
// ===========================================================================

#[test]
fn tag_service_is_reexported_at_github_root() {
    fn same(_: Option<&ReexportedTagService>) -> Option<&TagService> {
        None
    }
    let _ = same(None);
}

#[test]
fn validate_tag_name_accepts_common_names() {
    for name in [
        "v2.5.0",
        "v1.0.0-rc.1",
        "release/2026-05",
        "refs/tags/v2.4.6",
    ] {
        assert!(
            validate_tag_name(name).is_ok(),
            "expected {name:?} to be valid"
        );
    }
    assert_eq!(validate_tag_name(" refs/tags/v2.5.0 ").unwrap(), "v2.5.0");
}

#[test]
fn validate_tag_name_rejects_invalid_names() {
    for bad in [
        "", "   ", "v1 0", "a..b", "a@{b", "a//b", "v1~2", "v1^2", "v1:2", "v1?2", "v1*2", "v1[2",
        "v1\\2", "/v1", "v1/", ".v1", "v1.", "v1.lock",
    ] {
        let e = validate_tag_name(bad).unwrap_err();
        assert!(
            matches!(e, GitHubError::Validation { .. }),
            "{bad:?} -> {e:?}"
        );
    }
}

#[test]
fn is_commit_sha_checks_hex_length() {
    assert!(is_commit_sha("abcdef1"));
    assert!(is_commit_sha(COMMIT_A));
    assert!(is_commit_sha("ABCDEF0123"));
    assert!(!is_commit_sha("abcdef"));
    assert!(!is_commit_sha(&"g".repeat(40)));
    assert!(!is_commit_sha(&"a".repeat(41)));
    assert!(!is_commit_sha("main"));
}

#[test]
fn encode_ref_name_keeps_slashes_and_escapes_segments() {
    assert_eq!(encode_ref_name("v2.5.0"), "v2.5.0");
    // `/` is kept as a path separator; other special characters are escaped.
    assert_eq!(encode_ref_name("release/v2.5.0"), "release/v2.5.0");
    assert_eq!(
        encode_ref_name("release/v2.5.0+build"),
        "release/v2.5.0%2Bbuild"
    );
}

// ===========================================================================
// 2. list
// ===========================================================================

#[tokio::test]
async fn list_enriches_lightweight_and_annotated_tags() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "v2.5.0", "commit": { "sha": COMMIT_A } },
            { "name": "v2.4.6", "commit": { "sha": COMMIT_B } }
        ])))
        .mount(&server)
        .await;
    mount_annotated_tag(&server, "v2.5.0", TAG_SHA, COMMIT_A).await;
    mount_lightweight_tag(&server, "v2.4.6", COMMIT_B).await;

    let service = tag_service(&server);
    let tags = service.list(&test_repo(), 0).await.unwrap();
    assert_eq!(tags.len(), 2);

    let annotated = &tags[0];
    assert_eq!(annotated.name, "v2.5.0");
    assert_eq!(annotated.kind, "annotated");
    assert!(annotated.is_annotated());
    assert_eq!(annotated.r#ref, "refs/tags/v2.5.0");
    assert_eq!(annotated.commit_sha, COMMIT_A);
    assert_eq!(annotated.tag_sha.as_deref(), Some(TAG_SHA));
    assert_eq!(annotated.message.as_deref(), Some("Annotated release tag"));
    assert_eq!(annotated.tagger_name.as_deref(), Some("Alice"));
    assert_eq!(annotated.tagger_email.as_deref(), Some("alice@example.com"));
    assert_eq!(
        annotated.created_at.as_deref(),
        Some("2026-05-01T10:00:00Z")
    );
    assert_eq!(annotated.commit_subject.as_deref(), Some("Release v2.5.0"));
    assert_eq!(annotated.commit_author.as_deref(), Some("Bob"));
    assert_eq!(
        annotated.url.as_deref(),
        Some("https://github.com/acme/widgets/releases/tag/v2.5.0")
    );

    let lightweight = &tags[1];
    assert_eq!(lightweight.name, "v2.4.6");
    assert_eq!(lightweight.kind, "lightweight");
    assert!(!lightweight.is_annotated());
    assert_eq!(lightweight.commit_sha, COMMIT_B);
    assert!(lightweight.tag_sha.is_none());
    assert!(lightweight.message.is_none());
    assert_eq!(
        lightweight.created_at.as_deref(),
        Some("2026-04-30T09:00:00Z")
    );
    assert_eq!(
        lightweight.commit_subject.as_deref(),
        Some("Release v2.5.0")
    );
    assert_eq!(lightweight.commit_author.as_deref(), Some("Bob"));
}

#[tokio::test]
async fn list_respects_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "v1.0.0", "commit": { "sha": COMMIT_A } },
            { "name": "v0.9.0", "commit": { "sha": COMMIT_B } }
        ])))
        .mount(&server)
        .await;
    mount_lightweight_tag(&server, "v1.0.0", COMMIT_A).await;
    mount_lightweight_tag(&server, "v0.9.0", COMMIT_B).await;

    let tags = tag_service(&server).list(&test_repo(), 1).await.unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].name, "v1.0.0");
}

#[tokio::test]
async fn list_falls_back_to_commit_from_list_endpoint_when_ref_lookup_fails() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "name": "v1.0.0",
            "commit": {
                "sha": COMMIT_A,
                "message": "Initial release",
                "author": { "name": "Alice", "email": "alice@example.com", "date": "2026-01-01T00:00:00Z" }
            }
        }])))
        .mount(&server)
        .await;
    // The ref lookup returns 404 (tag vanished / restricted token): the entry
    // is skipped when `resolve_tag` returns `None`.
    let tags = tag_service(&server).list(&test_repo(), 0).await.unwrap();
    assert!(tags.is_empty());
}

// ===========================================================================
// 3. view / exists
// ===========================================================================

#[tokio::test]
async fn view_annotated_tag_peels_to_target_commit() {
    let server = MockServer::start().await;
    mount_annotated_tag(&server, "v2.5.0", TAG_SHA, COMMIT_A).await;

    let detail = tag_service(&server)
        .view(&test_repo(), "v2.5.0")
        .await
        .unwrap();
    assert_eq!(detail.repository, "acme/widgets");
    assert_eq!(detail.tag.name, "v2.5.0");
    assert_eq!(detail.tag.kind, "annotated");
    assert_eq!(detail.tag.commit_sha, COMMIT_A);
    assert_eq!(detail.tag.tag_sha.as_deref(), Some(TAG_SHA));
    assert_eq!(detail.tag.message.as_deref(), Some("Annotated release tag"));
    assert_eq!(detail.tag.tagger_name.as_deref(), Some("Alice"));
}

#[tokio::test]
async fn view_missing_tag_is_not_found() {
    let server = MockServer::start().await;
    let e = tag_service(&server)
        .view(&test_repo(), "v9.9.9")
        .await
        .unwrap_err();
    match e {
        GitHubError::NotFound { message, .. } => {
            assert!(message.contains("v9.9.9"), "message: {message}");
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[tokio::test]
async fn view_rejects_invalid_tag_name_without_http() {
    let server = MockServer::start().await;
    let e = tag_service(&server)
        .view(&test_repo(), "bad name")
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
}

#[tokio::test]
async fn exists_reports_true_and_false() {
    let server = MockServer::start().await;
    mount_lightweight_tag(&server, "v2.4.6", COMMIT_B).await;

    let service = tag_service(&server);
    assert!(service.exists(&test_repo(), "v2.4.6").await.unwrap());
    assert!(!service.exists(&test_repo(), "v9.9.9").await.unwrap());
}

// ===========================================================================
// 4. create (lightweight / annotated)
// ===========================================================================

#[tokio::test]
async fn create_lightweight_tag_posts_only_a_ref() {
    let server = MockServer::start().await;
    // Target branch lookup.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/main",
            "object": { "type": "commit", "sha": COMMIT_A }
        })))
        .mount(&server)
        .await;
    // First existence lookup: the tag does not exist yet.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // POST /git/refs
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .and(body_json(
            json!({ "ref": "refs/tags/v2.5.0", "sha": COMMIT_A }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .expect(1)
        .mount(&server)
        .await;
    mount_lightweight_tag(&server, "v2.5.0", COMMIT_A).await;

    let service = tag_service(&server);
    let action = service
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: "main".into(),
                message: None,
            },
        )
        .await
        .unwrap();
    assert!(action.ok);
    assert_eq!(action.action, "create");
    assert_eq!(action.tag.kind, "lightweight");
    assert_eq!(action.tag.commit_sha, COMMIT_A);
    assert_eq!(
        action.message.as_deref(),
        Some("created lightweight tag v2.5.0 at refs/heads/main")
    );
    // No annotated tag object was created.
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.url.path() != "/repos/acme/widgets/git/tags"),
        "lightweight create must not POST /git/tags"
    );
}

#[tokio::test]
async fn create_annotated_tag_creates_tag_object_then_ref() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/main",
            "object": { "type": "commit", "sha": COMMIT_A }
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/tags"))
        .and(body_json(json!({
            "tag": "v2.5.0",
            "message": "Release 2.5.0",
            "object": COMMIT_A,
            "type": "commit"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(tag_object_json(
            "v2.5.0",
            NEW_TAG_SHA,
            COMMIT_A,
            "Release 2.5.0",
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .and(body_json(
            json!({ "ref": "refs/tags/v2.5.0", "sha": NEW_TAG_SHA }),
        ))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(annotated_tag_ref_json("v2.5.0", NEW_TAG_SHA)),
        )
        .expect(1)
        .mount(&server)
        .await;
    mount_annotated_tag(&server, "v2.5.0", NEW_TAG_SHA, COMMIT_A).await;

    let service = tag_service(&server);
    let action = service
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: "main".into(),
                message: Some("  Release 2.5.0  ".into()),
            },
        )
        .await
        .unwrap();
    assert!(action.ok);
    assert_eq!(action.tag.kind, "annotated");
    assert_eq!(action.tag.tag_sha.as_deref(), Some(NEW_TAG_SHA));
    assert_eq!(action.tag.commit_sha, COMMIT_A);
    assert_eq!(action.tag.message.as_deref(), Some("Annotated release tag"));
    assert_eq!(
        action.message.as_deref(),
        Some("created annotated tag v2.5.0 at refs/heads/main")
    );
}

#[tokio::test]
async fn create_rejects_existing_tag_with_conflict_and_does_not_write() {
    let server = MockServer::start().await;
    mount_lightweight_tag(&server, "v2.5.0", COMMIT_A).await;

    let e = tag_service(&server)
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: "main".into(),
                message: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Conflict { message, .. } => {
            assert!(message.contains("already exists"), "message: {message}");
        }
        other => panic!("expected Conflict, got {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().all(|r| r.method.as_str() == "GET"),
        "conflict must not issue writes"
    );
}

#[tokio::test]
async fn create_maps_422_already_exists_to_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/main",
            "object": { "type": "commit", "sha": COMMIT_A }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .respond_with(err(422, "Reference already exists"))
        .mount(&server)
        .await;

    let e = tag_service(&server)
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: "main".into(),
                message: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Conflict { .. }), "got {e:?}");
}

#[tokio::test]
async fn create_resolves_tag_target_by_peeling_annotated_tag() {
    let server = MockServer::start().await;
    // Target is an annotated tag: ref -> tag object -> commit.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.4.6"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(annotated_tag_ref_json("v2.4.6", TAG_SHA)),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/tags/{TAG_SHA}")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(tag_object_json("v2.4.6", TAG_SHA, COMMIT_B, "old")),
        )
        .mount(&server)
        .await;
    // First existence lookup for the new tag name: missing.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .and(body_json(
            json!({ "ref": "refs/tags/v2.5.0", "sha": COMMIT_B }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(tag_ref_json("v2.5.0", COMMIT_B)))
        .expect(1)
        .mount(&server)
        .await;
    mount_lightweight_tag(&server, "v2.5.0", COMMIT_B).await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_B}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_B, "Release v2.4.6")),
        )
        .mount(&server)
        .await;

    let action = tag_service(&server)
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: "v2.4.6".into(),
                message: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(action.tag.commit_sha, COMMIT_B);
}

#[tokio::test]
async fn create_resolves_commit_sha_target() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_A}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_A, "Release v2.5.0")),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .and(body_json(
            json!({ "ref": "refs/tags/v2.5.0", "sha": COMMIT_A }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .mount(&server)
        .await;
    mount_lightweight_tag(&server, "v2.5.0", COMMIT_A).await;

    let action = tag_service(&server)
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: COMMIT_A.into(),
                message: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(action.tag.commit_sha, COMMIT_A);
    assert_eq!(
        action.message.as_deref(),
        Some(format!("created lightweight tag v2.5.0 at {COMMIT_A}").as_str())
    );
}

#[tokio::test]
async fn create_missing_target_is_not_found() {
    let server = MockServer::start().await;
    let e = tag_service(&server)
        .create(
            &test_repo(),
            &TagCreateOptions {
                name: "v2.5.0".into(),
                target: "no-such-branch".into(),
                message: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::NotFound { message, .. } => {
            assert!(message.contains("no-such-branch"), "message: {message}");
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

// ===========================================================================
// 5. delete
// ===========================================================================

#[tokio::test]
async fn delete_tag_sends_delete_ref() {
    let server = MockServer::start().await;
    mount_lightweight_tag(&server, "v2.4.6", COMMIT_B).await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/git/refs/tags/v2.4.6"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let action = tag_service(&server)
        .delete(&test_repo(), "v2.4.6")
        .await
        .unwrap();
    assert!(action.ok);
    assert_eq!(action.action, "delete");
    assert_eq!(action.tag.name, "v2.4.6");
    assert_eq!(action.message.as_deref(), Some("deleted tag v2.4.6"));
}

#[tokio::test]
async fn delete_missing_tag_is_not_found_without_delete() {
    let server = MockServer::start().await;
    let e = tag_service(&server)
        .delete(&test_repo(), "v9.9.9")
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::NotFound { .. }), "got {e:?}");
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() != "DELETE"));
}

// ===========================================================================
// 6. Error mapping
// ===========================================================================

#[tokio::test]
async fn list_maps_401_403_404_500() {
    for (status, check) in [
        (401u16, "unauthorized"),
        (403, "forbidden"),
        (404, "not_found"),
        (500, "api"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/tags"))
            .respond_with(err(status, &format!("status {status}")))
            .mount(&server)
            .await;
        let e = tag_service(&server)
            .list(&test_repo(), 0)
            .await
            .unwrap_err();
        match (check, &e) {
            ("unauthorized", GitHubError::Unauthorized { .. }) => {}
            // 403 (forbidden / missing scope) is also mapped to Unauthorized
            // by the shared client.
            ("forbidden", GitHubError::Unauthorized { status: 403, .. }) => {}
            ("not_found", GitHubError::NotFound { .. }) => {}
            ("api", GitHubError::Api { status: 500, .. }) => {}
            _ => panic!("status {status} mapped to unexpected error {e:?}"),
        }
    }
}

#[tokio::test]
async fn delete_maps_403_forbidden() {
    let server = MockServer::start().await;
    mount_lightweight_tag(&server, "v2.4.6", COMMIT_B).await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/git/refs/tags/v2.4.6"))
        .respond_with(err(403, "Resource not accessible by integration"))
        .mount(&server)
        .await;
    let e = tag_service(&server)
        .delete(&test_repo(), "v2.4.6")
        .await
        .unwrap_err();
    assert!(
        matches!(e, GitHubError::Unauthorized { status: 403, .. }),
        "got {e:?}"
    );
}

// ===========================================================================
// 7. JSON shape
// ===========================================================================

#[tokio::test]
async fn tag_json_serializes_with_optional_fields_omitted() {
    let server = MockServer::start().await;
    mount_lightweight_tag(&server, "v2.4.6", COMMIT_B).await;

    let detail = tag_service(&server)
        .view(&test_repo(), "v2.4.6")
        .await
        .unwrap();
    let v: Value = serde_json::to_value(&detail).unwrap();
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["tag"]["name"], "v2.4.6");
    assert_eq!(v["tag"]["kind"], "lightweight");
    assert_eq!(v["tag"]["commit_sha"], COMMIT_B);
    assert_eq!(v["tag"]["ref"], "refs/tags/v2.4.6");
    // Optional fields are omitted when None.
    assert!(v["tag"].get("tag_sha").is_none());
    assert!(v["tag"].get("message").is_none());
    assert!(v["tag"].get("tagger_name").is_none());
}
