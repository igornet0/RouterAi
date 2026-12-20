//! CLI end-to-end tests for `rtools git tag` and `rtools git release`
//! (v5: GitHub Releases Management).
//!
//! Every HTTP request goes to an in-process `wiremock` server; there are no
//! real GitHub calls and no mutations outside the mock.

#[path = "common/github_fixtures.rs"]
mod fixtures;

use std::process::{Command, Stdio};

use fixtures::*;
use serde_json::{json, Value};
use wiremock::matchers::{body_json, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const COMMIT_A: &str = "1111111111111111111111111111111111111111";
const COMMIT_B: &str = "2222222222222222222222222222222222222222";
const MERGE_SHA: &str = "3333333333333333333333333333333333333333";
const TAG_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

fn run_rtools(args: &[&str], api_url: Option<&str>, repo: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(bin());
    cmd.args(args);
    if let Some(repo) = repo {
        cmd.arg("--repo").arg(repo);
    }
    if let Some(url) = api_url {
        cmd.arg("--api-url").arg(url);
    }
    cmd.env("GITHUB_TOKEN", "test-token");
    cmd.env("RTOOLS_GITHUB_CONFIG", "/nonexistent-config");
    cmd.env("NO_COLOR", "1");
    cmd.stdin(Stdio::null());
    cmd.output().unwrap()
}

/// Run `rtools git tag <args> --repo acme/widgets --api-url <uri>`.
fn run_tag(server: &MockServer, args: &[&str]) -> std::process::Output {
    let mut full = vec!["git", "tag"];
    full.extend_from_slice(args);
    run_rtools(&full, Some(&server.uri()), Some("acme/widgets"))
}

/// Run `rtools git release <args> --repo acme/widgets --api-url <uri>`.
fn run_release(server: &MockServer, args: &[&str]) -> std::process::Output {
    let mut full = vec!["git", "release"];
    full.extend_from_slice(args);
    run_rtools(&full, Some(&server.uri()), Some("acme/widgets"))
}

/// Run `rtools git release <args> ... --workspace <dir>` so workspace-relative
/// `--output`/`--notes-file` paths resolve inside an isolated temp directory.
fn run_release_in(
    workspace: &std::path::Path,
    server: &MockServer,
    args: &[&str],
) -> std::process::Output {
    let mut full = vec!["git", "release"];
    full.extend_from_slice(args);
    let ws = workspace.to_str().unwrap();
    full.extend_from_slice(&["--workspace", ws]);
    run_rtools(&full, Some(&server.uri()), Some("acme/widgets"))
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

/// Point a release's `upload_url` at the in-process mock server so the
/// upload goes to the (trusted) `api_base` host instead of the real
/// `uploads.github.com`.
fn release_on_server(server: &MockServer, mut rel: Value) -> Value {
    let id = rel["id"].as_u64().unwrap_or(0);
    rel["upload_url"] = json!(format!(
        "{}/repos/acme/widgets/releases/{id}/assets{{?name,label}}",
        server.uri()
    ));
    rel
}

fn err(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "message": message }))
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn check_runs(total: usize, runs: Vec<Value>) -> Value {
    json!({ "total_count": total, "check_runs": runs })
}

// ===========================================================================
// Tags: list / view / create / delete
// ===========================================================================

async fn mount_tag_list(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "name": "v2.5.0", "commit": { "sha": COMMIT_B, "message": "Release v2.5.0\n\nbody" } },
            { "name": "v2.4.0", "commit": { "sha": COMMIT_A, "message": "Release v2.4.0" } }
        ])))
        .mount(server)
        .await;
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
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_B}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_B, "Release v2.5.0")),
        )
        .mount(server)
        .await;
    // Note: wiremock matches mocks in insertion order, so the generic
    // "not found" fallback is mounted last and only serves unmatched paths
    // (e.g. `view v9.9.9`).
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.4.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.4.0", COMMIT_A)))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_A}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_A, "Release v2.4.0")),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/widgets/.*"))
        .respond_with(err(404, "Not Found"))
        .mount(server)
        .await;
}

#[tokio::test]
async fn tag_list_text_and_json() {
    let server = MockServer::start().await;
    mount_tag_list(&server).await;

    let out = run_tag(&server, &["list"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Tags in acme/widgets (2 tag(s))"), "{text}");
    assert!(text.contains("v2.5.0"), "{text}");
    assert!(text.contains("v2.4.0"), "{text}");

    let out = run_tag(&server, &["list", "--json", "--pretty"]);
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["name"], "v2.5.0");
    assert_eq!(v["items"][0]["kind"], "annotated");
    assert_eq!(v["items"][0]["commit_sha"], COMMIT_B);
    assert_eq!(v["items"][0]["tag_sha"], TAG_SHA);
    assert_eq!(v["items"][0]["message"], "Release v2.5.0");
    assert_eq!(v["items"][1]["name"], "v2.4.0");
    assert_eq!(v["items"][1]["kind"], "lightweight");
    assert_eq!(v["items"][1]["commit_sha"], COMMIT_A);
    assert!(v["items"][1].get("tag_sha").is_none());
    assert!(stdout(&out).starts_with("{\n"), "pretty JSON expected");
}

#[tokio::test]
async fn tag_list_empty_and_pagination_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/tags"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let out = run_tag(&server, &["list"]);
    assert_ok(&out);
    assert!(
        stdout(&out).contains("No tags found in acme/widgets"),
        "{}",
        stdout(&out)
    );
    let v = json_out(&run_tag(&server, &["list", "--json"]));
    assert_eq!(v["count"], 0);
    assert_eq!(v["items"], json!([]));
}

