//! Extensions API integration tests: catalog search/details (wiremock
//! upstreams), skill install/remove from skills.sh sources, runtime MCP
//! server management (`mcp.json` 0600 persistence, token redaction, runtime
//! connect) and startup reload of stored servers.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::tests::{assert_envelope, Harness, TOKEN};

const SKILL_MD: &str = "---\nname: PDF Tools\ndescription: Work with PDF files\nlicense: MIT\nwhen_to_use: When a task involves PDF documents\n---\n# PDF Tools\n\nUse the PDF instructions carefully.\n";

async fn skill_source_mock(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/acme/skills/main/skills/pdf/SKILL.md"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(SKILL_MD)
                .insert_header("content-type", "text/plain"),
        )
        .mount(server)
        .await;
}

async fn catalog_mock(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/api/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "skills": [{
                "id": "acme/skills/pdf",
                "source": "acme/skills",
                "skillId": "pdf",
                "name": "pdf",
                "installs": 1234
            }]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v0/servers"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "servers": [{
                "server": {
                    "name": "io.github.acme/crm",
                    "description": "CRM tools",
                    "version": "1.2.0",
                    "websiteUrl": "https://acme.example.com",
                    "remotes": [{
                        "type": "streamable-http",
                        "url": "https://mcp.example.com/mcp",
                        "headers": [{ "name": "x-api-key", "isRequired": true, "isSecret": true, "description": "API key" }]
                    }],
                    "packages": [{
                        "registryType": "npm",
                        "identifier": "@acme/crm-mcp",
                        "version": "1.2.0",
                        "runtimeHint": "npx",
                        "transport": { "type": "stdio" },
                        "environmentVariables": [{ "name": "ACME_TOKEN", "isSecret": true, "isRequired": true }]
                    }]
                }
            }],
            "metadata": { "count": 1 }
        })))
        .mount(server)
        .await;
}

async fn mount_mcp_endpoint(server: &MockServer, calls: Arc<AtomicUsize>) {
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(move |req: &Request| {
            let body: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(_) => return ResponseTemplate::new(400),
            };
            let id = body["id"].clone();
            match body["method"].as_str().unwrap_or_default() {
                "initialize" => ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "fake-crm", "version": "1.0.0" }
                    }
                })),
                "notifications/initialized" => ResponseTemplate::new(202),
                "tools/list" => ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "lookup_contact",
                            "description": "Look up a contact",
                            "inputSchema": { "type": "object", "properties": {} }
                        }]
                    }
                })),
                "tools/call" => {
                    calls.fetch_add(1, Ordering::SeqCst);
                    ResponseTemplate::new(200).set_body_json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "ok" }] }
                    }))
                }
                _ => ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "not found" }
                })),
            }
        })
        .mount(server)
        .await;
}

// ---------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------

