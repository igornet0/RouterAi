//! Shared fixtures for GitHub Issues tests (no real GitHub token required).

#![allow(dead_code)]

use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rtools::github::{GitHubClient, GitHubRepository, IssueService};

/// A deterministic repository used by all GitHub tests.
pub fn test_repo() -> GitHubRepository {
    GitHubRepository {
        owner: "acme".into(),
        name: "widgets".into(),
        html_url: "https://github.com/acme/widgets".into(),
    }
}

/// Build a service pointing at a mock server.
pub fn service(server: &MockServer) -> IssueService {
    let client = GitHubClient::with_base_and_token(server.uri().as_str(), "test-token").unwrap();
    IssueService::new(client)
}

/// Build a bare client pointing at a mock server.
pub fn client(server: &MockServer) -> GitHubClient {
    GitHubClient::with_base_and_token(server.uri().as_str(), "test-token").unwrap()
}

/// Sample GitHub issue JSON.
pub fn issue_json(number: u64, state: &str, title: &str) -> serde_json::Value {
    json!({
        "number": number,
        "title": title,
        "body": "Some **markdown** body\n\n- item 1\n- item 2",
        "state": state,
        "state_reason": null,
        "user": { "login": "alice", "html_url": "https://github.com/alice" },
        "assignees": [ { "login": "bob" } ],
        "labels": [ { "name": "bug", "color": "d73a4a" } ],
        "milestone": null,
        "created_at": "2026-01-02T03:04:05Z",
        "updated_at": "2026-01-03T04:05:06Z",
        "closed_at": if state == "closed" { json!("2026-01-04T00:00:00Z") } else { json!(null) },
        "html_url": format!("https://github.com/acme/widgets/issues/{number}"),
        "comments": 1,
        "pull_request": null
    })
}

pub fn comment_json(id: u64, author: &str, body: &str) -> serde_json::Value {
    json!({
        "id": id,
        "body": body,
        "user": { "login": author },
        "created_at": "2026-01-05T00:00:00Z",
        "updated_at": "2026-01-05T00:00:00Z",
        "html_url": format!("https://github.com/acme/widgets/issues/1#issuecomment-{id}")
    })
}