#[tokio::test]
async fn tag_view_shows_annotated_details_and_missing_is_exit_2() {
    let server = MockServer::start().await;
    mount_tag_list(&server).await;

    let out = run_tag(&server, &["view", "v2.5.0"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Tag v2.5.0 in acme/widgets"), "{text}");
    assert!(text.contains("ANNOTATED"), "{text}");
    assert!(text.contains(COMMIT_B), "{text}");
    assert!(text.contains(TAG_SHA), "{text}");
    assert!(text.contains("Release v2.5.0"), "{text}");
    assert!(text.contains("Alice"), "{text}");

    let v = json_out(&run_tag(&server, &["view", "v2.5.0", "--json"]));
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["tag"]["name"], "v2.5.0");
    assert_eq!(v["tag"]["kind"], "annotated");
    assert_eq!(v["tag"]["commit_sha"], COMMIT_B);
    assert_eq!(v["tag"]["tagger_name"], "Alice");
    assert_eq!(v["tag"]["tagger_email"], "alice@example.com");
    assert_eq!(v["tag"]["created_at"], "2026-05-01T10:00:00Z");
    assert_eq!(v["tag"]["commit_subject"], "Release v2.5.0");

    // Missing tag -> NotFound -> exit 2.
    let out = run_tag(&server, &["view", "v9.9.9"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("v9.9.9"), "{}", stderr(&out));
    assert!(stderr(&out).contains("not found"), "{}", stderr(&out));
}

/// Mount `GET /git/ref/tags/v2.5.0` as missing (404), `main` branch ref and
/// the commit it points to.
async fn mount_tag_create_base(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/heads/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "ref": "refs/heads/main",
            "url": "https://api.github.com/repos/acme/widgets/git/refs/heads/main",
            "object": { "type": "commit", "sha": COMMIT_A, "url": null }
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_A}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_A, "Release v2.5.0")),
        )
        .mount(server)
        .await;
}

/// Mount the "v2.5.0 was just created" read-back refs *after* the write mocks
/// (wiremock matches in insertion order, so the 404 "does not exist yet" mock
/// must come first).
async fn mount_tag_created_lightweight(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .mount(server)
        .await;
}

async fn mount_tag_created_annotated(server: &MockServer) {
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
            COMMIT_A,
            "Release v2.5.0",
        )))
        .mount(server)
        .await;
}

#[tokio::test]
async fn tag_create_lightweight_posts_ref_only() {
    let server = MockServer::start().await;
    mount_tag_create_base(&server).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .and(body_json(
            json!({ "ref": "refs/tags/v2.5.0", "sha": COMMIT_A }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .expect(2)
        .mount(&server)
        .await;
    // Read-back after creation.
    mount_tag_created_lightweight(&server).await;

    let out = run_tag(&server, &["create", "v2.5.0", "--ref", "main"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("created lightweight tag v2.5.0"), "{text}");
    assert!(text.contains("refs/heads/main"), "{text}");

    let v = json_out(&run_tag(
        &server,
        &["create", "v2.5.0", "--ref", "main", "--json"],
    ));
    assert_eq!(v["action"], "create");
    assert_eq!(v["ok"], true);
    assert_eq!(v["tag"]["kind"], "lightweight");
    assert_eq!(v["tag"]["commit_sha"], COMMIT_A);

    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.url.path() != "/repos/acme/widgets/git/tags"),
        "lightweight tag must not POST /git/tags"
    );
}

#[tokio::test]
async fn tag_create_annotated_posts_tag_object_then_ref() {
    let server = MockServer::start().await;
    mount_tag_create_base(&server).await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/tags"))
        .and(body_json(json!({
            "tag": "v2.5.0",
            "message": "Release v2.5.0",
            "object": COMMIT_A,
            "type": "commit"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "sha": TAG_SHA,
            "tag": "v2.5.0",
            "message": "Release v2.5.0",
            "tagger": { "name": "Alice", "email": "alice@example.com", "date": "2026-05-01T10:00:00Z" },
            "object": { "type": "commit", "sha": COMMIT_A, "url": null }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/git/refs"))
        .and(body_json(
            json!({ "ref": "refs/tags/v2.5.0", "sha": TAG_SHA }),
        ))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(annotated_tag_ref_json("v2.5.0", TAG_SHA)),
        )
        .expect(1)
        .mount(&server)
        .await;
    mount_tag_created_annotated(&server).await;

    let out = run_tag(
        &server,
        &[
            "create",
            "v2.5.0",
            "--ref",
            "main",
            "--message",
            "Release v2.5.0",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["action"], "create");
    assert_eq!(v["tag"]["kind"], "annotated");
    assert_eq!(v["tag"]["tag_sha"], TAG_SHA);
    assert_eq!(v["tag"]["commit_sha"], COMMIT_A);
    assert_eq!(v["tag"]["message"], "Release v2.5.0");
    assert_eq!(
        v["message"],
        "created annotated tag v2.5.0 at refs/heads/main"
    );

    // Ordering: POST /git/tags before POST /git/refs.
    let requests = server.received_requests().await.unwrap();
    let tag_pos = requests
        .iter()
        .position(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/git/tags"))
        .expect("POST /git/tags");
    let ref_pos = requests
        .iter()
        .position(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/git/refs"))
        .expect("POST /git/refs");
    assert!(
        tag_pos < ref_pos,
        "tag object must be created before the ref"
    );
}

#[tokio::test]
async fn tag_create_existing_tag_is_conflict_exit_2_without_post() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .mount(&server)
        .await;

    let out = run_tag(&server, &["create", "v2.5.0", "--ref", "main"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("already exists"), "{}", stderr(&out));
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().all(|r| r.method.as_str() == "GET"),
        "no write request may be sent for an existing tag"
    );
}

#[tokio::test]
async fn tag_create_missing_target_is_exit_2() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    let out = run_tag(&server, &["create", "v2.5.0", "--ref", "no-such-branch"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("no-such-branch"), "{}", stderr(&out));
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() == "GET"));
}

#[tokio::test]
async fn tag_delete_requires_yes_in_non_tty_and_deletes_with_yes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.5.0", COMMIT_A)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/git/commits/{COMMIT_A}")))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(commit_json(COMMIT_A, "Release v2.5.0")),
        )
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/git/refs/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;

    // Non-TTY without --yes -> exit 2, nothing deleted.
    let out = run_tag(&server, &["delete", "v2.5.0"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method.as_str() != "DELETE"));

    // With --yes -> deleted (two invocations: text + JSON).
    let out = run_tag(&server, &["delete", "v2.5.0", "--yes"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("deleted lightweight tag v2.5.0"), "{text}");
    assert!(text.contains("deleted tag v2.5.0"), "{text}");

    let v = json_out(&run_tag(&server, &["delete", "v2.5.0", "--yes", "--json"]));
    assert_eq!(v["action"], "delete");
    assert_eq!(v["ok"], true);
    assert_eq!(v["message"], "deleted tag v2.5.0");
}

#[tokio::test]
async fn tag_delete_missing_tag_is_exit_2_without_prompt() {
    let server = MockServer::start().await;
    // The fallback 404 names the tag so the error message can be asserted.
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/widgets/.*"))
        .respond_with(err(404, "tag v9.9.9 not found"))
        .mount(&server)
        .await;
    let out = run_tag(&server, &["delete", "v9.9.9", "--yes"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("v9.9.9"), "{}", stderr(&out));
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| r.method.as_str() != "DELETE"));
}

