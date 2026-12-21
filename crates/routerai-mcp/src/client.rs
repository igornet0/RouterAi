//! Streamable-HTTP MCP client (JSON-RPC 2.0 over HTTP `POST`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use routerai_security::SecurityPolicy;

use crate::config::{McpServerConfig, MAX_TOOL_DESCRIPTION_LEN};
use crate::error::McpError;
use crate::rpc::{
    extract_response, notification, request, MCP_PROTOCOL_VERSION, MCP_SESSION_HEADER,
    MCP_VERSION_HEADER,
};

const ACCEPT_VALUE: &str = "application/json, text/event-stream";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Server identity returned by `initialize`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpServerInfo {
    /// Server name.
    #[serde(default)]
    pub name: String,
    /// Server version.
    #[serde(default)]
    pub version: String,
    /// Protocol version the server agreed on.
    #[serde(default)]
    pub protocol_version: String,
    /// Optional capability object (`tools`, `resources`, `prompts`).
    #[serde(default)]
    pub capabilities: Value,
    /// Optional server instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

/// One tool advertised by an MCP server (`tools/list`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    /// Tool name as reported by the server.
    pub name: String,
    /// Optional human description.
    #[serde(default)]
    pub description: Option<String>,
    /// JSON Schema of the arguments.
    #[serde(default = "empty_object_schema", alias = "inputSchema")]
    pub input_schema: Value,
    /// Optional JSON Schema of the result.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "outputSchema"
    )]
    pub output_schema: Option<Value>,
}

fn empty_object_schema() -> Value {
    json!({ "type": "object" })
}

/// Normalized result of `tools/call`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolCallResult {
    /// Text parts concatenated (empty when the server returned only structured data).
    pub text: String,
    /// `structuredContent` when the server provided it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<Value>,
    /// Whether the tool reported a tool-level failure (`isError: true`).
    #[serde(default)]
    pub is_error: bool,
    /// Raw `content` array as returned by the server.
    #[serde(default)]
    pub content: Value,
}

/// Cloneable MCP client bound to one configured server.
#[derive(Clone)]
pub struct McpClient {
    config: Arc<McpServerConfig>,
    policy: Arc<SecurityPolicy>,
    http: Client,
    session: Arc<Mutex<Option<String>>>,
    server_info: Arc<Mutex<Option<McpServerInfo>>>,
    next_id: Arc<AtomicU64>,
    endpoint_override: Option<String>,
}