/// Mount a GET on the issue path for `acme/widgets`.
pub async fn mount_issue_get(server: &MockServer, number: u64, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/acme/widgets/issues/{number}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

// ===========================================================================
// Pull request fixtures (v3)
// ===========================================================================

/// Sample GitHub pull request JSON (`GET /repos/acme/widgets/pulls/{n}`).
///
/// `state` may be `open`, `closed`, `merged` or `draft`; GitHub itself only
/// returns `open|closed` plus the `draft` / `merged_at` flags, so the helper
/// translates accordingly.
pub fn pr_json(number: u64, state: &str, title: &str) -> serde_json::Value {
    let raw_state = match state {
        "closed" | "merged" => "closed",
        _ => "open",
    };
    json!({
        "number": number,
        "title": title,
        "body": "## Summary\n\nChanges for the PR.",
        "state": raw_state,
        "draft": state == "draft",
        "merged": state == "merged",
        "merged_at": if state == "merged" { json!("2026-02-01T12:00:00Z") } else { json!(null) },
        "merge_commit_sha": if state == "merged" { json!("abcdef1234567890abcdef1234567890abcdef12") } else { json!(null) },
        "user": { "login": "alice", "html_url": "https://github.com/alice" },
        "assignees": [ { "login": "bob" } ],
        "assignee": { "login": "bob" },
        "requested_reviewers": [ { "login": "carol" } ],
        "requested_teams": [],
        "labels": [ { "name": "enhancement", "color": "a2eeef" } ],
        "milestone": { "number": 3, "title": "v3.0", "state": "open" },
        "head": {
            "label": "acme:feature/network-monitor",
            "ref": "feature/network-monitor",
            "sha": "1111111111111111111111111111111111111111",
            "user": { "login": "alice" }
        },
        "base": {
            "label": "acme:dev",
            "ref": "dev",
            "sha": "2222222222222222222222222222222222222222",
            "user": { "login": "alice" }
        },
        "comments": 2,
        "additions": 42,
        "deletions": 7,
        "changed_files": 2,
        "commits": 3,
        "mergeable": true,
        "mergeable_state": "clean",
        "html_url": format!("https://github.com/acme/widgets/pull/{number}"),
        "created_at": "2026-01-02T03:04:05Z",
        "updated_at": "2026-01-03T04:05:06Z",
        "closed_at": if raw_state == "closed" { json!("2026-02-01T12:00:00Z") } else { json!(null) }
    })
}

/// Sample `pulls/{n}/files` entry.
#[allow(clippy::useless_format)] // format! inside json! for dynamic URLs
pub fn pr_file_json(filename: &str, status: &str) -> serde_json::Value {
    json!({
        "filename": filename,
        "status": status,
        "additions": 10,
        "deletions": 2,
        "changes": 12,
        "blob_url": format!("https://github.com/acme/widgets/blob/main/{filename}"),
        "raw_url": format!("https://github.com/acme/widgets/raw/main/{filename}"),
        "contents_url": format!("https://api.github.com/repos/acme/widgets/contents/{filename}"),
        "patch": format!("@@ -1,3 +1,4 @@\n line one\n-old line\n+new line\n+added line\n line three\n"),
        "previous_filename": if status == "renamed" { json!("old/name.rs") } else { json!(null) }
    })
}

/// Sample `pulls/{n}/commits` entry.
pub fn pr_commit_json(sha: &str, message: &str) -> serde_json::Value {
    json!({
        "sha": sha,
        "commit": {
            "message": message,
            "author": {
                "name": "Alice Dev",
                "email": "alice@example.com",
                "date": "2026-01-02T03:04:05Z"
            },
            "committer": {
                "name": "GitHub",
                "email": "noreply@github.com",
                "date": "2026-01-02T03:04:05Z"
            }
        },
        "author": { "login": "alice" },
        "committer": { "login": "web-flow" },
        "parents": [ { "sha": "0000000000000000000000000000000000000000" } ]
    })
}

/// Sample `pulls/{n}/reviews` entry.
pub fn pr_review_json(id: u64, author: &str, state: &str, body: &str) -> serde_json::Value {
    json!({
        "id": id,
        "user": { "login": author },
        "body": body,
        "state": state,
        "submitted_at": "2026-01-05T00:00:00Z",
        "html_url": format!("https://github.com/acme/widgets/pull/42#pullrequestreview-{id}"),
        "commit_id": "1111111111111111111111111111111111111111"
    })
}

/// Sample `pulls/{n}/comments` (inline review comment) entry.
pub fn pr_review_comment_json(
    id: u64,
    review_id: u64,
    path: &str,
    line: u64,
    body: &str,
) -> serde_json::Value {
    json!({
        "id": id,
        "pull_request_review_id": review_id,
        "path": path,
        "line": line,
        "original_line": line,
        "side": "RIGHT",
        "body": body,
        "user": { "login": "carol" },
        "created_at": "2026-01-05T00:00:00Z",
        "html_url": format!("https://github.com/acme/widgets/pull/42#discussion_r{id}")
    })
}

/// Sample `commits/{sha}/check-runs` entry.
pub fn check_run_json(
    id: u64,
    name: &str,
    status: &str,
    conclusion: Option<&str>,
) -> serde_json::Value {
    json!({
        "id": id,
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "started_at": "2026-01-02T03:04:05Z",
        "completed_at": if status == "completed" { json!("2026-01-02T03:05:05Z") } else { json!(null) },
        "html_url": format!("https://github.com/acme/widgets/runs/{id}"),
        "details_url": format!("https://github.com/acme/widgets/actions/runs/{id}"),
        "app": { "slug": "github-actions", "name": "GitHub Actions" }
    })
}

/// Sample `commits/{sha}/status` git status entry.
pub fn status_json(context: &str, state: &str) -> serde_json::Value {
    json!({
        "context": context,
        "state": state,
        "description": "Build and test",
        "target_url": format!("https://ci.example.com/{context}"),
        "created_at": "2026-01-02T03:04:05Z",
        "updated_at": "2026-01-02T03:06:05Z"
    })
}

// ===========================================================================
// GitHub Actions fixtures (v4)
// ===========================================================================

/// Base64-encode `text` for the contents API (`content` field).
pub fn base64_text(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Sample `GET /repos/acme/widgets/contents/{path}` response wrapping YAML.
pub fn contents_json(yaml: &str) -> serde_json::Value {
    json!({
        "name": "ci.yml",
        "path": ".github/workflows/ci.yml",
        "encoding": "base64",
        "content": base64_text(yaml),
        "size": yaml.len(),
        "type": "file"
    })
}

/// Sample workflow (`GET /actions/workflows` and `/actions/workflows/{id}`).
pub fn workflow_json(id: u64, name: &str, path: &str, state: &str) -> serde_json::Value {
    json!({
        "id": id,
        "node_id": format!("W_{id}"),
        "name": name,
        "path": path,
        "state": state,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-02T00:00:00Z",
        "url": format!("https://api.github.com/repos/acme/widgets/actions/workflows/{id}"),
        "html_url": format!("https://github.com/acme/widgets/blob/main/{path}"),
        "badge_url": format!("https://github.com/acme/widgets/workflows/{name}/badge.svg")
    })
}

/// Sample workflow run (`GET /actions/runs`, `/actions/runs/{id}`,
/// `/actions/workflows/{id}/runs`).
///
/// `status` is the raw GitHub status (`completed`, `in_progress`, `queued`, ...)
/// and `conclusion` is `None` for unfinished runs.
#[allow(clippy::too_many_arguments)]
pub fn run_json(
    id: u64,
    workflow_id: u64,
    workflow_name: &str,
    status: &str,
    conclusion: Option<&str>,
    branch: &str,
    event: &str,
    created_at: &str,
) -> serde_json::Value {
    json!({
        "id": id,
        "name": workflow_name,
        "head_branch": branch,
        "head_sha": "1111111111111111111111111111111111111111",
        "path": ".github/workflows/ci.yml",
        "display_title": format!("CI run #{id}"),
        "run_number": id,
        "run_attempt": 1,
        "event": event,
        "status": status,
        "conclusion": conclusion,
        "workflow_id": workflow_id,
        "url": format!("https://api.github.com/repos/acme/widgets/actions/runs/{id}"),
        "html_url": format!("https://github.com/acme/widgets/actions/runs/{id}"),
        "jobs_url": format!("https://api.github.com/repos/acme/widgets/actions/runs/{id}/jobs"),
        "logs_url": format!("https://api.github.com/repos/acme/widgets/actions/runs/{id}/logs"),
        "rerun_url": format!("https://api.github.com/repos/acme/widgets/actions/runs/{id}/rerun"),
        "cancel_url": format!("https://api.github.com/repos/acme/widgets/actions/runs/{id}/cancel"),
        "actor": { "login": "alice" },
        "triggering_actor": { "login": "alice" },
        "pull_requests": [],
        "created_at": created_at,
        "updated_at": created_at,
        "run_started_at": created_at,
        "started_at": created_at,
        "completed_at": if status == "completed" { json!(created_at) } else { json!(null) },
        "head_commit": {
            "id": "1111111111111111111111111111111111111111",
            "message": "Fix the thing",
            "author": { "name": "Alice", "email": "alice@example.com" }
        }
    })
}

/// Sample step of a job (`jobs[].steps[]`).
pub fn step_json(
    number: u64,
    name: &str,
    status: &str,
    conclusion: Option<&str>,
    started_at: &str,
    completed_at: Option<&str>,
) -> serde_json::Value {
    json!({
        "number": number,
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "started_at": started_at,
        "completed_at": completed_at
    })
}

/// Sample job (`GET /actions/runs/{id}/jobs`, `GET /actions/jobs/{id}`).
pub fn job_json(
    id: u64,
    run_id: u64,
    name: &str,
    status: &str,
    conclusion: Option<&str>,
    runner: &str,
    steps: Vec<serde_json::Value>,
) -> serde_json::Value {
    json!({
        "id": id,
        "run_id": run_id,
        "run_attempt": 1,
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "started_at": "2026-03-01T10:00:00Z",
        "completed_at": if status == "completed" { json!("2026-03-01T10:05:00Z") } else { json!(null) },
        "runner_name": runner,
        "runner_group_name": "Default",
        "labels": ["ubuntu-latest"],
        "html_url": format!("https://github.com/acme/widgets/actions/runs/{run_id}/job/{id}"),
        "steps": steps
    })
}

/// Sample secret (`GET /actions/secrets`). GitHub never returns values.
pub fn secret_json(name: &str) -> serde_json::Value {
    json!({
        "name": name,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-02-01T00:00:00Z"
    })
}

/// Sample variable (`GET /actions/variables`, `GET /actions/variables/{name}`).
pub fn variable_json(name: &str, value: &str) -> serde_json::Value {
    json!({
        "name": name,
        "value": value,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-02-01T00:00:00Z"
    })
}

/// Sample repository public key (`GET /actions/secrets/public-key`).
///
/// The key is the valid X25519 base point (all-zero low byte, 9 at index 0 →
/// `u = 9`), which `seal_secret` accepts like any 32-byte key.
pub fn public_key_json() -> serde_json::Value {
    json!({
        "key_id": "key-123",
        "key": "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
    })
}

// ---------------------------------------------------------------------------
// Tags / releases (v5)
// ---------------------------------------------------------------------------

/// A lightweight tag ref (`GET /git/ref/tags/<name>`).
pub fn tag_ref_json(name: &str, commit_sha: &str) -> serde_json::Value {
    json!({
        "ref": format!("refs/tags/{name}"),
        "url": format!("https://api.github.com/repos/acme/widgets/git/refs/tags/{name}"),
        "object": { "type": "commit", "sha": commit_sha, "url": null }
    })
}

/// A ref that points to an annotated tag object (`POST /git/refs`).
pub fn annotated_tag_ref_json(name: &str, tag_sha: &str) -> serde_json::Value {
    json!({
        "ref": format!("refs/tags/{name}"),
        "url": format!("https://api.github.com/repos/acme/widgets/git/refs/tags/{name}"),
        "object": { "type": "tag", "sha": tag_sha, "url": null }
    })
}

/// A git tag object (`GET /git/tags/<sha>`).
pub fn tag_object_json(
    name: &str,
    tag_sha: &str,
    commit_sha: &str,
    message: &str,
) -> serde_json::Value {
    json!({
        "sha": tag_sha,
        "tag": name,
        "message": message,
        "tagger": { "name": "Alice", "email": "alice@example.com", "date": "2026-05-01T10:00:00Z" },
        "object": { "type": "commit", "sha": commit_sha, "url": null }
    })
}

/// A git commit object (`GET /git/commits/<sha>`).
pub fn commit_json(sha: &str, message: &str) -> serde_json::Value {
    json!({
        "sha": sha,
        "message": message,
        "author": { "name": "Bob", "email": "bob@example.com", "date": "2026-04-30T09:00:00Z" },
        "committer": { "name": "Bob", "email": "bob@example.com", "date": "2026-04-30T09:00:00Z" },
        "html_url": format!("https://github.com/acme/widgets/commit/{sha}")
    })
}

/// A release asset (`GET /releases/{id}/assets`, upload response).
pub fn release_asset_json(
    id: u64,
    name: &str,
    size: u64,
    digest: Option<&str>,
) -> serde_json::Value {
    let mut v = json!({
        "id": id,
        "name": name,
        "label": null,
        "content_type": "application/octet-stream",
        "size": size,
        "download_count": 3,
        "state": "uploaded",
        "browser_download_url": format!("https://github.com/acme/widgets/releases/download/v2.5.0/{name}"),
        "url": format!("https://api.github.com/repos/acme/widgets/releases/assets/{id}"),
        "created_at": "2026-05-02T10:00:00Z",
        "updated_at": "2026-05-02T10:00:00Z"
    });
    if let Some(d) = digest {
        v["digest"] = json!(d);
    }
    v
}

/// A release (`GET /releases/tags/<tag>`, `POST /releases`, `PATCH /releases/{id}`).
pub fn release_json(
    id: u64,
    tag: &str,
    title: &str,
    draft: bool,
    prerelease: bool,
) -> serde_json::Value {
    json!({
        "id": id,
        "tag_name": tag,
        "target_commitish": "main",
        "name": title,
        "body": "## Changes\n- stuff",
        "draft": draft,
        "prerelease": prerelease,
        "html_url": format!("https://github.com/acme/widgets/releases/tag/{tag}"),
        "url": format!("https://api.github.com/repos/acme/widgets/releases/{id}"),
        "upload_url": "https://uploads.github.com/repos/acme/widgets/releases/{id}/assets{?name,label}",
        "assets_url": format!("https://api.github.com/repos/acme/widgets/releases/{id}/assets"),
        "assets": [],
        "created_at": "2026-05-01T10:00:00Z",
        "published_at": if draft { serde_json::Value::Null } else { json!("2026-05-01T11:00:00Z") },
        "author": { "login": "alice", "html_url": "https://github.com/alice" }
    })
}