#[tokio::test]
async fn tag_rejects_unsupported_formats() {
    let server = MockServer::start().await;
    for fmt in ["csv", "ndjson"] {
        let out = run_tag(&server, &["list", "--format", fmt]);
        assert_exit(&out, 2);
        assert!(
            stderr(&out).contains("not supported"),
            "fmt {fmt}: {}",
            stderr(&out)
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

// ===========================================================================
// Releases: list / latest / view
// ===========================================================================

async fn mount_release_list(server: &MockServer) {
    let mut published = release_json(1, "v2.5.0", "DataCode v2.5.0", false, false);
    published["assets"] = json!([release_asset_json(10, "datacode", 100, None)]);
    let draft = release_json(2, "v2.6.0", "Draft", true, false);
    let pre = release_json(3, "v3.0.0-rc.1", "RC", false, true);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([published, draft, pre])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn release_list_text_json_and_filters() {
    let server = MockServer::start().await;
    mount_release_list(&server).await;

    let out = run_release(&server, &["list"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(
        text.contains("Releases in acme/widgets (3 release(s))"),
        "{text}"
    );
    assert!(text.contains("v2.5.0"), "{text}");
    assert!(text.contains("PUBLISHED"), "{text}");
    assert!(text.contains("DRAFT"), "{text}");
    assert!(text.contains("PRERELEASE"), "{text}");
    assert!(text.contains("1 asset(s)"), "{text}");

    let v = json_out(&run_release(&server, &["list", "--json", "--pretty"]));
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["count"], 3);
    assert_eq!(v["items"][0]["tag_name"], "v2.5.0");
    assert_eq!(v["items"][0]["state"], "published");
    assert_eq!(v["items"][0]["assets_count"], 1);
    assert_eq!(v["items"][1]["state"], "draft");
    assert_eq!(v["items"][2]["state"], "prerelease");

    let drafts = json_out(&run_release(&server, &["list", "--draft", "--json"]));
    assert_eq!(drafts["count"], 1);
    assert_eq!(drafts["items"][0]["tag_name"], "v2.6.0");

    let pre = json_out(&run_release(&server, &["list", "--prerelease", "--json"]));
    assert_eq!(pre["count"], 1);
    assert_eq!(pre["items"][0]["tag_name"], "v3.0.0-rc.1");

    let pub_only = json_out(&run_release(&server, &["list", "--published", "--json"]));
    assert_eq!(pub_only["count"], 1);
    assert_eq!(pub_only["items"][0]["tag_name"], "v2.5.0");
}

#[tokio::test]
async fn release_latest_text_json_and_not_found() {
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

    let out = run_release(&server, &["latest"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Release v2.5.0 in acme/widgets"), "{text}");
    assert!(text.contains("PUBLISHED"), "{text}");
    assert!(text.contains("Notes"), "{text}");
    assert!(text.contains("## Changes"), "{text}");

    let v = json_out(&run_release(&server, &["latest", "--json"]));
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["release"]["tag_name"], "v2.5.0");
    assert_eq!(v["release"]["state"], "published");
    assert_eq!(v["release"]["author"], "alice");

    // No published release -> GitHub 404 -> exit 2.
    let empty = MockServer::start().await;
    let out = run_release(&empty, &["latest"]);
    assert_exit(&out, 2);
}

#[tokio::test]
async fn release_view_text_json_and_missing() {
    let server = MockServer::start().await;
    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", false, false);
    rel["assets"] = json!([
        release_asset_json(
            20,
            "datacode",
            1024,
            Some(&format!("sha256:{}", "b".repeat(64)))
        ),
        release_asset_json(21, "checksums.txt", 64, None)
    ]);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(rel))
        .mount(&server)
        .await;

    let out = run_release(&server, &["view", "v2.5.0"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("Release v2.5.0 in acme/widgets"), "{text}");
    assert!(text.contains("id 7"), "{text}");
    assert!(text.contains("DataCode v2.5.0"), "{text}");
    assert!(text.contains("Assets (2)"), "{text}");
    assert!(text.contains("datacode"), "{text}");
    assert!(text.contains("checksums.txt"), "{text}");

    let v = json_out(&run_release(&server, &["view", "v2.5.0", "--json"]));
    assert_eq!(v["release"]["id"], 7);
    assert_eq!(v["release"]["assets"][0]["name"], "datacode");
    assert_eq!(v["release"]["assets"][1]["name"], "checksums.txt");

    let out = run_release(&server, &["view", "v9.9.9"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("Not Found"), "{}", stderr(&out));
}

// ===========================================================================
// Releases: create / edit / delete
// ===========================================================================

#[tokio::test]
async fn release_create_with_notes_file_sends_expected_payload() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let changelog = dir.path().join("CHANGELOG.md");
    std::fs::write(&changelog, "# DataCode v2.5.0\n\n- stuff\n").unwrap();

    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .and(body_json(json!({
            "tag_name": "v2.5.0",
            "target_commitish": "main",
            "name": "DataCode v2.5.0",
            "body": "# DataCode v2.5.0\n\n- stuff"
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .expect(2)
        .mount(&server)
        .await;

    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "create",
            "--tag",
            "v2.5.0",
            "--title",
            "DataCode v2.5.0",
            "--notes-file",
            "CHANGELOG.md",
            "--target",
            "main",
        ],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("created release v2.5.0"), "{text}");
    assert!(text.contains("PUBLISHED"), "{text}");

    let v = json_out(&run_release_in(
        dir.path(),
        &server,
        &[
            "create",
            "--tag",
            "v2.5.0",
            "--title",
            "DataCode v2.5.0",
            "--notes-file",
            "CHANGELOG.md",
            "--target",
            "main",
            "--json",
        ],
    ));
    assert_eq!(v["action"], "create");
    assert_eq!(v["ok"], true);
    assert_eq!(v["message"], "created release v2.5.0");
    assert_eq!(v["release"]["tag_name"], "v2.5.0");
}

#[tokio::test]
async fn release_create_draft_prerelease_and_generate_notes() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .and(body_json(json!({
            "tag_name": "v2.6.0",
            "draft": true,
            "prerelease": true,
            "generate_release_notes": true
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(release_json(8, "v2.6.0", "v2.6.0", true, true)),
        )
        .expect(1)
        .mount(&server)
        .await;

    let out = run_release(
        &server,
        &[
            "create",
            "--tag",
            "v2.6.0",
            "--draft",
            "--prerelease",
            "--generate-notes",
            "--json",
        ],
    );
    let v = json_out(&out);
    assert_eq!(v["message"], "created draft release v2.6.0");
    assert_eq!(v["release"]["draft"], true);
    assert_eq!(v["release"]["prerelease"], true);
}

#[tokio::test]
async fn release_create_rejects_generate_notes_with_notes_file_without_http() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, "notes").unwrap();

    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "create",
            "--tag",
            "v2.5.0",
            "--generate-notes",
            "--notes-file",
            "notes.md",
        ],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("--generate-notes"),
        "{}",
        stderr(&out)
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn release_create_rejects_notes_and_notes_file_together() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, "notes").unwrap();
    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "create",
            "--tag",
            "v2.5.0",
            "--notes",
            "inline",
            "--notes-file",
            "notes.md",
        ],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("cannot be combined"),
        "{}",
        stderr(&out)
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn release_create_missing_notes_file_is_exit_2() {
    let server = MockServer::start().await;
    let out = run_release(
        &server,
        &[
            "create",
            "--tag",
            "v2.5.0",
            "--notes-file",
            "/no/such/file.md",
        ],
    );
    assert_exit(&out, 2);
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn release_paths_outside_workspace_are_rejected() {
    // SEC-11: `--notes-file`, `--output` (download dir, changelog file) must
    // stay inside the workspace; nothing is written outside it.
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_notes = outside.path().join("notes.md");
    std::fs::write(&outside_notes, "notes").unwrap();

    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "create",
            "--tag",
            "v2.5.0",
            "--notes-file",
            outside_notes.to_str().unwrap(),
        ],
    );
    assert_exit(&out, 2);
    assert!(server.received_requests().await.unwrap().is_empty());

    // `upload` reads only inside the workspace.
    let out = run_release_in(
        dir.path(),
        &server,
        &["upload", "v2.5.0", outside_notes.to_str().unwrap()],
    );
    assert_exit(&out, 2);
    assert!(server.received_requests().await.unwrap().is_empty());

    // `download --output` outside the workspace is a rejected path -> exit 2
    // (same class as `upload <FILE>` / `--notes-file`); symlink escapes are
    // rejected too and nothing is written outside.
    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "download",
            "v2.5.0",
            "--output",
            outside.path().to_str().unwrap(),
        ],
    );
    assert_exit(&out, 2);
    assert!(server.received_requests().await.unwrap().is_empty());

    let out = run_release_in(
        dir.path(),
        &server,
        &["download", "v2.5.0", "--output", "../escape"],
    );
    assert_exit(&out, 2);
    assert!(server.received_requests().await.unwrap().is_empty());

    // A symlink inside the workspace pointing outside is refused too.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
        let out = run_release_in(
            dir.path(),
            &server,
            &["download", "v2.5.0", "--output", "link"],
        );
        assert_exit(&out, 2);
        assert!(
            stderr(&out).contains("outside workspace"),
            "{}",
            stderr(&out)
        );
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    // `notes generate --output` outside the workspace is refused after the
    // changelog is computed, without writing anything.
    mount_notes_inputs(&server).await;
    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "notes",
            "generate",
            "--from",
            "v2.4.0",
            "--to",
            "v2.5.0",
            "--output",
            outside_notes.to_str().unwrap(),
        ],
    );
    assert_exit(&out, 1);
    assert_eq!(std::fs::read_to_string(&outside_notes).unwrap(), "notes");
}

#[tokio::test]
async fn release_create_requires_tag_flag() {
    let out = run_rtools(
        &["git", "release", "create", "--title", "x"],
        None,
        Some("acme/widgets"),
    );
    // clap usage error -> exit 2.
    assert_exit(&out, 2);
}

#[tokio::test]
async fn release_edit_publishes_draft_and_edits_title() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(release_json(7, "v2.5.0", "Draft", true, false)),
        )
        .mount(&server)
        .await;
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

    let out = run_release(&server, &["edit", "v2.5.0", "--draft=false"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("published release v2.5.0"), "{text}");
    assert!(text.contains("PUBLISHED"), "{text}");

    // Editing a published release's title.
    let server2 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(release_json(7, "v2.5.0", "Old", false, false)),
        )
        .mount(&server2)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/acme/widgets/releases/7"))
        .and(body_json(json!({ "name": "New title" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "New title",
            false,
            false,
        )))
        .expect(1)
        .mount(&server2)
        .await;
    let v = json_out(&run_release(
        &server2,
        &["edit", "v2.5.0", "--title", "New title", "--json"],
    ));
    assert_eq!(v["message"], "updated release v2.5.0");
    assert_eq!(v["release"]["title"], "New title");
}

