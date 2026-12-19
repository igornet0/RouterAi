//! Integration tests for the GitHub Releases service (v5.2–v5.5).
//!
//! Every HTTP interaction goes to an in-process `wiremock` server — no real
//! GitHub token or network access is required, and no real GitHub mutation
//! ever happens (all mutating requests are served by the mock).

#[path = "common/github_fixtures.rs"]
mod fixtures;

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, body_partial_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rtools::github::releases::assets::{
    file_sha256, guess_mime_type, parse_sha256_digest, DEFAULT_MAX_ASSET_BYTES,
};
use rtools::github::releases::{
    parse_make_latest, ChangelogOptions, ReleaseAssetUploadOptions, ReleaseCreateOptions,
    ReleaseDownloadOptions, ReleaseEditOptions, ReleaseListOptions, ReleaseService,
    ReleaseValidateOptions,
};
use rtools::github::{GitHubError, ReleaseService as ReexportedReleaseService};

const COMMIT_A: &str = "1111111111111111111111111111111111111111";
const COMMIT_B: &str = "2222222222222222222222222222222222222222";
const MERGE_SHA: &str = "3333333333333333333333333333333333333333";
const TAG_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn release_service(server: &MockServer) -> ReleaseService {
    ReleaseService::new(client(server))
}

fn err(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "message": message }))
}

/// Point a release fixture's `upload_url` at the mock server's API host so
/// upload tests exercise the trusted-host path instead of `uploads.github.com`.
fn release_json_on_server(server: &MockServer, mut rel: Value) -> Value {
    let id = rel["id"].as_u64().unwrap_or(0);
    rel["upload_url"] = json!(format!(
        "{}/repos/acme/widgets/releases/{id}/assets{{?name,label}}",
        server.uri()
    ));
    rel
}

/// Mount `GET /repos/acme/widgets/releases/tags/{tag}`.
async fn mount_release_by_tag(server: &MockServer, body: Value) {
    let tag = body["tag_name"].as_str().unwrap().to_string();
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/releases/tags/{tag}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

/// Mount `GET /repos/acme/widgets/releases/{id}/assets` with `assets`.
async fn mount_assets(server: &MockServer, id: u64, assets: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/releases/{id}/assets")))
        .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(assets)))
        .mount(server)
        .await;
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

// ===========================================================================
// 1. Re-exports and pure helpers
// ===========================================================================

#[test]
fn release_service_is_reexported_at_github_root() {
    fn same(_: Option<&ReexportedReleaseService>) -> Option<&ReleaseService> {
        None
    }
    let _ = same(None);
}

#[test]
fn guess_mime_type_detects_common_extensions() {
    assert_eq!(guess_mime_type("datacode"), "application/octet-stream");
    assert_eq!(guess_mime_type("datacode.exe"), "application/octet-stream");
    assert_eq!(guess_mime_type("datacode.tar.gz"), "application/gzip");
    assert_eq!(guess_mime_type("datacode.zip"), "application/zip");
    assert_eq!(guess_mime_type("CHANGELOG.md"), "text/markdown");
    assert_eq!(guess_mime_type("notes.txt"), "text/plain");
    assert_eq!(guess_mime_type("config.json"), "application/json");
    assert_eq!(guess_mime_type("logo.png"), "image/png");
    assert_eq!(guess_mime_type("README"), "text/plain");
    assert_eq!(guess_mime_type("noext"), "application/octet-stream");
}

#[test]
fn parse_sha256_digest_accepts_only_sha256_hex() {
    let hex = "a".repeat(64);
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{hex}")),
        Some(hex.clone())
    );
    assert_eq!(
        parse_sha256_digest(&format!("SHA256:{}", hex.to_uppercase())),
        None
    );
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{}", hex.to_uppercase())),
        Some(hex.clone())
    );
    assert_eq!(parse_sha256_digest("md5:abcd"), None);
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{}", "a".repeat(63))),
        None
    );
    assert_eq!(
        parse_sha256_digest(&format!("sha256:{}", "g".repeat(64))),
        None
    );
    assert_eq!(parse_sha256_digest(""), None);
}

#[test]
fn parse_make_latest_values() {
    assert_eq!(parse_make_latest("true").unwrap(), "true");
    assert_eq!(parse_make_latest("false").unwrap(), "false");
    assert_eq!(parse_make_latest("legacy").unwrap(), "legacy");
    assert_eq!(parse_make_latest("yes").unwrap(), "true");
    assert_eq!(parse_make_latest("NO").unwrap(), "false");
    assert!(matches!(
        parse_make_latest("nope").unwrap_err(),
        GitHubError::Validation { .. }
    ));
}

#[test]
fn default_max_asset_bytes_is_two_gib() {
    assert_eq!(DEFAULT_MAX_ASSET_BYTES, 2 * 1024 * 1024 * 1024);
}

#[tokio::test]
async fn file_sha256_hashes_contents() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("blob.bin");
    let data = b"hello world";
    std::fs::write(&p, data).unwrap();
    assert_eq!(file_sha256(&p).await.unwrap(), sha256_hex(data));
}

// ===========================================================================
// 2. list / latest / view
// ===========================================================================

