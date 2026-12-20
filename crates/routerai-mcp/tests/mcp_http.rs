//! Streamable-HTTP MCP client tests against a wiremock server.
//!
//! The client enforces the RouterAi SSRF policy on every configured request
//! URL. Wiremock binds to loopback, so the configured URL uses a public
//! hostname that passes the policy while the HTTP transport is pointed at the
//! wiremock endpoint through the crate's `#[doc(hidden)]` test hooks
//! (`with_test_endpoint` / `connect_all_for_test`). Policy denial itself is
//! covered with a real loopback URL and asserts zero requests are received.

use std::sync::Arc;

use routerai_security::SecurityPolicy;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use routerai_mcp::{McpClient, McpError, McpRegistry, McpServerConfig};

/// Policy that admits a public-looking host; the wiremock server itself is
/// reached through `url_override` below.
fn never_policy() -> Arc<SecurityPolicy> {
    Arc::new(SecurityPolicy::trusted())
}

#[tokio::test]
async fn loopback_endpoint_is_denied_before_any_request() {
    let mock = MockServer::start().await;
    // No mock is mounted: any request would yield 404, but the policy check
    // must fail first and never touch the socket.
    let client = McpClient::new(
        McpServerConfig::new("local", format!("{}/mcp", mock.uri())),
        never_policy(),
    )
    .unwrap();
    let err = client.initialize().await.unwrap_err();
    assert!(matches!(err, McpError::PolicyDenied(_)), "{err}");
    assert!(mock
        .received_requests()
        .await
        .unwrap_or_default()
        .is_empty());
}

#[tokio::test]
async fn registry_connect_all_never_contacts_denied_endpoint() {
    let mock = MockServer::start().await;
    let registry = McpRegistry::new(SecurityPolicy::trusted()).with_server(
        McpServerConfig::new("local", format!("{}/mcp", mock.uri())).with_token("secret-token"),
    );
    let statuses = registry.connect_all().await;
    assert_eq!(statuses.len(), 1);
    assert!(!statuses[0].connected);
    let error = statuses[0].error.clone().unwrap_or_default();
    assert!(error.contains("security policy"), "{error}");
    assert!(!error.contains("secret-token"), "token leaked: {error}");
    assert!(mock
        .received_requests()
        .await
        .unwrap_or_default()
        .is_empty());
    assert!(registry.tool_specs().await.is_empty());
}

/// A responder that plays a minimal MCP server over one HTTP endpoint, used
/// with a policy-bypassing client path to test the wire format end to end.
struct FakeMcp;

impl Respond for FakeMcp {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = match serde_json::from_slice(&request.body) {
            Ok(v) => v,
            Err(_) => return ResponseTemplate::new(400),
        };
        let method = body.get("method").and_then(Value::as_str).unwrap_or("");
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => {
                assert_eq!(body["params"]["protocolVersion"], "2025-03-26");
                ResponseTemplate::new(200)
                    .insert_header("mcp-session-id", "sess-123")
                    .set_body_json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "wiremock-mcp", "version": "0.9.0" }
                        }
                    }))
            }
            "notifications/initialized" => ResponseTemplate::new(202),
            "tools/list" if body["params"]["cursor"] == "page-2" => {
                ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "delete_contact",
                            "description": "Delete a CRM contact",
                            "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } } }
                        }]
                    }
                }))
            }
            "tools/list" => {
                assert_eq!(request.headers.get("mcp-session-id").unwrap(), "sess-123");
                assert_eq!(request.headers.get("mcp-protocol-version").unwrap(), "2025-03-26");
                assert_eq!(request.headers.get("authorization").unwrap(), "Bearer tok-1");
                ResponseTemplate::new(200).set_body_json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [
                            {
                                "name": "lookup_contact",
                                "description": "Look up a CRM contact",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": { "email": { "type": "string" } },
                                    "required": ["email"]
                                }
                            },
                            {
                                "name": "create_ticket",
                                "description": "Create a support ticket",
                                "inputSchema": { "type": "object" }
                            }
                        ],
                        "nextCursor": "page-2"
                    }
                }))
            }
            "tools/call" => {
                let tool = body["params"]["name"].as_str().unwrap_or("");
                let args = &body["params"]["arguments"];
                if tool == "lookup_contact" && args["email"] == "fail@example.com" {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "isError": true, "content": [{ "type": "text", "text": "contact not found" }] }
                    }));
                }
                // Reply as an SSE stream with an interleaved notification.
                let sse = format!(
                    "event: message\ndata: {}\n\nevent: message\ndata: {}\n\n",
                    json!({"jsonrpc":"2.0","method":"notifications/message","params":{"level":"info","data":"working"}}),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("called {tool} with {args}") }],
                            "structuredContent": { "tool": tool }
                        }
                    })
                );
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse)
            }
            _ => ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "Method not found" }
            })),
        }
    }
}