#[tokio::test]
async fn release_edit_without_changes_is_exit_2_without_http() {
    let server = MockServer::start().await;
    let out = run_release(&server, &["edit", "v2.5.0"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("nothing to edit"), "{}", stderr(&out));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn release_delete_requires_yes_and_keeps_tag() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/releases/7"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;

    // Non-TTY without --yes -> exit 2, no DELETE.
    let out = run_release(&server, &["delete", "v2.5.0"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method.as_str() != "DELETE"));

    // With --yes -> deleted (two invocations: text + JSON).
    let out = run_release(&server, &["delete", "v2.5.0", "--yes"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("deleted release v2.5.0"), "{text}");
    assert!(text.contains("git tag was kept"), "{text}");

    let v = json_out(&run_release(
        &server,
        &["delete", "v2.5.0", "--yes", "--json"],
    ));
    assert_eq!(v["action"], "delete");
    assert_eq!(v["ok"], true);
    assert_eq!(v["id"], 7);
    assert!(v["message"].as_str().unwrap().contains("git tag was kept"));

    let requests = server.received_requests().await.unwrap();
    assert!(
        requests
            .iter()
            .all(|r| r.url.path() != "/repos/acme/widgets/git/refs/tags/v2.5.0"),
        "delete release must not delete the git tag"
    );
}

#[tokio::test]
async fn release_delete_missing_is_exit_2_without_prompt() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/acme/widgets/.*"))
        .respond_with(err(404, "release v9.9.9 not found"))
        .mount(&server)
        .await;
    let out = run_release(&server, &["delete", "v9.9.9", "--yes"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("v9.9.9"), "{}", stderr(&out));
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method.as_str() != "DELETE"));
}