#[tokio::test]
async fn list_maps_releases_and_filters_client_side() {
    let server = MockServer::start().await;
    let mut published = release_json(1, "v2.5.0", "DataCode v2.5.0", false, false);
    published["assets"] = json!([release_asset_json(10, "datacode", 100, None)]);
    let draft = release_json(2, "v2.6.0", "Draft", true, false);
    let pre = release_json(3, "v3.0.0-rc.1", "RC", false, true);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([published, draft, pre])))
        .mount(&server)
        .await;

    let service = release_service(&server);
    let all = service
        .list(&test_repo(), &ReleaseListOptions::default())
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].id, 1);
    assert_eq!(all[0].tag_name, "v2.5.0");
    assert_eq!(all[0].state, "published");
    assert_eq!(all[0].assets_count, 1);
    assert_eq!(all[0].author.as_deref(), Some("alice"));
    assert_eq!(all[0].published_at.as_deref(), Some("2026-05-01T11:00:00Z"));
    assert_eq!(all[1].state, "draft");
    assert!(all[1].draft);
    assert!(all[1].published_at.is_none());
    assert_eq!(all[2].state, "prerelease");
    assert!(all[2].prerelease);

    let drafts = service
        .list(
            &test_repo(),
            &ReleaseListOptions {
                draft: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(drafts.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2]);

    let pres = service
        .list(
            &test_repo(),
            &ReleaseListOptions {
                prerelease: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(pres.iter().map(|r| r.id).collect::<Vec<_>>(), vec![3]);

    let published_only = service
        .list(
            &test_repo(),
            &ReleaseListOptions {
                published: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        published_only.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![1]
    );

    let limited = service
        .list(
            &test_repo(),
            &ReleaseListOptions {
                limit: 2,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(limited.len(), 2);
}

#[tokio::test]
async fn latest_returns_latest_published_release() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            1,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    let r = release_service(&server).latest(&test_repo()).await.unwrap();
    assert_eq!(r.tag_name, "v2.5.0");
    assert_eq!(r.state, "published");
}

#[tokio::test]
async fn latest_missing_is_not_found() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .latest(&test_repo())
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::NotFound { .. }), "got {e:?}");
}

#[tokio::test]
async fn view_maps_release_and_assets() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", false, false);
    rel["assets"] = json!([release_asset_json(
        10,
        "datacode",
        1024,
        Some(&format!("sha256:{}", "a".repeat(64)))
    )]);
    mount_release_by_tag(&server, release_json_on_server(&server, rel)).await;

    let view = release_service(&server)
        .view(&test_repo(), "v2.5.0")
        .await
        .unwrap();
    assert_eq!(view.repository, "acme/widgets");
    assert_eq!(view.release.id, 7);
    assert_eq!(view.release.assets.len(), 1);
    assert_eq!(view.release.assets[0].name, "datacode");
    assert_eq!(view.release.assets[0].size, 1024);
    assert_eq!(
        view.release.assets[0].digest.as_deref(),
        Some(format!("sha256:{}", "a".repeat(64)).as_str())
    );
    assert_eq!(
        view.release.url.as_deref(),
        Some("https://github.com/acme/widgets/releases/tag/v2.5.0")
    );
}

#[tokio::test]
async fn view_rejects_empty_tag_without_http() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .view(&test_repo(), "  ")
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "got {e:?}");
}

#[tokio::test]
async fn release_exists_by_tag_true_false() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "x", false, false)).await;
    let service = release_service(&server);
    assert!(service
        .release_exists_by_tag(&test_repo(), "v2.5.0")
        .await
        .unwrap());
    assert!(!service
        .release_exists_by_tag(&test_repo(), "v9.9.9")
        .await
        .unwrap());
}

// ===========================================================================
// 3. create
// ===========================================================================