impl McpClient {
    /// Create a client for `config` under `policy`.
    ///
    /// The URL is not validated here; every request checks it against the
    /// policy so a later policy change / DNS rebinding cannot bypass it.
    pub fn new(config: McpServerConfig, policy: Arc<SecurityPolicy>) -> Result<Self, McpError> {
        validate_server_id(&config.id)?;
        if config.url.trim().is_empty() {
            return Err(McpError::config("server URL must not be empty"));
        }
        let http = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| McpError::transport(e.to_string()))?;
        Ok(Self {
            config: Arc::new(config),
            policy,
            http,
            session: Arc::new(Mutex::new(None)),
            server_info: Arc::new(Mutex::new(None)),
            next_id: Arc::new(AtomicU64::new(1)),
            endpoint_override: None,
        })
    }

    /// Test hook: send HTTP requests to `endpoint` while still checking
    /// `config.url` against the security policy. Not part of the public API.
    #[doc(hidden)]
    pub fn with_test_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint_override = Some(endpoint.into());
        self
    }

    fn post_url(&self) -> &str {
        self.endpoint_override
            .as_deref()
            .unwrap_or(&self.config.url)
    }

    /// Server configuration.
    pub fn config(&self) -> &McpServerConfig {
        &self.config
    }

    /// Identity negotiated by the last [`McpClient::initialize`].
    pub async fn server_info(&self) -> Option<McpServerInfo> {
        self.server_info.lock().await.clone()
    }

    /// Whether a session id has been assigned by the server.
    pub async fn has_session(&self) -> bool {
        self.session.lock().await.is_some()
    }

    /// Run the MCP handshake: `initialize` followed by
    /// `notifications/initialized`. Idempotent per session.
    pub async fn initialize(&self) -> Result<McpServerInfo, McpError> {
        if let Some(info) = self.server_info.lock().await.clone() {
            return Ok(info);
        }
        let params = json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "routerai-mcp", "version": env!("CARGO_PKG_VERSION") },
        });
        let result = self.rpc("initialize", Some(params)).await?;
        let info = McpServerInfo {
            name: result
                .get("serverInfo")
                .and_then(|v| v.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&self.config.id)
                .to_string(),
            version: result
                .get("serverInfo")
                .and_then(|v| v.get("version"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            protocol_version: result
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_PROTOCOL_VERSION)
                .to_string(),
            capabilities: result.get("capabilities").cloned().unwrap_or(Value::Null),
            instructions: result
                .get("instructions")
                .and_then(Value::as_str)
                .map(str::to_string),
        };
        self.notify("notifications/initialized", None).await?;
        *self.server_info.lock().await = Some(info.clone());
        Ok(info)
    }

    /// List every tool the server advertises (follows `nextCursor` up to a
    /// bounded number of pages; requires `initialize` to have run).
    pub async fn list_tools(&self) -> Result<Vec<McpToolInfo>, McpError> {
        if self.server_info.lock().await.is_none() {
            self.initialize().await?;
        }
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        let mut last_cursor: Option<String> = None;
        for _page in 0..64 {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.rpc("tools/list", Some(params)).await?;
            if let Some(items) = result.get("tools").and_then(Value::as_array) {
                for item in items {
                    match serde_json::from_value::<McpToolInfo>(item.clone()) {
                        Ok(mut tool) => {
                            if tool.input_schema.is_object() {
                                // keep as advertised
                            } else {
                                tool.input_schema = empty_object_schema();
                            }
                            tools.push(tool);
                        }
                        Err(err) => {
                            tracing::warn!(
                                server = %self.config.id,
                                error = %err,
                                "skipping malformed MCP tool definition"
                            );
                        }
                    }
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
            // Guard against a server echoing the same cursor forever.
            if let Some(previous) = &last_cursor {
                if previous == cursor.as_ref().unwrap_or(previous) {
                    break;
                }
            }
            last_cursor = cursor.clone();
        }
        Ok(tools)
    }

    /// Call one tool on the server and normalize its result.
    pub async fn call_tool(
        &self,
        name: &str,
        arguments: Value,
    ) -> Result<McpToolCallResult, McpError> {
        if self.server_info.lock().await.is_none() {
            self.initialize().await?;
        }
        let arguments = if arguments.is_null() {
            json!({})
        } else {
            arguments
        };
        let result = self
            .rpc(
                "tools/call",
                Some(json!({ "name": name, "arguments": arguments })),
            )
            .await?;
        Ok(normalize_call_result(result))
    }

    // ---- transport ---------------------------------------------------------

    fn headers(&self, session: Option<&str>) -> Result<HeaderMap, McpError> {
        let mut headers = HeaderMap::new();
        let mut insert = |name: &str, value: &str| -> Result<(), McpError> {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| McpError::config(format!("invalid header name {name:?}")))?;
            let value = HeaderValue::from_str(value)
                .map_err(|_| McpError::config("invalid header value"))?;
            headers.insert(name, value);
            Ok(())
        };
        insert(CONTENT_TYPE.as_str(), "application/json")?;
        insert(ACCEPT.as_str(), ACCEPT_VALUE)?;
        insert(MCP_VERSION_HEADER, MCP_PROTOCOL_VERSION)?;
        if let Some(session) = session {
            insert(MCP_SESSION_HEADER, session)?;
        }
        if let Some(token) = self.config.token() {
            if !token.is_empty() {
                insert("authorization", &format!("Bearer {token}"))?;
            }
        }
        for (key, value) in &self.config.headers {
            let name = HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| McpError::config(format!("invalid header name {key:?}")))?;
            // Never allow static headers to smuggle separators into values.
            if value.contains(['\r', '\n']) {
                return Err(McpError::config(format!("invalid header value for {key}")));
            }
            let value = HeaderValue::from_str(value)
                .map_err(|_| McpError::config(format!("invalid header value for {key}")))?;
            headers.insert(name, value);
        }
        Ok(headers)
    }

    fn check_policy(&self) -> Result<(), McpError> {
        self.policy
            .check_network_url(&self.config.url)
            .map_err(|e| McpError::PolicyDenied(e.to_string()))
    }

    /// Send one JSON-RPC request and return its `result`.
    async fn rpc(&self, method: &str, params: Option<Value>) -> Result<Value, McpError> {
        self.check_policy()?;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let body = request(id, method, params);
        let session = self.session.lock().await.clone();
        let headers = self.headers(session.as_deref())?;
        let response = tokio::time::timeout(
            self.config.timeout(),
            self.http
                .post(self.post_url())
                .headers(headers)
                .json(&body)
                .send(),
        )
        .await
        .map_err(|_| McpError::transport(format!("request `{method}` timed out")))?;
        let response = response.map_err(|e| McpError::transport(e.to_string()))?;
        let status = response.status();
        if let Some(new_session) = response.headers().get(MCP_SESSION_HEADER) {
            if let Ok(value) = new_session.to_str() {
                if !value.is_empty() {
                    *self.session.lock().await = Some(value.to_string());
                }
            }
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/json")
            .to_string();
        let bytes = read_bounded(response, MAX_RESPONSE_BYTES).await?;
        if !status.is_success() {
            let snippet: String = String::from_utf8_lossy(&bytes).chars().take(300).collect();
            return Err(McpError::transport(format!(
                "HTTP {} from MCP server for `{method}`: {}",
                status.as_u16(),
                snippet.trim()
            )));
        }
        let text = String::from_utf8_lossy(&bytes);
        extract_response(&text, &content_type, id)
    }

    /// Send one JSON-RPC notification (no response body expected).
    async fn notify(&self, method: &str, params: Option<Value>) -> Result<(), McpError> {
        self.check_policy()?;
        let body = notification(method, params);
        let session = self.session.lock().await.clone();
        let headers = self.headers(session.as_deref())?;
        let response = tokio::time::timeout(
            self.config.timeout(),
            self.http
                .post(self.post_url())
                .headers(headers)
                .json(&body)
                .send(),
        )
        .await
        .map_err(|_| McpError::transport(format!("notification `{method}` timed out")))?
        .map_err(|e| McpError::transport(e.to_string()))?;
        let status = response.status();
        if status.is_success() || status == reqwest::StatusCode::ACCEPTED {
            return Ok(());
        }
        Err(McpError::transport(format!(
            "HTTP {} from MCP server for `{method}`",
            status.as_u16()
        )))
    }
}