// ===========================================================================
// Release assets: assets / upload / download / asset delete
// ===========================================================================

#[tokio::test]
async fn release_assets_list_text_and_json() {
    let server = MockServer::start().await;
    let rel = release_json(7, "v2.5.0", "DataCode v2.5.0", false, false);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(rel))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            release_asset_json(
                20,
                "datacode",
                2048,
                Some(&format!("sha256:{}", "c".repeat(64)))
            ),
            release_asset_json(21, "checksums.txt", 64, None)
        ])))
        .mount(&server)
        .await;

    let out = run_release(&server, &["assets", "v2.5.0"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(
        text.contains("Assets of release v2.5.0 in acme/widgets (2 asset(s))"),
        "{text}"
    );
    assert!(text.contains("datacode"), "{text}");
    assert!(text.contains("checksums.txt"), "{text}");
    assert!(text.contains("2.0 KiB"), "{text}");

    let v = json_out(&run_release(&server, &["assets", "v2.5.0", "--json"]));
    assert_eq!(v["repository"], "acme/widgets");
    assert_eq!(v["tag_name"], "v2.5.0");
    assert_eq!(v["release_id"], 7);
    assert_eq!(v["count"], 2);
    assert_eq!(v["items"][0]["name"], "datacode");
    assert_eq!(v["items"][1]["name"], "checksums.txt");
}

#[tokio::test]
async fn release_upload_streams_file_verifies_and_reports_json() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    let data = b"binary-content-for-cli-upload";
    std::fs::write(&file, data).unwrap();
    let digest = format!("sha256:{}", sha256_hex(data));

    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_on_server(
            &server,
            release_json(7, "v2.5.0", "DataCode v2.5.0", false, false),
        )))
        .mount(&server)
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
        .expect(2)
        .mount(&server)
        .await;
    // Verification re-reads the asset list.
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([release_asset_json(
                20,
                "datacode",
                data.len() as u64,
                Some(&digest)
            )])),
        )
        .mount(&server)
        .await;

    let out = run_release_in(dir.path(), &server, &["upload", "v2.5.0", "datacode"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("uploaded datacode"), "{text}");
    assert!(text.contains("size verified:   yes"), "{text}");
    assert!(text.contains("digest verified: yes"), "{text}");
    assert!(text.contains(&sha256_hex(data)), "{text}");
    // Progress goes to stderr, not stdout.
    assert!(stderr(&out).contains("Uploading:"), "{}", stderr(&out));

    let v = json_out(&run_release_in(
        dir.path(),
        &server,
        &["upload", "v2.5.0", "datacode", "--json"],
    ));
    assert_eq!(v["ok"], true);
    assert_eq!(v["asset"]["name"], "datacode");
    assert_eq!(v["uploaded_bytes"], data.len() as u64);
    assert_eq!(v["size_verified"], true);
    assert_eq!(v["digest_verified"], true);
    assert_eq!(v["sha256"], sha256_hex(data));
    assert_eq!(v["replaced"], false);

    // The upload request carried the raw bytes.
    let requests = server.received_requests().await.unwrap();
    let upload = requests
        .iter()
        .find(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/assets"))
        .expect("upload request");
    assert_eq!(upload.body, data);
}

#[tokio::test]
async fn release_upload_conflict_is_exit_2_and_clobber_replaces() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("datacode");
    let data = b"new-binary";
    std::fs::write(&file, data).unwrap();
    let digest = format!("sha256:{}", sha256_hex(data));

    let mut rel = release_json(7, "v2.5.0", "DataCode v2.5.0", false, false);
    rel["assets"] = json!([release_asset_json(20, "datacode", 3, None)]);
    let rel = release_on_server(&server, rel);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(rel))
        .mount(&server)
        .await;

    // Without --clobber -> conflict, exit 2, no POST.
    let out = run_release_in(dir.path(), &server, &["upload", "v2.5.0", "datacode"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("--clobber"), "{}", stderr(&out));
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method.as_str() != "POST"));

    // With --clobber: DELETE old asset, then POST the new one.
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
            30,
            "datacode",
            data.len() as u64,
            Some(&digest),
        )))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([release_asset_json(
                30,
                "datacode",
                data.len() as u64,
                Some(&digest)
            )])),
        )
        .mount(&server)
        .await;

    let v = json_out(&run_release_in(
        dir.path(),
        &server,
        &["upload", "v2.5.0", "datacode", "--clobber", "--json"],
    ));
    assert_eq!(v["replaced"], true);
    assert_eq!(v["asset"]["id"], 30);
}