#[tokio::test]
async fn create_published_release_posts_payload() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .and(body_json(json!({
            "tag_name": "v2.5.0",
            "target_commitish": "main",
            "name": "DataCode v2.5.0",
            "body": "## Changes\n- stuff"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json(
            1,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;

    let result = release_service(&server)
        .create(
            &test_repo(),
            &ReleaseCreateOptions {
                tag_name: "v2.5.0".into(),
                target: Some("main".into()),
                title: Some("DataCode v2.5.0".into()),
                body: Some("## Changes\n- stuff".into()),
                draft: false,
                prerelease: false,
                generate_notes: false,
            },
        )
        .await
        .unwrap();
    assert!(result.ok);
    assert_eq!(result.action, "create");
    assert_eq!(result.release.tag_name, "v2.5.0");
    assert_eq!(result.release.state, "published");
    assert_eq!(result.message.as_deref(), Some("created release v2.5.0"));
}

#[tokio::test]
async fn create_draft_prerelease_and_generate_notes_payload() {
    for (draft, prerelease, generate, expected_state, expected_msg) in [
        (true, false, false, "draft", "created draft release v2.5.0"),
        (
            false,
            true,
            false,
            "prerelease",
            "created pre-release v2.5.0",
        ),
        (false, false, true, "published", "created release v2.5.0"),
    ] {
        let server = MockServer::start().await;
        let mut expected = json!({ "tag_name": "v2.5.0" });
        if draft {
            expected["draft"] = json!(true);
        }
        if prerelease {
            expected["prerelease"] = json!(true);
        }
        if generate {
            expected["generate_release_notes"] = json!(true);
        }
        Mock::given(method("POST"))
            .and(path("/repos/acme/widgets/releases"))
            .and(body_json(expected))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(release_json(1, "v2.5.0", "v2.5.0", draft, prerelease)),
            )
            .expect(1)
            .mount(&server)
            .await;

        let result = release_service(&server)
            .create(
                &test_repo(),
                &ReleaseCreateOptions {
                    tag_name: "v2.5.0".into(),
                    target: None,
                    title: None,
                    body: None,
                    draft,
                    prerelease,
                    generate_notes: generate,
                },
            )
            .await
            .unwrap();
        assert_eq!(result.release.state, expected_state);
        assert_eq!(result.message.as_deref(), Some(expected_msg));
    }
}

#[tokio::test]
async fn create_rejects_generate_notes_with_body() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .create(
            &test_repo(),
            &ReleaseCreateOptions {
                tag_name: "v2.5.0".into(),
                target: None,
                title: None,
                body: Some("notes".into()),
                draft: false,
                prerelease: false,
                generate_notes: true,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("--generate-notes"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn create_requires_tag_name() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .create(
            &test_repo(),
            &ReleaseCreateOptions {
                tag_name: "  ".into(),
                target: None,
                title: None,
                body: None,
                draft: false,
                prerelease: false,
                generate_notes: false,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }));
}

#[tokio::test]
async fn create_maps_422_validation_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(err(422, "Validation Failed: tag_name is invalid"))
        .mount(&server)
        .await;
    let e = release_service(&server)
        .create(
            &test_repo(),
            &ReleaseCreateOptions {
                tag_name: "v2.5.0".into(),
                target: None,
                title: None,
                body: None,
                draft: false,
                prerelease: false,
                generate_notes: false,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(e, GitHubError::Validation { status: 422, .. }),
        "got {e:?}"
    );
}

// ===========================================================================
// 4. edit / publish
// ===========================================================================

#[tokio::test]
async fn edit_publishes_draft_with_draft_false() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "Draft", true, false)).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/releases/7"))
        .and(body_json(json!({ "draft": false })))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;

    let result = release_service(&server)
        .edit(
            &test_repo(),
            "v2.5.0",
            &ReleaseEditOptions {
                draft: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.action, "edit");
    assert_eq!(result.release.state, "published");
    assert_eq!(result.message.as_deref(), Some("published release v2.5.0"));
}

#[tokio::test]
async fn edit_title_body_and_make_latest() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "Old", false, false)).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/releases/7"))
        .and(body_json(json!({
            "name": "New title",
            "body": "Updated notes",
            "make_latest": "true"
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "New title",
            false,
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;

    let result = release_service(&server)
        .edit(
            &test_repo(),
            "v2.5.0",
            &ReleaseEditOptions {
                title: Some("New title".into()),
                body: Some("Updated notes".into()),
                make_latest: Some("true".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.release.title.as_deref(), Some("New title"));
    assert_eq!(result.message.as_deref(), Some("updated release v2.5.0"));
}

#[tokio::test]
async fn edit_turning_published_release_into_draft() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/releases/7"))
        .and(body_json(json!({ "draft": true })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(release_json(7, "v2.5.0", "v2.5.0", true, false)),
        )
        .mount(&server)
        .await;
    let result = release_service(&server)
        .edit(
            &test_repo(),
            "v2.5.0",
            &ReleaseEditOptions {
                draft: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result.message.as_deref(),
        Some("turned release v2.5.0 into a draft")
    );
}

#[tokio::test]
async fn edit_rejects_empty_options_without_http() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .edit(&test_repo(), "v2.5.0", &ReleaseEditOptions::default())
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("nothing to edit"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn edit_rejects_empty_title() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .edit(
            &test_repo(),
            "v2.5.0",
            &ReleaseEditOptions {
                title: Some("  ".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(
                message.contains("title cannot be empty"),
                "message: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn publish_is_edit_with_draft_false() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "Draft", true, false)).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/releases/7"))
        .and(body_json(json!({ "draft": false })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(release_json(7, "v2.5.0", "Draft", false, false)),
        )
        .mount(&server)
        .await;
    let result = release_service(&server)
        .publish(&test_repo(), "v2.5.0")
        .await
        .unwrap();
    assert_eq!(result.message.as_deref(), Some("published release v2.5.0"));
}

// ===========================================================================
// 5. delete
// ===========================================================================

#[tokio::test]
async fn delete_release_keeps_tag_and_reports_it() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/releases/7"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let result = release_service(&server)
        .delete(&test_repo(), "v2.5.0")
        .await
        .unwrap();
    assert!(result.ok);
    assert_eq!(result.id, 7);
    assert_eq!(result.tag_name, "v2.5.0");
    let msg = result.message.unwrap();
    assert!(msg.contains("git tag was kept"), "message: {msg}");
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.url.path() != "/repos/acme/widgets/git/refs/tags/v2.5.0"),
        "delete release must not delete the git tag"
    );
}

#[tokio::test]
async fn delete_missing_release_is_not_found() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .delete(&test_repo(), "v9.9.9")
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::NotFound { .. }), "got {e:?}");
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() != "DELETE"));
}

// ===========================================================================
// 6. Assets: list / upload / conflict / clobber / delete
// ===========================================================================

#[tokio::test]
async fn list_assets_returns_assets() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![
            release_asset_json(10, "datacode", 100, None),
            release_asset_json(
                11,
                "checksums.txt",
                50,
                Some(&format!("sha256:{}", "b".repeat(64))),
            ),
        ],
    )
    .await;

    let assets = release_service(&server)
        .list_assets(&test_repo(), "v2.5.0")
        .await
        .unwrap();
    assert_eq!(assets.repository, "acme/widgets");
    assert_eq!(assets.tag_name, "v2.5.0");
    assert_eq!(assets.release_id, 7);
    assert_eq!(assets.count, 2);
    assert_eq!(assets.items[0].name, "datacode");
    assert_eq!(assets.items[0].content_type, "application/octet-stream");
    assert_eq!(assets.items[0].download_count, Some(3));
    assert_eq!(
        assets.items[1].digest.as_deref(),
        Some(format!("sha256:{}", "b".repeat(64)).as_str())
    );
}