#[tokio::test]
async fn catalog_search_and_details_for_skills_and_mcp() {
    let upstream = MockServer::start().await;
    catalog_mock(&upstream).await;
    let mut harness = Harness::new();
    harness.catalog_overrides = vec![
        ("skills.sh".to_string(), upstream.uri()),
        (
            "registry.modelcontextprotocol.io".to_string(),
            upstream.uri(),
        ),
    ];
    let app = harness.build().await;

    // Skill search.
    let (status, body) = app
        .auth(
            Method::GET,
            "/api/v1/extensions/catalog?kind=skill&q=pdf",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["kind"], "skill");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{body}");
    assert_eq!(entries[0]["id"], "acme/skills/pdf");
    assert_eq!(entries[0]["kind"], "skill");
    assert_eq!(entries[0]["source"], "skills.sh");
    assert_eq!(entries[0]["installable"], true);
    assert_eq!(entries[0]["install_spec"]["source"], "acme/skills");
    assert_eq!(entries[0]["install_spec"]["skillId"], "pdf");
    assert_eq!(body["providers"][0]["id"], "skills.sh");
    assert!(body["providers"][0].get("error").is_none(), "{body}");

    // MCP search.
    let (status, body) = app
        .auth(
            Method::GET,
            "/api/v1/extensions/catalog?kind=mcp&q=crm",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{body}");
    assert_eq!(entries[0]["id"], "registry:io.github.acme/crm");
    assert_eq!(entries[0]["kind"], "mcp");
    assert_eq!(entries[0]["source"], "mcp-registry");
    assert_eq!(entries[0]["installable"], true);
    assert_eq!(entries[0]["required_env"][0]["name"], "x-api-key");
    assert_eq!(entries[0]["required_env"][0]["is_secret"], true);

    // Detail routes use a wildcard: ids contain `/`.
    let (status, detail) = app
        .auth(
            Method::GET,
            "/api/v1/extensions/catalog/mcp/registry:io.github.acme/crm",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["id"], "registry:io.github.acme/crm");
    assert_eq!(detail["remotes"][0]["url"], "https://mcp.example.com/mcp");
    assert_eq!(detail["remotes"][0]["type"], "streamable-http");
    assert_eq!(detail["packages"][0]["identifier"], "@acme/crm-mcp");
    assert!(!detail["notes"].as_array().unwrap().is_empty());

    // Built-in LSP catalog works without network.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/extensions/catalog?kind=lsp", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body["entries"].as_array().unwrap().is_empty());

    // Unknown kind → 400; unknown entry → 404.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/extensions/catalog?kind=nope", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = app
        .auth(
            Method::GET,
            "/api/v1/extensions/catalog/mcp/registry:io.github.missing/none",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

// ---------------------------------------------------------------------------
// Skills install / remove
// ---------------------------------------------------------------------------

#[tokio::test]
async fn skill_install_writes_files_registers_and_delete_removes() {
    let raw = MockServer::start().await;
    skill_source_mock(&raw).await;
    let mut harness = Harness::new();
    harness.catalog_overrides = vec![("raw.githubusercontent.com".to_string(), raw.uri())];
    let app = harness.build().await;

    // Bad source → 400.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/skills/install",
            Some(json!({ "source": "../etc/passwd" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Not found upstream → 404.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/skills/install",
            Some(json!({ "source": "acme/skills/missing" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Install.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/skills/install",
            Some(json!({ "source": "acme/skills/pdf" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["skill"]["manifest"]["id"], "pdf");
    assert_eq!(body["skill"]["manifest"]["name"], "PDF Tools");
    assert_eq!(body["skill"]["manifest"]["version"], "1.0.0");
    assert_eq!(
        body["skill"]["manifest"]["instructions_file"],
        "instructions.md"
    );
    assert_eq!(
        body["skill"]["manifest"]["description"],
        "Work with PDF files"
    );
    assert_eq!(
        body["skill"]["manifest"]["when_to_use"],
        json!(["When a task involves PDF documents"])
    );
    assert_eq!(body["source"], "acme/skills/pdf");

    let dir = app.dir.join("data").join("skills").join("pdf");
    assert!(dir.join("skill.toml").is_file());
    let instructions = std::fs::read_to_string(dir.join("instructions.md")).unwrap();
    assert!(instructions.contains("Use the PDF instructions carefully."));
    assert!(!instructions.contains("---"));

    // Registered in the live runtime and listed over HTTP.
    assert!(app.runtime.skills().get("pdf").await.is_some());
    let (status, skills) = app.auth(Method::GET, "/api/v1/skills", None).await;
    assert_eq!(status, StatusCode::OK, "{skills}");
    let list = skills["skills"].as_array().unwrap();
    let pdf = list
        .iter()
        .find(|s| s["manifest"]["id"] == "pdf")
        .expect("pdf listed");
    assert_eq!(pdf["manifest"]["name"], "PDF Tools");

    // Duplicate install → 409.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/skills/install",
            Some(json!({ "source": "acme/skills/pdf" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_envelope(&body, "CONFLICT");

    // Disable/enable still works on the installed skill.
    let (status, body) = app
        .auth(Method::POST, "/api/v1/skills/pdf/disable", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);

    // Delete removes both registry entry and directory.
    let (status, body) = app.auth(Method::DELETE, "/api/v1/skills/pdf", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["removed"], "pdf");
    assert!(app.runtime.skills().get("pdf").await.is_none());
    assert!(!dir.exists(), "skill directory removed");

    // Deleting again → 404.
    let (status, body) = app.auth(Method::DELETE, "/api/v1/skills/pdf", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "SKILL_NOT_FOUND");
}

#[tokio::test]
async fn skill_install_locates_nested_skill_md_via_github_tree() {
    // skills.sh sources keep skills in arbitrary subdirectories
    // (`skills/<name>/SKILL.md`, `skills/engineering/<name>/SKILL.md`): the
    // canonical path 404s and the backend resolves the unique match via the
    // GitHub git-trees API.
    let raw = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/acme/nested/main/skills/engineering/code-review/SKILL.md",
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(SKILL_MD)
                .insert_header("content-type", "text/plain"),
        )
        .mount(&raw)
        .await;
    let github = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/nested/git/trees/main"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "truncated": false,
            "tree": [
                {"path": "README.md", "type": "blob"},
                {"path": "skills/engineering/code-review/SKILL.md", "type": "blob"},
                {"path": "skills/engineering/code-review/agents/reviewer.md", "type": "blob"}
            ]
        })))
        .mount(&github)
        .await;
    let mut harness = Harness::new();
    harness.catalog_overrides = vec![
        ("raw.githubusercontent.com".to_string(), raw.uri()),
        ("api.github.com".to_string(), github.uri()),
    ];
    let app = harness.build().await;

    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/skills/install",
            Some(json!({ "source": "acme/nested/code-review" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["skill"]["manifest"]["id"], "code-review");
    assert!(app.dir.join("data/skills/code-review/skill.toml").is_file());

    // A repository where the skill directory is absent still → 404.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/skills/install",
            Some(json!({ "source": "acme/nested/unknown-skill" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");
}

// ---------------------------------------------------------------------------
// MCP runtime servers
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mcp_servers_put_persists_redacts_and_connects_at_runtime() {
    let mcp_server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    mount_mcp_endpoint(&mcp_server, Arc::clone(&calls)).await;

    let mut harness = Harness::new();
    harness.mcp_connect = false;
    harness.mcp_servers = vec![routerai_mcp::McpServerConfig::new(
        "env1",
        "https://env.example.com/mcp",
    )];
    let app = harness.build().await;
    let endpoint = format!("{}/mcp", mcp_server.uri());
    app.runtime
        .mcp()
        .unwrap()
        .set_test_endpoint("crm", endpoint)
        .await;

    // Initial list: operator env server only (read-only).
    let (status, body) = app.auth(Method::GET, "/api/v1/mcp/servers", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["servers"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["servers"][0]["id"], "env1");
    assert!(body["servers"][0].get("source").is_none());

    // Validation errors: operator env servers are not editable; a loopback
    // URL is rejected.
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [{
                "id": "env1", "url": "https://env.example.com/mcp"
            }] })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [{
                "id": "local", "url": "http://127.0.0.1:9/mcp"
            }] })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [{
                "id": "crm",
                "url": "https://mcp.example.com/mcp",
                "headers": { "Authorization": "Bearer x" }
            }] })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Add a catalog server with token + header: connected at runtime.
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [{
                "id": "crm",
                "url": "https://mcp.example.com/mcp",
                "token": "very-secret-token",
                "headers": { "x-tenant": "acme" },
                "source": "registry:io.github.acme/crm"
            }] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = serde_json::to_string(&body).unwrap();
    assert!(!raw.contains("very-secret-token"), "token leaked: {raw}");
    assert!(!raw.contains("\"acme\""), "header value leaked: {raw}");
    let servers = body["servers"].as_array().unwrap();
    assert_eq!(servers.len(), 1, "stored only in PUT response: {body}");
    assert_eq!(servers[0]["id"], "crm");
    assert_eq!(servers[0]["has_token"], true);
    assert!(servers[0].get("token").is_none());
    assert_eq!(servers[0]["headers"], json!(["x-tenant"]));
    assert_eq!(servers[0]["source"], "catalog:registry:io.github.acme/crm");
    let (_, listed) = app.auth(Method::GET, "/api/v1/mcp/servers", None).await;
    assert_eq!(
        listed["servers"].as_array().unwrap().len(),
        2,
        "env + stored: {listed}"
    );
    assert_eq!(listed["servers"][0]["id"], "env1");
    assert_eq!(listed["servers"][1]["id"], "crm");
    let statuses = body["statuses"].as_array().unwrap();
    let crm_status = statuses.iter().find(|s| s["server"] == "crm").unwrap();
    assert_eq!(crm_status["connected"], true, "{body}");
    assert_eq!(crm_status["tools"], json!(["mcp.crm.lookup_contact"]));
    // The PUT response only reports the stored servers; the operator env
    // server is not connected (its public URL cannot be reached here).

    // Persisted with mode 0600 and the token stored server-side only.
    let config_path = app.dir.join("data").join("mcp.json");
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert_eq!(on_disk["servers"][0]["id"], "crm");
    assert_eq!(on_disk["servers"][0]["token"], "very-secret-token");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&config_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "mcp.json must be 0600");
    }

    // Update with token omitted keeps the stored secret; `enabled: false` drops
    // the connection.
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [{
                "id": "crm",
                "url": "https://mcp.example.com/mcp",
                "enabled": false
            }] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = serde_json::to_string(&body).unwrap();
    assert!(!raw.contains("very-secret-token"));
    assert_eq!(body["servers"][0]["has_token"], true, "{body}");
    assert_eq!(body["servers"][0]["enabled"], false);
    let crm_status = body["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["server"] == "crm")
        .unwrap();
    assert_eq!(crm_status["connected"], false);
    assert_eq!(crm_status["error"], "disabled");
    assert!(app
        .runtime
        .tools()
        .list()
        .await
        .iter()
        .all(|t| t.id != "mcp.crm.lookup_contact"));

    // GET returns the same redacted view.
    let (status, body) = app.auth(Method::GET, "/api/v1/mcp/servers", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = serde_json::to_string(&body).unwrap();
    assert!(!raw.contains("very-secret-token"));
    assert_eq!(body["servers"][1]["has_token"], true);

    // /api/v1/settings reflects the runtime-editable servers too.
    let (status, settings) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    let ids: Vec<&str> = settings["mcp_servers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["env1", "crm"]);

    // Test endpoint reconnects the server and returns its status.
    let (status, body) = app
        .auth(Method::POST, "/api/v1/mcp/servers/crm/test", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"]["connected"], false);
    assert_eq!(body["status"]["error"], "disabled");
    let (status, body) = app
        .auth(Method::POST, "/api/v1/mcp/servers/nope/test", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Re-enable and clear token with `null`; the server reconnects (the mock
    // endpoint does not require the bearer token).
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [{
                "id": "crm",
                "url": "https://mcp.example.com/mcp",
                "token": null,
                "enabled": true
            }] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["servers"][0]["has_token"], false, "{body}");
    assert_eq!(
        body["statuses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["server"] == "crm")
            .unwrap()["connected"],
        true,
        "{body}"
    );
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
    assert!(on_disk["servers"][0]["token"].is_null());

    // Remove the stored server; the env server stays.
    let (status, body) = app
        .auth(
            Method::PUT,
            "/api/v1/mcp/servers",
            Some(json!({ "servers": [] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["servers"].as_array().unwrap().is_empty(), "{body}");
    let (_, listed) = app.auth(Method::GET, "/api/v1/mcp/servers", None).await;
    assert_eq!(listed["servers"].as_array().unwrap().len(), 1);
    assert_eq!(listed["servers"][0]["id"], "env1");
    assert!(app
        .runtime
        .tools()
        .list()
        .await
        .iter()
        .all(|t| t.id != "mcp.crm.lookup_contact"));
}

#[tokio::test]
async fn stored_mcp_servers_connect_at_startup_and_survive_restart() {
    let mcp_server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    mount_mcp_endpoint(&mcp_server, Arc::clone(&calls)).await;

    let mut harness = Harness::new();
    harness.mcp_test_endpoint = Some(mcp_server.uri());
    harness.stored_mcp_servers =
        vec![
            routerai_mcp::McpServerConfig::new("crm", "https://mcp.example.com/mcp")
                .with_token("stored-secret")
                .with_source("catalog:registry:io.github.acme/crm"),
        ];
    let app = harness.build().await;

    let statuses = app.runtime.mcp_statuses().await;
    let crm = statuses
        .iter()
        .find(|s| s.server == "crm")
        .expect("crm status");
    assert!(crm.connected, "{statuses:?}");
    assert_eq!(crm.tools, vec!["mcp.crm.lookup_contact".to_string()]);
    let (status, body) = app.auth(Method::GET, "/api/v1/mcp/servers", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["servers"][0]["id"], "crm");
    assert_eq!(body["servers"][0]["has_token"], true);
    assert_eq!(
        body["servers"][0]["source"],
        "catalog:registry:io.github.acme/crm"
    );
    let raw = serde_json::to_string(&body).unwrap();
    assert!(!raw.contains("stored-secret"));
}

// ---------------------------------------------------------------------------
// Auth still applies to the new endpoints
// ---------------------------------------------------------------------------

#[tokio::test]
async fn extensions_endpoints_require_auth_when_enabled() {
    let mut harness = Harness::new();
    harness.auth_enabled = true;
    harness.token = Some(TOKEN.to_string());
    let app = harness.build().await;
    for (method, uri) in [
        (Method::GET, "/api/v1/extensions/catalog?kind=lsp"),
        (Method::GET, "/api/v1/mcp/servers"),
        (Method::PUT, "/api/v1/mcp/servers"),
        (Method::POST, "/api/v1/skills/install"),
        (Method::DELETE, "/api/v1/skills/x"),
    ] {
        let (status, _, body) = app.request(method.clone(), uri, Some(json!({})), &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {uri}: {body}");
    }
}