#[tokio::test]
async fn release_upload_size_limit_is_exit_2_without_post() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.bin");
    std::fs::write(&file, vec![0u8; 100]).unwrap();
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;

    let out = run_release_in(
        dir.path(),
        &server,
        &["upload", "v2.5.0", "big.bin", "--max-bytes", "10"],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("exceeding the limit"),
        "{}",
        stderr(&out)
    );
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method.as_str() != "POST"));
}

#[tokio::test]
async fn release_upload_missing_local_file_is_exit_2() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    // A missing file inside the workspace is reported as not found (exit 2).
    let dir = tempfile::tempdir().unwrap();
    let out = run_release_in(
        dir.path(),
        &server,
        &["upload", "v2.5.0", "no-such-file.bin"],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("path not found") || stderr(&out).contains("cannot read"),
        "{}",
        stderr(&out)
    );
    // An absolute path outside the workspace is rejected before any HTTP.
    let out = run_release_in(
        dir.path(),
        &server,
        &["upload", "v2.5.0", "/no/such/file.bin"],
    );
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("outside workspace") || stderr(&out).contains("path not found"),
        "{}",
        stderr(&out)
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn release_download_verifies_and_keeps_original_names() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out_dir = dir.path().join("downloads");
    let data = b"downloaded-binary";
    let digest = format!("sha256:{}", sha256_hex(data));

    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([release_asset_json(
                20,
                "datacode",
                data.len() as u64,
                Some(&digest)
            )])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data.to_vec()))
        .mount(&server)
        .await;

    let out = run_release_in(
        dir.path(),
        &server,
        &["download", "v2.5.0", "--output", "downloads"],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(
        text.contains("downloaded 1 file(s) from release v2.5.0"),
        "{text}"
    );
    assert!(text.contains("datacode"), "{text}");
    assert!(text.contains("digest ok"), "{text}");
    assert!(stderr(&out).contains("Downloading:"), "{}", stderr(&out));
    assert_eq!(std::fs::read(out_dir.join("datacode")).unwrap(), data);
    assert!(!out_dir.join(".datacode.rtools-part").exists());

    // Second run skips the existing file.
    let out = run_release_in(
        dir.path(),
        &server,
        &["download", "v2.5.0", "--output", "downloads", "--json"],
    );
    let v = json_out(&out);
    assert_eq!(v["count"], 1);
    assert_eq!(v["files"][0]["name"], "datacode");
    assert_eq!(v["files"][0]["skipped"], true);
    assert_eq!(v["files"][0]["digest_verified"], Value::Null);
}