#[tokio::test]
async fn upload_asset_streams_file_and_verifies_size_and_digest() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    let data = b"binary-content-for-upload-test";
    std::fs::write(&file, data).unwrap();
    let digest = format!("sha256:{}", sha256_hex(data));

    // The release's `upload_url` points at the mock API host, so the upload
    // goes to the URL from the release metadata (with `{?name,label}` stripped
    // and `name=` appended) rather than a hand-built API path.
    let mut rel = release_json(7, "v2.5.0", "v2.5.0", false, false);
    rel["upload_url"] = json!(format!(
        "{}/uploads/repos/acme/widgets/releases/7/assets{{?name,label}}",
        server.uri()
    ));
    mount_release_by_tag(&server, rel).await;
    Mock::given(method("POST"))
        .and(path("/uploads/repos/acme/widgets/releases/7/assets"))
        .and(query_param("name", "datacode"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_asset_json(
            20,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )))
        .expect(1)
        .mount(&server)
        .await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(
            20,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )],
    )
    .await;

    let result = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file: file.clone(),
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert!(result.ok);
    assert!(result.size_verified);
    let reqs = server.received_requests().await.unwrap();
    let uploads: Vec<_> = reqs
        .iter()
        .filter(|r| r.method.as_str() == "POST")
        .collect();
    assert_eq!(uploads.len(), 1);
    assert_eq!(
        uploads[0].url.path(),
        "/uploads/repos/acme/widgets/releases/7/assets"
    );
    assert!(uploads[0].url.query().unwrap().contains("name=datacode"));
    assert!(result.ok);
    assert_eq!(result.asset.name, "datacode");
    assert_eq!(result.uploaded_bytes, data.len() as u64);
    assert_eq!(result.content_type, "application/octet-stream");
    assert!(result.size_verified);
    assert_eq!(result.digest_verified, Some(true));
    assert_eq!(result.sha256.as_deref(), Some(sha256_hex(data).as_str()));
    assert!(!result.replaced);
    assert!(result.warnings.is_empty());

    // The upload request carried the raw file bytes and the Content-Type.
    let requests = server.received_requests().await.unwrap();
    let upload = requests
        .iter()
        .find(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/assets"))
        .expect("upload request");
    assert_eq!(upload.body, data);
    assert_eq!(
        upload
            .headers
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream")
    );
    assert_eq!(
        upload
            .headers
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some(data.len().to_string().as_str())
    );
}

#[tokio::test]
async fn upload_asset_name_and_content_type_overrides() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("local.bin");
    std::fs::write(&file, b"abc").unwrap();
    let digest = format!("sha256:{}", sha256_hex(b"abc"));

    mount_release_by_tag(
        &server,
        release_json_on_server(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .and(query_param("name", "datacode-linux-amd64"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_asset_json(
            20,
            "datacode-linux-amd64",
            3,
            Some(&digest),
        )))
        .mount(&server)
        .await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(
            20,
            "datacode-linux-amd64",
            3,
            Some(&digest),
        )],
    )
    .await;

    let result = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: Some("datacode-linux-amd64".into()),
                content_type: Some("application/x-executable".into()),
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(result.asset.name, "datacode-linux-amd64");
    assert_eq!(result.content_type, "application/x-executable");
}

#[tokio::test]
async fn upload_asset_conflict_without_clobber_does_not_upload() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    std::fs::write(&file, b"abc").unwrap();
    let mut rel = release_json(7, "v2.5.0", "v2.5.0", false, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_release_by_tag(&server, release_json_on_server(&server, rel)).await;

    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Conflict { message, .. } => {
            assert!(message.contains("--clobber"), "message: {message}");
        }
        other => panic!("expected Conflict, got {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().all(|r| r.method.as_str() == "GET"),
        "conflict must not write"
    );
}

#[tokio::test]
async fn upload_asset_clobber_deletes_existing_then_uploads() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    let data = b"new-binary";
    std::fs::write(&file, data).unwrap();
    let digest = format!("sha256:{}", sha256_hex(data));

    let mut rel = release_json(7, "v2.5.0", "v2.5.0", false, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_release_by_tag(&server, release_json_on_server(&server, rel)).await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .and(query_param("name", "datacode"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_asset_json(
            21,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )))
        .expect(1)
        .mount(&server)
        .await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(
            21,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )],
    )
    .await;

    let result = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: None,
                content_type: None,
                clobber: true,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert!(result.replaced);
    assert_eq!(result.asset.id, 21);
}

#[tokio::test]
async fn upload_asset_respects_max_bytes() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.bin");
    std::fs::write(&file, vec![0u8; 100]).unwrap();
    mount_release_by_tag(
        &server,
        release_json_on_server(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)),
    )
    .await;

    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: Some(10),
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(
                message.contains("exceeding the limit"),
                "message: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() == "GET"));
}

#[tokio::test]
async fn upload_asset_detects_size_mismatch() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    std::fs::write(&file, b"abc").unwrap();
    mount_release_by_tag(
        &server,
        release_json_on_server(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(release_asset_json(20, "datacode", 3, None)),
        )
        .mount(&server)
        .await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 99, None)],
    )
    .await;

    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("size mismatch"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn upload_asset_detects_digest_mismatch() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    std::fs::write(&file, b"abc").unwrap();
    let wrong = format!("sha256:{}", "0".repeat(64));
    mount_release_by_tag(
        &server,
        release_json_on_server(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_asset_json(
            20,
            "datacode",
            3,
            Some(&wrong),
        )))
        .mount(&server)
        .await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 3, Some(&wrong))],
    )
    .await;

    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("digest mismatch"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn upload_asset_rejects_missing_file() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file: std::path::PathBuf::from("/nonexistent/datacode"),
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "got {e:?}");
}