/// Read a response body with a hard byte cap (aborts oversized replies).
async fn read_bounded(mut response: reqwest::Response, cap: usize) -> Result<Vec<u8>, McpError> {
    let mut out: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| McpError::transport(e.to_string()))?
    {
        if out.len() + chunk.len() > cap {
            return Err(McpError::protocol(format!(
                "MCP response exceeds {cap} bytes"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn normalize_call_result(result: Value) -> McpToolCallResult {
    let content = result.get("content").cloned().unwrap_or(json!([]));
    let mut texts: Vec<String> = Vec::new();
    if let Some(items) = content.as_array() {
        for item in items {
            let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "text" => {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        texts.push(text.to_string());
                    }
                }
                "resource" => {
                    if let Some(text) = item
                        .get("resource")
                        .and_then(|r| r.get("text"))
                        .and_then(Value::as_str)
                    {
                        texts.push(text.to_string());
                    }
                }
                "resource_link" | "image" | "audio" => {
                    if let Some(uri) = item.get("uri").and_then(Value::as_str) {
                        texts.push(format!("[{kind}: {uri}]"));
                    }
                }
                _ => {}
            }
        }
    }
    let structured = result
        .get("structuredContent")
        .cloned()
        .filter(|v| !v.is_null());
    let mut text = texts.join("\n");
    if text.is_empty() {
        if let Some(structured) = &structured {
            text = structured.to_string();
        }
    }
    McpToolCallResult {
        text,
        structured,
        is_error: result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        content,
    }
}

/// Validate the server id used in tool ids (`[A-Za-z0-9_-]{1,32}`).
pub(crate) fn validate_server_id(id: &str) -> Result<(), McpError> {
    let valid = !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(McpError::config(format!(
            "invalid MCP server id {id:?}: use 1-32 characters [A-Za-z0-9_-]"
        )))
    }
}

/// Clamp a server-provided tool description for the model.
pub(crate) fn clamp_description(description: Option<&str>, fallback: &str) -> String {
    let raw = description.map(str::trim).filter(|d| !d.is_empty());
    let text = raw.unwrap_or(fallback);
    if text.chars().count() <= MAX_TOOL_DESCRIPTION_LEN {
        text.to_string()
    } else {
        text.chars().take(MAX_TOOL_DESCRIPTION_LEN).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_ids_are_restricted() {
        assert!(validate_server_id("crm").is_ok());
        assert!(validate_server_id("crm_v2-prod").is_ok());
        assert!(validate_server_id("").is_err());
        assert!(validate_server_id("bad id").is_err());
        assert!(validate_server_id("a.b").is_err());
        assert!(validate_server_id(&"x".repeat(33)).is_err());
    }

    #[test]
    fn call_results_are_normalized() {
        let text = normalize_call_result(json!({
            "content": [
                {"type": "text", "text": "line one"},
                {"type": "text", "text": "line two"},
                {"type": "image", "data": "…", "mimeType": "image/png"},
                {"type": "unknown"}
            ],
            "isError": false
        }));
        assert_eq!(text.text, "line one\nline two");
        assert!(!text.is_error);
        assert!(text.structured.is_none());

        let structured = normalize_call_result(json!({
            "content": [],
            "structuredContent": {"answer": 42},
            "isError": true
        }));
        assert_eq!(structured.text, "{\"answer\":42}");
        assert_eq!(structured.structured, Some(json!({"answer": 42})));
        assert!(structured.is_error);
    }

    #[test]
    fn descriptions_are_clamped() {
        assert_eq!(clamp_description(None, "fallback"), "fallback");
        assert_eq!(clamp_description(Some("  "), "fallback"), "fallback");
        let long = "é".repeat(MAX_TOOL_DESCRIPTION_LEN + 50);
        assert_eq!(
            clamp_description(Some(&long), "x").chars().count(),
            MAX_TOOL_DESCRIPTION_LEN
        );
    }

    #[tokio::test]
    async fn policy_denial_happens_before_any_io() {
        // Private / loopback endpoint with empty policy → denied by SSRF rules.
        let client = McpClient::new(
            McpServerConfig::new("local", "http://127.0.0.1:9/mcp"),
            Arc::new(SecurityPolicy::trusted()),
        )
        .unwrap();
        let err = client.initialize().await.unwrap_err();
        assert!(matches!(err, McpError::PolicyDenied(_)), "{err}");

        // Host allow-list mismatch is also denied.
        let policy =
            SecurityPolicy::trusted().with_network_hosts(["mcp.allowed.example".to_string()]);
        let client = McpClient::new(
            McpServerConfig::new("other", "https://mcp.example.com/mcp"),
            Arc::new(policy),
        )
        .unwrap();
        let err = client.list_tools().await.unwrap_err();
        assert!(matches!(err, McpError::PolicyDenied(_)), "{err}");
    }
}