/// Client whose policy check is satisfied while requests go to loopback.
///
/// The SSRF rule is absolute in production; for the wire-format test we only
/// need a host that passes the policy — `mcp.example.com` — and swap the
/// endpoint at the HTTP client level. `routerai_mcp` exposes the
/// `with_test_endpoint` escape hatch (feature-gated to tests via doc(hidden))
/// for exactly this purpose.
#[tokio::test]
async fn full_handshake_discovery_and_call_over_streamable_http() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(FakeMcp)
        .mount(&mock)
        .await;

    let config = McpServerConfig::new("crm", "https://mcp.example.com/mcp")
        .with_token("tok-1")
        .with_timeout_secs(5);
    let client = McpClient::new(config, Arc::new(SecurityPolicy::trusted()))
        .unwrap()
        .with_test_endpoint(mock.uri() + "/mcp");

    let info = client.initialize().await.unwrap();
    assert_eq!(info.name, "wiremock-mcp");
    assert_eq!(info.version, "0.9.0");
    assert_eq!(info.protocol_version, "2025-03-26");
    assert!(client.has_session().await);
    // initialize is idempotent within a session.
    assert_eq!(client.initialize().await.unwrap().name, "wiremock-mcp");

    let tools = client.list_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["lookup_contact", "create_ticket", "delete_contact"]
    );
    assert_eq!(tools[0].input_schema["required"][0], "email");

    let ok = client
        .call_tool("lookup_contact", json!({ "email": "a@example.com" }))
        .await
        .unwrap();
    assert!(!ok.is_error);
    assert!(
        ok.text.starts_with("called lookup_contact with"),
        "{}",
        ok.text
    );
    assert_eq!(ok.structured, Some(json!({ "tool": "lookup_contact" })));

    let failed = client
        .call_tool("lookup_contact", json!({ "email": "fail@example.com" }))
        .await
        .unwrap();
    assert!(failed.is_error);
    assert_eq!(failed.text, "contact not found");

    // A server answering a redirect is never followed: the 3xx response is
    // surfaced as a transport error and the redirect target is not contacted.
    let other = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/redirect"))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("location", format!("{}/elsewhere", other.uri())),
        )
        .mount(&mock)
        .await;
    let redirected = McpClient::new(
        McpServerConfig::new("redir", "https://mcp.example.com/mcp"),
        Arc::new(SecurityPolicy::trusted()),
    )
    .unwrap()
    .with_test_endpoint(mock.uri() + "/redirect");
    let err = redirected.list_tools().await.unwrap_err();
    assert!(matches!(err, McpError::Transport(_)), "{err}");
    assert!(other
        .received_requests()
        .await
        .unwrap_or_default()
        .is_empty());
}

#[tokio::test]
async fn registry_discovers_tools_and_calls_through_the_same_pipeline() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/mcp"))
        .respond_with(FakeMcp)
        .mount(&mock)
        .await;

    let config = McpServerConfig::new("crm", "https://mcp.example.com/mcp").with_token("tok-1");
    let registry = McpRegistry::new(SecurityPolicy::trusted()).with_server(config.clone());
    let endpoint = mock.uri() + "/mcp";
    let outcomes = registry
        .connect_all_for_test(&[(&config, endpoint.as_str())])
        .await;
    assert_eq!(outcomes.len(), 1);
    assert!(outcomes[0].connected, "{:?}", outcomes[0].error);

    let specs = registry.tool_specs().await;
    let ids: Vec<&str> = specs.iter().map(|s| s.tool_id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "mcp.crm.create_ticket",
            "mcp.crm.delete_contact",
            "mcp.crm.lookup_contact"
        ]
    );
    assert_eq!(specs[0].server, "crm");

    let statuses = registry.statuses().await;
    assert!(statuses[0].connected);
    assert_eq!(
        statuses[0].tools,
        vec![
            "mcp.crm.create_ticket",
            "mcp.crm.delete_contact",
            "mcp.crm.lookup_contact"
        ]
    );

    let out = registry
        .call_tool(
            "mcp.crm.lookup_contact",
            json!({ "email": "a@example.com" }),
        )
        .await
        .unwrap();
    assert_eq!(out["is_error"], false);
    assert_eq!(out["structured"], json!({ "tool": "lookup_contact" }));

    let failed = registry
        .call_tool(
            "mcp.crm.lookup_contact",
            json!({ "email": "fail@example.com" }),
        )
        .await
        .unwrap();
    assert_eq!(failed["is_error"], true);
    assert_eq!(failed["error"], "contact not found");
}