#[tokio::test]
async fn upload_asset_rejects_path_in_name() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    std::fs::write(&file, b"abc").unwrap();
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file,
                name: Some("../evil".into()),
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("invalid asset name"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn delete_asset_by_name_sends_delete_asset_id() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 3, None)],
    )
    .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let result = release_service(&server)
        .delete_asset(&test_repo(), "v2.5.0", "datacode")
        .await
        .unwrap();
    assert!(result.ok);
    assert_eq!(result.asset_id, 20);
    assert_eq!(result.name, "datacode");
    assert_eq!(
        result.message.as_deref(),
        Some("deleted asset datacode from release v2.5.0")
    );
}

#[tokio::test]
async fn delete_missing_asset_is_not_found_without_delete() {
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 3, None)],
    )
    .await;
    let e = release_service(&server)
        .delete_asset(&test_repo(), "v2.5.0", "nope")
        .await
        .unwrap_err();
    match e {
        GitHubError::NotFound { message, .. } => {
            assert!(
                message.contains("available: datacode"),
                "message: {message}"
            );
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() != "DELETE"));
}

// ===========================================================================
// 7. Assets: download
// ===========================================================================

#[tokio::test]
async fn download_assets_writes_files_and_verifies_digest() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("downloads");
    let data = b"release-binary-bytes";
    let digest = format!("sha256:{}", sha256_hex(data));

    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(
            20,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.to_vec()))
        .mount(&server)
        .await;

    let result = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(result.count, 1);
    assert_eq!(result.tag_name, "v2.5.0");
    let f = &result.files[0];
    assert_eq!(f.name, "datacode");
    assert_eq!(f.size, data.len() as u64);
    assert_eq!(f.digest_verified, Some(true));
    assert!(!f.skipped);
    assert_eq!(std::fs::read(out.join("datacode")).unwrap(), data);
    // No leftover .part file.
    assert!(!out.join(".datacode.rtools-part").exists());
}

#[tokio::test]
async fn download_assets_selects_single_asset_and_skips_existing() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");

    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![
            release_asset_json(20, "datacode", 3, None),
            release_asset_json(21, "checksums.txt", 5, None),
        ],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/21"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"12345".to_vec()))
        .mount(&server)
        .await;

    let service = release_service(&server);
    let result = service
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: Some("checksums.txt".into()),
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(result.count, 1);
    assert_eq!(result.files[0].name, "checksums.txt");
    assert!(out.join("checksums.txt").exists());
    assert!(!out.join("datacode").exists());

    // Second run without --clobber skips the existing file.
    let again = service
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: Some("checksums.txt".into()),
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert!(again.files[0].skipped);
    assert_eq!(again.files[0].digest_verified, None);

    // With --clobber the file is replaced.
    let replaced = service
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: Some("checksums.txt".into()),
                clobber: true,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert!(!replaced.files[0].skipped);
    assert_eq!(std::fs::read(out.join("checksums.txt")).unwrap(), b"12345");
}

#[tokio::test]
async fn download_assets_reports_missing_selected_asset() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 3, None)],
    )
    .await;
    let e = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(dir.path().to_path_buf()),
                asset: Some("nope".into()),
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::NotFound { message, .. } => {
            assert!(
                message.contains("available: datacode"),
                "message: {message}"
            );
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[tokio::test]
async fn download_assets_reports_release_without_assets() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(&server, 7, vec![]).await;
    let e = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(dir.path().to_path_buf()),
                asset: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(
                message.contains("no assets to download"),
                "message: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

#[tokio::test]
async fn download_assets_detects_digest_mismatch_and_cleans_up() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let wrong = format!("sha256:{}", "0".repeat(64));

    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 3, Some(&wrong))],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
        .mount(&server)
        .await;

    let e = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("digest mismatch"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(!out.join("datacode").exists());
    assert!(!out.join(".datacode.rtools-part").exists());
}

#[tokio::test]
async fn download_assets_detects_size_mismatch() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");

    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 10, None)],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
        .mount(&server)
        .await;

    let e = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("size mismatch"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(!out.join("datacode").exists());
    assert!(!out.join(".datacode.rtools-part").exists());
}

#[tokio::test]
async fn download_assets_rejects_body_larger_than_reported_size() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    // A release's `upload_url` points at the mock API host, so the upload
    // path is trusted and routed through the same server.
    let mut rel = release_json(7, "v2.5.0", "v2.5.0", false, false);
    rel["upload_url"] = json!(format!(
        "{}/repos/acme/widgets/releases/7/assets{{?name,label}}",
        server.uri()
    ));
    mount_release_by_tag(&server, release_json_on_server(&server, rel)).await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 10, None)],
    )
    .await;
    // Declared size is 10 bytes; the body streams 11. The download must stop
    // before writing the extra byte and leave no partial or final file.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"0123456789A".to_vec()))
        .mount(&server)
        .await;

    let e = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("exceeds"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(!out.join("datacode").exists());
    assert!(!out.join(".datacode.rtools-part").exists());
}