#[tokio::test]
async fn release_download_selects_asset_and_missing_asset_is_exit_2() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let out_dir = dir.path().join("downloads");

    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            release_asset_json(20, "datacode", 3, None),
            release_asset_json(21, "checksums.txt", 2, None)
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/assets/21"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"ok".to_vec()))
        .mount(&server)
        .await;

    let v = json_out(&run_release_in(
        dir.path(),
        &server,
        &[
            "download",
            "v2.5.0",
            "--output",
            "downloads",
            "--asset",
            "checksums.txt",
            "--json",
        ],
    ));
    assert_eq!(v["count"], 1);
    assert_eq!(v["files"][0]["name"], "checksums.txt");
    assert!(out_dir.join("checksums.txt").exists());
    assert!(!out_dir.join("datacode").exists());

    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "download",
            "v2.5.0",
            "--output",
            "downloads",
            "--asset",
            "nope.bin",
        ],
    );
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("nope.bin"), "{}", stderr(&out));
    assert!(stderr(&out).contains("available"), "{}", stderr(&out));
}

#[tokio::test]
async fn release_asset_delete_requires_yes_and_deletes() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release_json(
            7,
            "v2.5.0",
            "DataCode v2.5.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/7/assets"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            release_asset_json(20, "datacode", 3, None),
            release_asset_json(21, "checksums.txt", 2, None)
        ])))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/repos/acme/widgets/releases/assets/20"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&server)
        .await;

    // Non-TTY without --yes -> exit 2, no DELETE.
    let out = run_release(&server, &["asset", "delete", "v2.5.0", "datacode"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("--yes"), "{}", stderr(&out));
    assert!(server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .all(|r| r.method.as_str() != "DELETE"));

    // Unknown asset -> NotFound (exit 2) before any prompt.
    let out = run_release(&server, &["asset", "delete", "v2.5.0", "nope", "--yes"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("available"), "{}", stderr(&out));

    // Two successful invocations (text + JSON).
    let out = run_release(&server, &["asset", "delete", "v2.5.0", "datacode", "--yes"]);
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.contains("deleted asset datacode (id 20)"), "{text}");

    let v = json_out(&run_release(
        &server,
        &["asset", "delete", "v2.5.0", "datacode", "--yes", "--json"],
    ));
    assert_eq!(v["action"], "delete");
    assert_eq!(v["asset_id"], 20);
    assert_eq!(v["name"], "datacode");
}

// ===========================================================================
// Changelog generator: notes generate
// ===========================================================================

