//! Configuration types for MCP servers.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Cap on the length of a tool description forwarded to the model.
pub const MAX_TOOL_DESCRIPTION_LEN: usize = 1024;
/// Default per-request timeout.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Configuration of one external MCP server.
#[derive(Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    /// Server id used in tool ids (`mcp.<id>.<tool>`). Only `[A-Za-z0-9_-]`.
    pub id: String,
    /// Streamable-HTTP endpoint URL (`https://host/mcp`).
    pub url: String,
    /// Optional bearer token sent as `Authorization: Bearer <token>`.
    ///
    /// Never serialized back out (`Debug` and `Serialize` both redact it);
    /// the effective settings endpoint only exposes `has_token`.
    #[serde(default, skip_serializing)]
    pub token: Option<String>,
    /// Per-request timeout in seconds (default 30, clamped to `1..=300`).
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Extra static HTTP headers sent with every request (e.g. tenant id).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// When `false` the server is ignored by [`McpRegistry::connect_all`].
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

fn default_enabled() -> bool {
    true
}

impl McpServerConfig {
    /// Create an enabled server config with the default timeout.
    pub fn new(id: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            url: url.into(),
            token: None,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            headers: BTreeMap::new(),
            enabled: true,
        }
    }

    /// Attach a bearer token.
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// Override the per-request timeout.
    pub fn with_timeout_secs(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    /// Mark the server disabled.
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    /// Effective per-request timeout.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs.clamp(1, 300))
    }

    /// JSON view safe to expose through settings / health endpoints (the
    /// token is reduced to `has_token`).
    pub fn public_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "url": self.url,
            "enabled": self.enabled,
            "timeout_secs": self.timeout(),
            "has_token": self.token.as_ref().map(|t| !t.is_empty()).unwrap_or(false),
            "headers": self.headers.keys().collect::<Vec<_>>(),
        })
    }
}

impl std::fmt::Debug for McpServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServerConfig")
            .field("id", &self.id)
            .field("url", &self.url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("timeout_secs", &self.timeout_secs)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("enabled", &self.enabled)
            .finish()
    }
}

/// Top-level MCP client configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct McpClientConfig {
    /// Configured servers.
    #[serde(default)]
    pub servers: Vec<McpServerConfig>,
}

impl McpClientConfig {
    /// Empty configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Push a server.
    pub fn with_server(mut self, server: McpServerConfig) -> Self {
        self.servers.push(server);
        self
    }

    /// Parse the `ROUTERAI_MCP_SERVERS` JSON form: a JSON array of
    /// [`McpServerConfig`]s or an object `{ "servers": [...] }`.
    pub fn parse_json(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self::default());
        }
        let value: serde_json::Value =
            serde_json::from_str(trimmed).map_err(|e| format!("invalid MCP JSON: {e}"))?;
        if value.is_array() {
            let servers: Vec<McpServerConfig> = serde_json::from_value(value)
                .map_err(|e| format!("invalid MCP server list: {e}"))?;
            Ok(Self { servers })
        } else {
            serde_json::from_value(value).map_err(|e| format!("invalid MCP server object: {e}"))
        }
    }

    /// Public JSON view (no secrets).
    pub fn public_json(&self) -> serde_json::Value {
        serde_json::json!({
            "servers": self.servers.iter().map(McpServerConfig::public_json).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_redacts_tokens_everywhere() {
        let server =
            McpServerConfig::new("crm", "https://mcp.example.com/mcp").with_token("s3cr3t");
        let debug = format!("{server:?}");
        assert!(!debug.contains("s3cr3t"), "{debug}");
        assert!(debug.contains("<redacted>"));
        let serialized = serde_json::to_string(&server).unwrap();
        assert!(!serialized.contains("s3cr3t"), "{serialized}");
        let public = server.public_json();
        assert!(!public.to_string().contains("s3cr3t"));
        assert_eq!(public["has_token"], true);
        assert_eq!(public["id"], "crm");
    }

    #[test]
    fn parse_json_accepts_array_and_object_forms() {
        let from_array = McpClientConfig::parse_json(
            r#"[{"id":"a","url":"https://mcp.example.com/mcp","token":"t"}]"#,
        )
        .unwrap();
        assert_eq!(from_array.servers.len(), 1);
        assert_eq!(from_array.servers[0].id, "a");
        assert_eq!(from_array.servers[0].timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert!(from_array.servers[0].enabled);

        let from_object = McpClientConfig::parse_json(
            r#"{"servers":[{"id":"b","url":"https://mcp.example.com/mcp","enabled":false,"timeout_secs":500}]}"#,
        )
        .unwrap();
        assert_eq!(from_object.servers.len(), 1);
        assert!(!from_object.servers[0].enabled);
        assert_eq!(from_object.servers[0].timeout(), Duration::from_secs(300));

        assert!(McpClientConfig::parse_json("").unwrap().servers.is_empty());
        assert!(McpClientConfig::parse_json("{not json").is_err());
        assert!(McpClientConfig::parse_json(r#"{"servers":"nope"}"#).is_err());
    }

    #[test]
    fn timeout_is_clamped_to_sane_bounds() {
        assert_eq!(
            McpServerConfig::new("x", "https://a.example.com/mcp")
                .with_timeout_secs(0)
                .timeout(),
            Duration::from_secs(1)
        );
        assert_eq!(
            McpServerConfig::new("x", "https://a.example.com/mcp")
                .with_timeout_secs(9999)
                .timeout(),
            Duration::from_secs(300)
        );
    }
}