#[tokio::test]
async fn download_assets_respects_max_bytes_and_cleans_up() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    // Asset metadata claims 100 bytes, the configured limit is 16.
    mount_assets(
        &server,
        7,
        vec![release_asset_json(20, "datacode", 100, None)],
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'x'; 100]))
        .mount(&server)
        .await;

    let e = release_service(&server)
        .download_assets(
            &test_repo(),
            "v2.5.0",
            &ReleaseDownloadOptions {
                output: Some(out.clone()),
                asset: None,
                clobber: false,
                max_bytes: Some(16),
                progress: None,
            },
        )
        .await
        .unwrap_err();
    match e {
        GitHubError::Validation { message, .. } => {
            assert!(message.contains("--max-bytes"), "message: {message}");
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(!out.join("datacode").exists());
    assert!(!out.join(".datacode.rtools-part").exists());
}

#[tokio::test]
async fn upload_asset_ignores_untrusted_upload_url_host() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    let data = b"upload-fallback";
    std::fs::write(&file, data).unwrap();
    let digest = format!("sha256:{}", sha256_hex(data));

    // `upload_url` points at an unrelated host: the client must not send the
    // token there and falls back to the trusted `api_base` endpoint.
    let mut rel = release_json(7, "v2.5.0", "v2.5.0", false, false);
    rel["upload_url"] =
        json!("https://evil.example/repos/acme/widgets/releases/7/assets{?name,label}");
    mount_release_by_tag(&server, release_json_on_server(&server, rel)).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .and(query_param("name", "datacode"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_asset_json(
            20,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )))
        .expect(1)
        .mount(&server)
        .await;
    mount_assets(
        &server,
        7,
        vec![release_asset_json(
            20,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )],
    )
    .await;

    let result = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file: file.clone(),
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap();
    assert!(result.ok);
}

#[tokio::test]
async fn upload_asset_propagates_verification_read_error() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    let data = b"upload-then-500";
    std::fs::write(&file, data).unwrap();
    let digest = format!("sha256:{}", sha256_hex(data));

    mount_release_by_tag(
        &server,
        release_json_on_server(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .and(query_param("name", "datacode"))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_asset_json(
            20,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )))
        .mount(&server)
        .await;
    // The verification re-read of the asset list fails with 500.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(err(500, "boom"))
        .mount(&server)
        .await;

    let e = release_service(&server)
        .upload_asset(
            &test_repo(),
            "v2.5.0",
            &ReleaseAssetUploadOptions {
                file: file.clone(),
                name: None,
                content_type: None,
                clobber: false,
                max_bytes: None,
                progress: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Api { status: 500, .. }), "{e:?}");
}

#[tokio::test]
async fn post_stream_rejects_untrusted_absolute_url() {
    let server = MockServer::start().await;
    let client = client(&server);
    let body = futures::stream::iter(vec![Ok::<Vec<u8>, std::io::Error>(b"x".to_vec())]);
    let e = client
        .post_stream::<_, Value>(
            "https://evil.example/upload",
            "application/octet-stream",
            body,
            Some(1),
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "{e:?}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn post_stream_accepts_configured_api_host() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(release_asset_json(20, "a", 1, None)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let client = client(&server);
    let url = format!(
        "{}/repos/acme/widgets/releases/7/assets?name=a",
        server.uri()
    );
    let body = futures::stream::iter(vec![Ok::<Vec<u8>, std::io::Error>(b"x".to_vec())]);
    let asset: rtools::github::releases::ReleaseAssetJson = client
        .post_stream(&url, "application/octet-stream", body, Some(1))
        .await
        .unwrap();
    assert_eq!(asset.name, "a");
}

// ===========================================================================
// 8. Changelog generator (notes)
// ===========================================================================

/// Mount the ref resolution + compare + closed PRs payloads for
/// `release notes generate --from v2.4.0 --to v2.5.0`.
async fn mount_notes_inputs(server: &MockServer) {
    // from ref: lightweight tag v2.4.0 -> COMMIT_A
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.4.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.4.0", COMMIT_A)))
        .mount(server)
        .await;
    // to ref: annotated tag v2.5.0 -> TAG_SHA -> COMMIT_B
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(annotated_tag_ref_json("v2.5.0", TAG_SHA)),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/tags/{TAG_SHA}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_object_json(
            "v2.5.0",
            TAG_SHA,
            COMMIT_B,
            "Release v2.5.0",
        )))
        .mount(server)
        .await;
    // compare
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/compare/v2.4.0...v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "commits": [
                {
                    "sha": MERGE_SHA,
                    "commit": { "message": "Add release management (#12)" },
                    "author": { "login": "bob" }
                },
                {
                    "sha": "4444444444444444444444444444444444444444",
                    "commit": { "message": "docs: document releases" },
                    "author": { "login": "carol" }
                }
            ],
            "files": [ { "filename": "src/releases.rs" } ]
        })))
        .mount(server)
        .await;
    // closed PRs
    let mut feat = pr_json(12, "merged", "Add release management");
    feat["merge_commit_sha"] = json!(MERGE_SHA);
    feat["body"] = json!("Closes #42, fixes #7");
    feat["user"] = json!({ "login": "alice", "html_url": "https://github.com/alice" });
    feat["labels"] = json!([{ "name": "enhancement" }]);
    let mut bug = pr_json(13, "merged", "fix crash on startup");
    bug["merge_commit_sha"] = json!("9999999999999999999999999999999999999999");
    bug["user"] = json!({ "login": "bob", "html_url": "https://github.com/bob" });
    bug["labels"] = json!([]);
    // A merged PR outside the range and an unmerged PR must be ignored.
    let mut outside = pr_json(14, "merged", "Old PR");
    outside["merge_commit_sha"] = json!("5555555555555555555555555555555555555555");
    let unmerged = pr_json(15, "closed", "Closed not merged");
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "closed"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([feat, bug, outside, unmerged])),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn notes_generate_builds_categorized_changelog() {
    let server = MockServer::start().await;
    mount_notes_inputs(&server).await;

    let changelog = release_service(&server)
        .generate_notes(
            &test_repo(),
            &ChangelogOptions {
                from: "v2.4.0".into(),
                to: "v2.5.0".into(),
                title: "DataCode".into(),
            },
        )
        .await
        .unwrap();

    assert_eq!(changelog.from, "v2.4.0");
    assert_eq!(changelog.to, "v2.5.0");
    assert_eq!(changelog.title, "DataCode");
    assert_eq!(changelog.repository, "acme/widgets");

    // PR #12 (label enhancement) + standalone docs commit.
    assert_eq!(changelog.categories.len(), 2);
    let feat = changelog
        .categories
        .iter()
        .find(|e| e.pr == Some(12))
        .expect("PR #12 entry");
    assert_eq!(feat.category, "features");
    assert_eq!(feat.title, "Add release management");
    assert_eq!(feat.issues, vec![42, 7]);
    assert_eq!(feat.labels, vec!["enhancement"]);
    assert_eq!(feat.authors, vec!["alice", "bob"]);
    assert_eq!(feat.commits, vec![MERGE_SHA]);

    let docs = changelog
        .categories
        .iter()
        .find(|e| e.pr.is_none())
        .expect("docs commit entry");
    assert_eq!(docs.category, "documentation");
    assert_eq!(docs.title, "docs: document releases");
    assert_eq!(docs.authors, vec!["carol"]);

    // Contributors: all have one contribution each, so they are sorted by login.
    assert_eq!(
        changelog
            .contributors
            .iter()
            .map(|c| c.login.as_str())
            .collect::<Vec<_>>(),
        vec!["alice", "bob", "carol"]
    );

    // Markdown output.
    let md = &changelog.markdown;
    assert!(md.starts_with("# DataCode v2.5.0\n"), "md:\n{md}");
    assert!(
        md.contains("## Features\n\n- Add release management (#12) — @alice, @bob\n"),
        "md:\n{md}"
    );
    assert!(
        md.contains("## Documentation\n\n- docs: document releases — @carol\n"),
        "md:\n{md}"
    );
    assert!(
        md.contains("## Contributors\n\n- @alice\n- @bob\n- @carol\n"),
        "md:\n{md}"
    );
}