async fn mount_notes_inputs(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/git/ref/tags/v2.4.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tag_ref_json("v2.4.0", COMMIT_A)))
        .mount(server)
        .await;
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
    let mut feat = pr_json(12, "merged", "Add release management");
    feat["merge_commit_sha"] = json!(MERGE_SHA);
    feat["body"] = json!("Closes #42, fixes #7");
    feat["user"] = json!({ "login": "alice", "html_url": "https://github.com/alice" });
    feat["labels"] = json!([{ "name": "enhancement" }]);
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/pulls"))
        .and(query_param("state", "closed"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([feat])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn release_notes_generate_prints_markdown_writes_output_and_json() {
    let server = MockServer::start().await;
    mount_notes_inputs(&server).await;
    let dir = tempfile::tempdir().unwrap();
    let out_file = dir.path().join("CHANGELOG.md");

    let out = run_release_in(
        dir.path(),
        &server,
        &[
            "notes",
            "generate",
            "--from",
            "v2.4.0",
            "--to",
            "v2.5.0",
            "--title",
            "DataCode",
            "--output",
            "CHANGELOG.md",
        ],
    );
    assert_ok(&out);
    let md = stdout(&out);
    assert!(md.starts_with("# DataCode v2.5.0\n"), "md:\n{md}");
    assert!(md.contains("## Features"), "md:\n{md}");
    assert!(
        md.contains("- Add release management (#12) — @alice, @bob"),
        "md:\n{md}"
    );
    assert!(md.contains("## Documentation"), "md:\n{md}");
    assert!(
        md.contains("- docs: document releases — @carol"),
        "md:\n{md}"
    );
    assert!(md.contains("## Contributors"), "md:\n{md}");
    assert!(md.contains("- @alice"), "md:\n{md}");
    let written = std::fs::read_to_string(&out_file).unwrap();
    assert_eq!(written, md);

    let v = json_out(&run_release(
        &server,
        &[
            "notes", "generate", "--from", "v2.4.0", "--to", "v2.5.0", "--title", "DataCode",
            "--json",
        ],
    ));
    assert_eq!(v["from"], "v2.4.0");
    assert_eq!(v["to"], "v2.5.0");
    assert_eq!(v["title"], "DataCode");
    let feat = v["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["pr"] == 12)
        .unwrap();
    assert_eq!(feat["category"], "features");
    assert_eq!(feat["issues"], json!([42, 7]));
    assert_eq!(feat["labels"], json!(["enhancement"]));
    assert_eq!(feat["authors"], json!(["alice", "bob"]));
    assert_eq!(feat["commits"], json!([MERGE_SHA]));
    assert!(v["markdown"]
        .as_str()
        .unwrap()
        .starts_with("# DataCode v2.5.0\n"));
}

#[tokio::test]
async fn release_notes_generate_default_title_and_validation_errors() {
    let server = MockServer::start().await;
    mount_notes_inputs(&server).await;

    let out = run_release(
        &server,
        &["notes", "generate", "--from", "v2.4.0", "--to", "v2.5.0"],
    );
    assert_ok(&out);
    assert!(
        stdout(&out).starts_with("# widgets v2.5.0\n"),
        "{}",
        stdout(&out)
    );

    // Same refs -> Validation -> exit 2, no HTTP.
    let empty = MockServer::start().await;
    let out = run_release(
        &empty,
        &["notes", "generate", "--from", "v2.5.0", "--to", "v2.5.0"],
    );
    assert_exit(&out, 2);
    assert!(empty.received_requests().await.unwrap().is_empty());
}

// ===========================================================================
// Validation: release validate
// ===========================================================================

async fn mount_validation_base(server: &MockServer, release: Option<Value>, checks: Value) {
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
        Mock::given(method("GET"))
            .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(rel))
            .mount(server)
            .await;
    }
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

#[tokio::test]
async fn release_validate_ready_exits_0_and_is_read_only() {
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

    let out = run_release(
        &server,
        &[
            "validate",
            "v2.5.0",
            "--expect-asset",
            "datacode",
            "--require-ci",
            "--require-checks",
        ],
    );
    assert_ok(&out);
    let text = stdout(&out);
    assert!(text.starts_with("Release: v2.5.0\n"), "{text}");
    assert!(text.contains("Validation:"), "{text}");
    assert!(text.contains("[OK]"), "{text}");
    assert!(text.contains("Result: READY"), "{text}");

    let v = json_out(&run_release(
        &server,
        &[
            "validate",
            "v2.5.0",
            "--expect-asset",
            "datacode",
            "--require-ci",
            "--require-checks",
            "--json",
        ],
    ));
    assert_eq!(v["tag"], "v2.5.0");
    assert_eq!(v["ready"], true);
    assert_eq!(v["result"], "READY");

    // Validation never publishes: every request is a GET.
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().all(|r| r.method.as_str() == "GET"),
        "validation must be read-only"
    );
}

#[tokio::test]
async fn release_validate_not_ready_exits_2() {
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

    // Already published -> NOT READY -> exit 2.
    let out = run_release(&server, &["validate", "v2.5.0"]);
    assert_exit(&out, 2);
    let text = stdout(&out);
    assert!(text.contains("Result: NOT READY"), "{text}");
    assert!(text.contains("[FAIL]"), "{text}");
    assert!(text.contains("already published"), "{text}");

    // JSON is still emitted on exit 2.
    let out = run_release(&server, &["validate", "v2.5.0", "--json"]);
    assert_exit(&out, 2);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ready"], false);
    assert_eq!(v["result"], "NOT READY");
}

#[tokio::test]
async fn release_validate_missing_tag_is_not_ready_exit_2() {
    let server = MockServer::start().await;
    let out = run_release(&server, &["validate", "v2.5.0"]);
    assert_exit(&out, 2);
    let text = stdout(&out);
    assert!(text.contains("Release: v2.5.0"), "{text}");
    assert!(text.contains("Result: NOT READY"), "{text}");
    assert!(text.contains("does not exist"), "{text}");
}

// ===========================================================================
// Error mapping and shared options
// ===========================================================================

#[tokio::test]
async fn error_statuses_map_to_expected_exit_codes() {
    // 401 -> Unauthorized -> exit 1.
    let s401 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(err(401, "Bad credentials"))
        .mount(&s401)
        .await;
    let out = run_release(&s401, &["list"]);
    assert_exit(&out, 1);
    assert!(stderr(&out).contains("Bad credentials"), "{}", stderr(&out));

    // 403 -> Unauthorized -> exit 1.
    let s403 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/tags"))
        .respond_with(err(403, "Resource not accessible by integration"))
        .mount(&s403)
        .await;
    let out = run_tag(&s403, &["list"]);
    assert_exit(&out, 1);
    assert!(
        stderr(&out).contains("Resource not accessible"),
        "{}",
        stderr(&out)
    );

    // 404 -> NotFound -> exit 2.
    let s404 = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/widgets/releases/tags/v2.5.0"))
        .respond_with(err(404, "Not Found"))
        .mount(&s404)
        .await;
    let out = run_release(&s404, &["view", "v2.5.0"]);
    assert_exit(&out, 2);

    // 409 -> Conflict -> exit 2.
    let s409 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(err(409, "already_exists"))
        .mount(&s409)
        .await;
    let out = run_release(&s409, &["create", "--tag", "v2.5.0"]);
    assert_exit(&out, 2);
    assert!(stderr(&out).contains("already_exists"), "{}", stderr(&out));

    // 422 -> Validation -> exit 2.
    let s422 = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/repos/acme/widgets/releases"))
        .respond_with(err(422, "Validation Failed: tag_name is invalid"))
        .mount(&s422)
        .await;
    let out = run_release(&s422, &["create", "--tag", "bad tag"]);
    assert_exit(&out, 2);
    assert!(
        stderr(&out).contains("tag_name is invalid"),
        "{}",
        stderr(&out)
    );
}

#[tokio::test]
async fn global_repo_flag_is_used_when_subcommand_repo_is_absent() {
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

    let out = run_rtools(
        &[
            "git",
            "--repo",
            "acme/widgets",
            "release",
            "latest",
            "--json",
        ],
        Some(&server.uri()),
        None,
    );
    let v = json_out(&out);
    assert_eq!(v["repository"], "acme/widgets");
}

#[tokio::test]
async fn release_commands_reject_unsupported_formats() {
    let server = MockServer::start().await;
    for fmt in ["csv", "ndjson"] {
        let out = run_release(&server, &["list", "--format", fmt]);
        assert_exit(&out, 2);
        assert!(
            stderr(&out).contains("not supported"),
            "fmt {fmt}: {}",
            stderr(&out)
        );
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}