#[tokio::test]
async fn notes_generate_default_title_is_repo_name() {
    let server = MockServer::start().await;
    mount_notes_inputs(&server).await;

    let changelog = release_service(&server)
        .generate_notes(
            &test_repo(),
            &ChangelogOptions {
                from: "v2.4.0".into(),
                to: "v2.5.0".into(),
                title: "  ".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(changelog.title, "widgets");
    assert!(changelog.markdown.starts_with("# widgets v2.5.0\n"));
}

#[tokio::test]
async fn notes_generate_rejects_same_or_missing_refs() {
    let server = MockServer::start().await;
    let service = release_service(&server);

    let e = service
        .generate_notes(
            &test_repo(),
            &ChangelogOptions {
                from: "v2.5.0".into(),
                to: "v2.5.0".into(),
                title: "x".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "got {e:?}");

    let e = service
        .generate_notes(
            &test_repo(),
            &ChangelogOptions {
                from: "".into(),
                to: "v2.5.0".into(),
                title: "x".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::Validation { .. }), "got {e:?}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn notes_generate_missing_ref_is_not_found() {
    let server = MockServer::start().await;
    let e = release_service(&server)
        .generate_notes(
            &test_repo(),
            &ChangelogOptions {
                from: "v0.0.1".into(),
                to: "v2.5.0".into(),
                title: "x".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, GitHubError::NotFound { .. }), "got {e:?}");
}

// ===========================================================================
// 9. Validation
// ===========================================================================

async fn mount_validation_base(server: &MockServer, release: Option<Value>, checks: Value) {
    // Tag ref -> COMMIT_A, commit exists.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_A}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_A, "Release v2.5.0")),
        )
        .mount(server)
        .await;
    if let Some(rel) = release {
        mount_release_by_tag(server, rel).await;
    }
    // CI checks for the commit.
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{COMMIT_A}/check-runs"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(checks))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/acme/widgets/commits/{COMMIT_A}/status"
        )))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "state": "success", "total_count": 0, "statuses": [] })),
        )
        .mount(server)
        .await;
}

fn check_runs(total: usize, runs: Vec<Value>) -> Value {
    json!({ "total_count": total, "check_runs": runs })
}

#[tokio::test]
async fn validate_ready_when_everything_passes() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", true, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_validation_base(
        &server,
        Some(rel),
        check_runs(
            1,
            vec![check_run_json(1, "ci / test", "completed", Some("success"))],
        ),
    )
    .await;

    let result = release_service(&server)
        .validate(
            &test_repo(),
            "v2.5.0",
            &ReleaseValidateOptions {
                expect_assets: vec!["datacode".into()],
                require_ci: true,
                require_checks: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(result.tag, "v2.5.0");
    assert_eq!(result.repository, "acme/widgets");
    assert!(result.ready, "checks: {:?}", result.checks);
    assert_eq!(result.result, "READY");
    let names: Vec<&str> = result.checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "tag_exists",
            "target_commit",
            "release_not_published",
            "release_notes",
            "assets",
            "ci_checks",
            "required_checks"
        ]
    );
    assert!(
        result.checks.iter().all(|c| c.status == "ok"),
        "{:?}",
        result.checks
    );
    // Validation is read-only.
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() == "GET"));
}

#[tokio::test]
async fn validate_missing_tag_is_not_ready_with_single_check() {
    let server = MockServer::start().await;
    let result = release_service(&server)
        .validate(&test_repo(), "v2.5.0", &ReleaseValidateOptions::default())
        .await
        .unwrap();
    assert!(!result.ready);
    assert_eq!(result.result, "NOT READY");
    assert_eq!(result.checks.len(), 1);
    assert_eq!(result.checks[0].name, "tag_exists");
    assert_eq!(result.checks[0].status, "error");
    assert!(result.checks[0].message.contains("does not exist"));
}

#[tokio::test]
async fn validate_already_published_is_not_ready() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", false, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_validation_base(
        &server,
        Some(rel),
        check_runs(
            1,
            vec![check_run_json(1, "ci / test", "completed", Some("success"))],
        ),
    )
    .await;

    let result = release_service(&server)
        .validate(&test_repo(), "v2.5.0", &ReleaseValidateOptions::default())
        .await
        .unwrap();
    assert!(!result.ready);
    let check = result
        .checks
        .iter()
        .find(|c| c.name == "release_not_published")
        .unwrap();
    assert_eq!(check.status, "error");
    assert!(check.message.contains("already published"));
}

#[tokio::test]
async fn validate_missing_expected_asset_is_error() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", true, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_validation_base(
        &server,
        Some(rel),
        check_runs(
            1,
            vec![check_run_json(1, "ci / test", "completed", Some("success"))],
        ),
    )
    .await;

    let result = release_service(&server)
        .validate(
            &test_repo(),
            "v2.5.0",
            &ReleaseValidateOptions {
                expect_assets: vec!["datacode".into(), "checksums.txt".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!result.ready);
    let check = result.checks.iter().find(|c| c.name == "assets").unwrap();
    assert_eq!(check.status, "error");
    assert!(
        check.message.contains("checksums.txt"),
        "message: {}",
        check.message
    );
}

#[tokio::test]
async fn validate_pending_checks_warn_by_default_and_fail_with_require_checks() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", true, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_validation_base(
        &server,
        Some(rel),
        check_runs(1, vec![check_run_json(1, "ci / test", "in_progress", None)]),
    )
    .await;

    let service = release_service(&server);
    let lenient = service
        .validate(&test_repo(), "v2.5.0", &ReleaseValidateOptions::default())
        .await
        .unwrap();
    assert!(
        lenient.ready,
        "pending checks are warnings by default: {:?}",
        lenient.checks
    );
    let check = lenient
        .checks
        .iter()
        .find(|c| c.name == "required_checks")
        .unwrap();
    assert_eq!(check.status, "warning");
    assert!(check.message.contains("pending"));

    let strict = service
        .validate(
            &test_repo(),
            "v2.5.0",
            &ReleaseValidateOptions {
                require_checks: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!strict.ready);
    let check = strict
        .checks
        .iter()
        .find(|c| c.name == "required_checks")
        .unwrap();
    assert_eq!(check.status, "error");
}

#[tokio::test]
async fn validate_no_ci_checks_fails_only_with_require_ci() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", true, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_validation_base(&server, Some(rel), check_runs(0, vec![])).await;

    let service = release_service(&server);
    let lenient = service
        .validate(&test_repo(), "v2.5.0", &ReleaseValidateOptions::default())
        .await
        .unwrap();
    assert!(lenient.ready);
    let check = lenient
        .checks
        .iter()
        .find(|c| c.name == "ci_checks")
        .unwrap();
    assert_eq!(check.status, "warning");

    let strict = service
        .validate(
            &test_repo(),
            "v2.5.0",
            &ReleaseValidateOptions {
                require_ci: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!strict.ready);
    let check = strict
        .checks
        .iter()
        .find(|c| c.name == "ci_checks")
        .unwrap();
    assert_eq!(check.status, "error");
}

#[tokio::test]
async fn validate_release_without_notes_is_not_ready() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", true, false);
    rel["body"] = json!("");
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    mount_validation_base(
        &server,
        Some(rel),
        check_runs(
            1,
            vec![check_run_json(1, "ci / test", "completed", Some("success"))],
        ),
    )
    .await;

    let result = release_service(&server)
        .validate(&test_repo(), "v2.5.0", &ReleaseValidateOptions::default())
        .await
        .unwrap();
    assert!(!result.ready);
    let check = result
        .checks
        .iter()
        .find(|c| c.name == "release_notes")
        .unwrap();
    assert_eq!(check.status, "error");
}

// ===========================================================================
// 10. Error mapping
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
            .and(path("/repos/acme/widgets/releases"))
            .respond_with(err(status, &format!("status {status}")))
            .mount(&server)
            .await;
        let e = release_service(&server)
            .list(&test_repo(), &ReleaseListOptions::default())
            .await
            .unwrap_err();
        match (check, &e) {
            ("unauthorized", GitHubError::Unauthorized { .. }) => {}
            ("forbidden", GitHubError::Unauthorized { status: 403, .. }) => {}
            ("not_found", GitHubError::NotFound { .. }) => {}
            ("api", GitHubError::Api { status: 500, .. }) => {}
            _ => panic!("status {status} mapped to unexpected error {e:?}"),
        }
    }
}

#[tokio::test]
async fn create_maps_409_conflict() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(err(409, "Conflict"))
        .mount(&server)
        .await;
    let e = release_service(&server)
        .create(
            &test_repo(),
            &ReleaseCreateOptions {
                tag_name: "v2.5.0".into(),
                target: None,
                title: None,
                body: None,
                draft: false,
                prerelease: false,
                generate_notes: false,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(e, GitHubError::Conflict { status: 409, .. }),
        "got {e:?}"
    );
}

#[tokio::test]
async fn edit_uses_partial_json_matcher_shape() {
    // Sanity check that the PATCH body only carries the edited fields.
    let server = MockServer::start().await;
    mount_release_by_tag(&server, release_json(7, "v2.5.0", "v2.5.0", false, false)).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/releases/7"))
        .and(body_partial_json(json!({ "prerelease": true })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(release_json(7, "v2.5.0", "v2.5.0", false, true)),
        )
        .mount(&server)
        .await;
    let result = release_service(&server)
        .edit(
            &test_repo(),
            "v2.5.0",
            &ReleaseEditOptions {
                prerelease: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(result.release.state, "prerelease");
}
