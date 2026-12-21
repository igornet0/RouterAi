//! Registry: connect configured MCP servers and produce RouterAi tool specs.

use std::sync::{Arc, RwLock as StdRwLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use routerai_security::{Permissions, SecurityPolicy};

use crate::client::{clamp_description, validate_server_id, McpClient, McpToolInfo};
use crate::config::McpServerConfig;
use crate::error::McpError;

/// RouterAi-facing description of one MCP tool ready to be registered into a
/// RouterAi `ToolRegistry` for `tool_id = mcp.<server>.<tool>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolSpec {
    /// Global RouterAi tool id (`mcp.<server>.<tool>`).
    pub tool_id: String,
    /// Owning server id.
    pub server: String,
    /// Original MCP tool name.
    pub tool: String,
    /// Description for the model.
    pub description: String,
    /// JSON Schema of the arguments.
    pub input_schema: Value,
    /// Optional output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

/// Outcome of connecting one configured server.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerStatus {
    /// Server id.
    pub server: String,
    /// Whether the handshake + tool discovery succeeded.
    pub connected: bool,
    /// Negotiated server name/version when connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_info: Option<crate::client::McpServerInfo>,
    /// Tool ids registered from this server.
    pub tools: Vec<String>,
    /// Error message when the server could not be reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Result of a successful [`McpRegistry::connect_server`]: the negotiated
/// identity, the discovered tool specs and the status report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolCatalog {
    /// Negotiated server identity.
    pub server_info: crate::client::McpServerInfo,
    /// Tool specs discovered from this server (sorted by tool id).
    pub tools: Vec<McpToolSpec>,
    /// Status report for this server.
    pub status: McpServerStatus,
}

/// Opaque result of [`McpRegistry::connect_runtime`] handed to
/// [`McpRegistry::apply_runtime_connections`].
pub struct RuntimeConnectOutcome(Vec<(Option<Arc<ConnectedServer>>, McpServerStatus)>);

/// A connected server: the client (private) plus its public catalog.
pub(crate) struct ConnectedServer {
    pub(crate) client: McpClient,
    pub(crate) tools: Vec<McpToolSpec>,
    pub(crate) status: McpServerStatus,
}

/// Optional MCP adapter: owns configured servers, the clients and the tool
/// specs discovered from them.
///
/// The registry itself does no registration into RouterAi: the runtime pulls
/// [`McpRegistry::tool_specs`] and registers each tool (with an
/// [`McpRegistry::call_tool`]-backed handler) into its own `ToolRegistry`.
#[derive(Clone)]
pub struct McpRegistry {
    policy: Arc<SecurityPolicy>,
    /// Configured servers. A `std` lock is used so the runtime can inspect
    /// configured servers synchronously (`servers()`, `server_count()`), while
    /// connection state lives in the async locks below.
    servers: Arc<StdRwLock<Vec<Arc<McpServerConfig>>>>,
    connected: Arc<tokio::sync::RwLock<Vec<Arc<ConnectedServer>>>>,
    /// Last connection outcome per server id (successes and failures) so
    /// [`McpRegistry::statuses`] can report why a server is not connected.
    outcomes: Arc<tokio::sync::RwLock<std::collections::HashMap<String, McpServerStatus>>>,
    /// Test-only transport override (server id → endpoint). When present the
    /// registry sends HTTP to the mapped endpoint while still enforcing the
    /// security policy on the configured URL. Always empty in production.
    test_endpoints: Arc<tokio::sync::RwLock<std::collections::HashMap<String, String>>>,
}

impl McpRegistry {
    /// New registry under the runtime security policy.
    pub fn new(policy: SecurityPolicy) -> Self {
        Self {
            policy: Arc::new(policy),
            servers: Arc::new(StdRwLock::new(Vec::new())),
            connected: Arc::new(tokio::sync::RwLock::new(Vec::new())),
            outcomes: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            test_endpoints: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
        }
    }

    /// Test hook: route HTTP for `server` to `endpoint` (the configured URL is
    /// still validated by the security policy before any request). Not part
    /// of the public API; a no-op in practice unless a test installs a mapping.
    #[doc(hidden)]
    pub async fn set_test_endpoint(&self, server: &str, endpoint: impl Into<String>) {
        self.test_endpoints
            .write()
            .await
            .insert(server.to_string(), endpoint.into());
    }

    /// Add a configured server (builder style). Replaces an existing server
    /// with the same id.
    pub fn with_server(self, config: McpServerConfig) -> Self {
        self.upsert_server(config);
        self
    }

    /// Add several configured servers (builder style).
    pub fn with_servers(self, configs: impl IntoIterator<Item = McpServerConfig>) -> Self {
        for config in configs {
            self.upsert_server(config);
        }
        self
    }

    /// Insert or replace a configured server without connecting it. The
    /// server contributes no tools until [`McpRegistry::connect_server_runtime`]
    /// or [`McpRegistry::connect_all`] succeeds.
    pub fn upsert_server(&self, config: McpServerConfig) {
        let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
        match servers.iter_mut().find(|s| s.id == config.id) {
            Some(slot) => *slot = Arc::new(config),
            None => servers.push(Arc::new(config)),
        }
    }

    /// Remove a configured server and drop its connection / tool specs.
    /// Returns `true` when the server was configured.
    pub async fn remove_server(&self, id: &str) -> bool {
        let removed = {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            let before = servers.len();
            servers.retain(|s| s.id != id);
            servers.len() != before
        };
        self.connected
            .write()
            .await
            .retain(|s| s.client.config().id != id);
        self.outcomes.write().await.remove(id);
        removed
    }

    /// Replace the full set of configured servers without connecting them.
    /// Connections of servers that are no longer configured (or whose URL /
    /// token changed) are dropped immediately; kept servers keep their
    /// existing connection. Callers connect new/changed servers afterwards.
    pub async fn replace_servers(&self, configs: Vec<McpServerConfig>) {
        {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            *servers = configs.into_iter().map(Arc::new).collect();
        }
        let current = self.servers();
        {
            let mut connected = self.connected.write().await;
            connected.retain(|server| {
                let cfg = server.client.config();
                current.iter().any(|c| {
                    c.id == cfg.id && c.url == cfg.url && c.token == cfg.token && c.enabled
                })
            });
            let mut outcomes = self.outcomes.write().await;
            outcomes.retain(|id, _| current.iter().any(|c| &c.id == id));
        }
    }

    /// Connect one configured server at runtime and install its tools into
    /// the registry. On failure the previous connection (if any) is dropped
    /// and the outcome is recorded for [`McpRegistry::statuses`].
    pub async fn connect_server_runtime(&self, config: &McpServerConfig) -> McpServerStatus {
        let outcome = self.connect_one(config).await;
        {
            let mut connected = self.connected.write().await;
            connected.retain(|s| s.client.config().id != config.id);
            if let Some(server) = &outcome.0 {
                connected.push(Arc::clone(server));
            }
            self.outcomes
                .write()
                .await
                .insert(config.id.clone(), outcome.1.clone());
        }
        outcome.1
    }

    /// Ensure `config` is part of the configured list (used at startup for
    /// servers persisted in `mcp.json`, which are connected before the
    /// builder's own `connect_all` runs). A server already configured by the
    /// builder keeps its entry.
    pub fn register_configured(&self, config: &McpServerConfig) {
        let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
        if !servers.iter().any(|s| s.id == config.id) {
            servers.push(Arc::new(config.clone()));
        }
    }

    /// Connect one server, recording either the connected server or the
    /// failure status.
    async fn connect_one(&self, config: &McpServerConfig) -> (Option<Arc<ConnectedServer>>, McpServerStatus) {
        if !config.enabled {
            return (
                None,
                McpServerStatus {
                    server: config.id.clone(),
                    connected: false,
                    server_info: None,
                    tools: Vec::new(),
                    error: Some("disabled".to_string()),
                },
            );
        }
        let endpoint = self.test_endpoints.read().await.get(&config.id).cloned();
        match self.connect_server_inner(config, endpoint).await {
            Ok(server) => {
                tracing::info!(
                    server = %config.id,
                    tools = server.tools.len(),
                    "connected to MCP server"
                );
                let status = server.status.clone();
                (Some(Arc::new(server)), status)
            }
            Err(err) => {
                tracing::warn!(
                    server = %config.id,
                    error = %err,
                    "failed to connect to MCP server"
                );
                (
                    None,
                    McpServerStatus {
                        server: config.id.clone(),
                        connected: false,
                        server_info: None,
                        tools: Vec::new(),
                        error: Some(err.to_string()),
                    },
                )
            }
        }
    }

    /// Configured servers.
    pub fn servers(&self) -> Vec<McpServerConfig> {
        self.servers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|s| s.as_ref().clone())
            .collect()
    }

    /// Number of configured servers.
    pub fn server_count(&self) -> usize {
        self.servers.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Security policy applied to every request URL.
    pub fn policy(&self) -> &SecurityPolicy {
        &self.policy
    }

    /// Connect one server: handshake, discover tools, build specs.
    ///
    /// Failures are returned as `Err`; the server contributes no tools. The
    /// server is *not* installed into the registry; use
    /// [`McpRegistry::connect_all`] for that.
    pub async fn connect_server(
        &self,
        config: &McpServerConfig,
    ) -> Result<McpToolCatalog, McpError> {
        let server = self.connect_server_inner(config, None).await?;
        Ok(McpToolCatalog {
            server_info: server.status.server_info.clone().unwrap_or_default(),
            tools: server.tools.clone(),
            status: server.status.clone(),
        })
    }

    /// Test hook: like [`McpRegistry::connect_server`] but sends HTTP to
    /// `endpoint` while still enforcing the security policy on
    /// `config.url`. Not part of the public API.
    #[doc(hidden)]
    pub async fn connect_server_for_test(
        &self,
        config: &McpServerConfig,
        endpoint: impl Into<String>,
    ) -> Result<McpToolCatalog, McpError> {
        let server = self
            .connect_server_inner(config, Some(endpoint.into()))
            .await?;
        Ok(McpToolCatalog {
            server_info: server.status.server_info.clone().unwrap_or_default(),
            tools: server.tools.clone(),
            status: server.status.clone(),
        })
    }

    async fn connect_server_inner(
        &self,
        config: &McpServerConfig,
        endpoint: Option<String>,
    ) -> Result<ConnectedServer, McpError> {
        validate_server_id(&config.id)?;
        let mut client = McpClient::new(config.clone(), Arc::clone(&self.policy))?;
        if let Some(endpoint) = endpoint {
            client = client.with_test_endpoint(endpoint);
        }

        let info = client.initialize().await?;
        let tools = client.list_tools().await?;
        let mut specs = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for McpToolInfo {
            name,
            description,
            input_schema,
            output_schema,
        } in tools
        {
            let tool = name.trim().to_string();
            if tool.is_empty() {
                continue;
            }
            let tool_id = format!("mcp.{}.{}", config.id, tool);
            if !seen.insert(tool_id.clone()) {
                continue;
            }
            let description = clamp_description(
                description.as_deref(),
                &format!("External MCP tool `{tool}` (server `{}`)", config.id),
            );
            specs.push(McpToolSpec {
                tool_id,
                server: config.id.clone(),
                tool,
                description,
                input_schema,
                output_schema,
            });
        }
        specs.sort_by(|a, b| a.tool_id.cmp(&b.tool_id));
        let status = McpServerStatus {
            server: config.id.clone(),
            connected: true,
            server_info: Some(info),
            tools: specs.iter().map(|spec| spec.tool_id.clone()).collect(),
            error: None,
        };
        Ok(ConnectedServer {
            client,
            tools: specs,
            status,
        })
    }

    /// Connect every enabled configured server. Fails of one server never
    /// abort the others: each outcome is reported in [`McpServerStatus`].
    pub async fn connect_all(&self) -> Vec<McpServerStatus> {
        let configs = self.servers();
        let already_connected: std::collections::HashSet<String> = self
            .connected
            .read()
            .await
            .iter()
            .map(|s| s.client.config().id.clone())
            .collect();
        let mut outcomes = Vec::new();
        let mut connected = Vec::new();
        for config in &configs {
            // A server connected at runtime before `connect_all` (e.g. stored
            // in `mcp.json` and connected ahead of the builder) keeps its
            // connection and recorded outcome.
            if already_connected.contains(&config.id) {
                continue;
            }
            let (server, status) = self.connect_one(config).await;
            if let Some(server) = server {
                connected.push(server);
            }
            outcomes.push(status);
        }
        {
            let mut live = self.connected.write().await;
            live.retain(|server| {
                let cfg = server.client.config();
                configs
                    .iter()
                    .any(|c| c.id == cfg.id && c.url == cfg.url && c.token == cfg.token && c.enabled)
            });
            live.extend(connected);
            let mut recorded = self.outcomes.write().await;
            recorded.retain(|id, _| configs.iter().any(|c| &c.id == id));
            for outcome in &outcomes {
                recorded.insert(outcome.server.clone(), outcome.clone());
            }
        }
        self.statuses().await
    }

    /// Test hook: connect `config` (handshake + tool discovery) sending HTTP to
    /// `endpoint` while still enforcing the security policy on `config.url`,
    /// then register the resulting tools on this registry. Returns the server
    /// status. Not part of the public API.
    #[doc(hidden)]
    pub async fn connect_all_for_test(
        &self,
        configs: &[(&McpServerConfig, &str)],
    ) -> Vec<McpServerStatus> {
        let mut connected = Vec::new();
        let mut outcomes = Vec::new();
        for (config, endpoint) in configs {
            match self
                .connect_server_inner(config, Some((*endpoint).to_string()))
                .await
            {
                Ok(server) => {
                    outcomes.push(server.status.clone());
                    connected.push(Arc::new(server));
                }
                Err(err) => outcomes.push(McpServerStatus {
                    server: config.id.clone(),
                    connected: false,
                    server_info: None,
                    tools: Vec::new(),
                    error: Some(err.to_string()),
                }),
            }
        }
        *self.connected.write().await = connected;
        let mut recorded = self.outcomes.write().await;
        recorded.clear();
        for outcome in &outcomes {
            recorded.insert(outcome.server.clone(), outcome.clone());
        }
        outcomes
    }

    /// Connect a set of new/changed servers (handshake + tool discovery)
    /// without touching the live configured list or the connections of other
    /// servers. Used by runtime reconfiguration: the caller connects first and
    /// then applies the result with [`McpRegistry::apply_runtime_connections`]
    /// so a kept connection keeps serving tools until the replacement is
    /// ready.
    pub async fn connect_runtime(&self, configs: &[McpServerConfig]) -> RuntimeConnectOutcome {
        let mut outcomes = Vec::with_capacity(configs.len());
        for config in configs {
            if !config.enabled {
                outcomes.push((
                    None,
                    McpServerStatus {
                        server: config.id.clone(),
                        connected: false,
                        server_info: None,
                        tools: Vec::new(),
                        error: Some("disabled".to_string()),
                    },
                ));
                continue;
            }
            outcomes.push(self.connect_one(config).await);
        }
        RuntimeConnectOutcome(outcomes)
    }

    /// Atomically install the outcome of [`McpRegistry::connect_runtime`]:
    /// replace the configured list with `configs`, drop connections for servers
    /// no longer configured (or whose url/token/enabled changed) and insert
    /// the freshly connected servers plus their recorded statuses.
    pub async fn apply_runtime_connections(
        &self,
        configs: Vec<McpServerConfig>,
        outcomes: RuntimeConnectOutcome,
    ) {
        let configs: Vec<McpServerConfig> = configs.into_iter().map(Arc::new).collect::<Vec<_>>()
            .into_iter()
            .map(|s| (*s).clone())
            .collect();
        {
            let mut servers = self.servers.write().unwrap_or_else(|e| e.into_inner());
            *servers = configs.iter().cloned().map(Arc::new).collect();
        }
        {
            let mut connected = self.connected.write().await;
            connected.retain(|server| {
                let cfg = server.client.config();
                configs.iter().any(|c| {
                    c.id == cfg.id && c.url == cfg.url && c.token == cfg.token && c.enabled
                })
            });
            let mut recorded = self.outcomes.write().await;
            recorded.retain(|id, _| configs.iter().any(|c| &c.id == id));
            for (server, status) in outcomes.0 {
                let id = status.server.clone();
                connected.retain(|s| s.client.config().id != id);
                if let Some(server) = server {
                    connected.push(server);
                }
                recorded.insert(id, status);
            }
        }
    }

    /// Tool specs discovered from one already-connected server (`None` when
    /// the server is not connected).
    pub async fn connected_tools(&self, server: &str) -> Option<Vec<McpToolSpec>> {
        self.connected
            .read()
            .await
            .iter()
            .find(|s| s.client.config().id == server)
            .map(|s| s.tools.clone())
    }

    /// All tool specs discovered from connected servers, sorted by tool id.
    pub async fn tool_specs(&self) -> Vec<McpToolSpec> {
        let mut specs: Vec<McpToolSpec> = self
            .connected
            .read()
            .await
            .iter()
            .flat_map(|server| server.tools.iter().cloned())
            .collect();
        specs.sort_by(|a, b| a.tool_id.cmp(&b.tool_id));
        specs
    }

    /// Status of configured servers that were never connected (no handshake
    /// has been attempted): `"disabled"` for disabled servers and
    /// `"not connected"` for enabled ones. Pure, no I/O.
    pub fn unconnected_statuses(configs: &[McpServerConfig]) -> Vec<McpServerStatus> {
        let mut out: Vec<McpServerStatus> = configs
            .iter()
            .map(|config| McpServerStatus {
                server: config.id.clone(),
                connected: false,
                server_info: None,
                tools: Vec::new(),
                error: Some(if config.enabled {
                    "not connected".to_string()
                } else {
                    "disabled".to_string()
                }),
            })
            .collect();
        out.sort_by(|a, b| a.server.cmp(&b.server));
        out
    }

    /// Status of every configured server after the last
    /// [`McpRegistry::connect_all`]. Servers whose connection attempt failed
    /// keep the reported error message.
    pub async fn statuses(&self) -> Vec<McpServerStatus> {
        let connected = self.connected.read().await;
        let outcomes = self.outcomes.read().await;
        let mut out = Vec::new();
        for config in self.servers.read().unwrap_or_else(|e| e.into_inner()).iter() {
            match connected.iter().find(|s| s.client.config().id == config.id) {
                Some(server) => out.push(server.status.clone()),
                None => {
                    out.push(
                        outcomes
                            .get(&config.id)
                            .cloned()
                            .unwrap_or_else(|| McpServerStatus {
                                server: config.id.clone(),
                                connected: false,
                                server_info: None,
                                tools: Vec::new(),
                                error: Some(if config.enabled {
                                    "not connected".to_string()
                                } else {
                                    "disabled".to_string()
                                }),
                            }),
                    )
                }
            }
        }
        out.sort_by(|a, b| a.server.cmp(&b.server));
        out
    }

    /// Call a tool by its global id (`mcp.<server>.<tool>`).
    pub async fn call_tool(&self, tool_id: &str, arguments: Value) -> Result<Value, McpError> {
        let (server_id, tool_name) = split_tool_id(tool_id).ok_or_else(|| {
            McpError::protocol(format!(
                "not an MCP tool id: {tool_id:?} (expected mcp.<server>.<tool>)"
            ))
        })?;
        let client = {
            let connected = self.connected.read().await;
            connected
                .iter()
                .find(|server| server.client.config().id == server_id)
                .map(|server| server.client.clone())
        }
        .ok_or_else(|| McpError::transport(format!("MCP server `{server_id}` is not connected")))?;
        let result = client.call_tool(&tool_name, arguments).await?;
        if result.is_error {
            // A tool-level failure is surfaced as a structured error value so
            // the run loop marks the call as failed with the server's message.
            return Ok(json!({
                "error": result.text,
                "is_error": true,
                "content": result.content,
                "tool_id": tool_id,
            }));
        }
        Ok(json!({
            "text": result.text,
            "structured": result.structured,
            "content": result.content,
            "is_error": false,
            "tool_id": tool_id,
        }))
    }
}

/// Split `mcp.<server>.<tool>` into `(server, tool)`.
pub fn split_tool_id(tool_id: &str) -> Option<(String, String)> {
    let rest = tool_id.strip_prefix(crate::MCP_TOOL_PREFIX)?;
    let (server, tool) = rest.split_once('.')?;
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some((server.to_string(), tool.to_string()))
}

/// Permission set declared by every MCP-discovered tool: network egress.
pub fn mcp_tool_permissions() -> Permissions {
    Permissions::network()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_ids_split_on_first_dot_after_server() {
        assert_eq!(
            split_tool_id("mcp.crm.lookup_contact"),
            Some(("crm".to_string(), "lookup_contact".to_string()))
        );
        // Tool names may contain dots; the server id cannot.
        assert_eq!(
            split_tool_id("mcp.crm.v2.lookup"),
            Some(("crm".to_string(), "v2.lookup".to_string()))
        );
        assert_eq!(split_tool_id("mcp.crm"), None);
        assert_eq!(split_tool_id("mcp..x"), None);
        assert_eq!(split_tool_id("fs.read"), None);
    }

    #[test]
    fn unconnected_registry_reports_status_and_rejects_calls() {
        let registry = McpRegistry::new(SecurityPolicy::trusted())
            .with_server(McpServerConfig::new("a", "https://mcp.example.com/mcp"))
            .with_server(McpServerConfig::new("b", "https://mcp.example.com/mcp").disabled());
        assert_eq!(registry.server_count(), 2);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            assert!(registry.tool_specs().await.is_empty());
            let statuses = registry.statuses().await;
            assert_eq!(statuses.len(), 2);
            assert!(statuses.iter().all(|s| !s.connected));
            let b = statuses.iter().find(|s| s.server == "b").unwrap();
            assert_eq!(b.error.as_deref(), Some("disabled"));
            let err = registry.call_tool("mcp.a.x", json!({})).await.unwrap_err();
            assert!(matches!(err, McpError::Transport(_)), "{err}");
            let err = registry.call_tool("fs.read", json!({})).await.unwrap_err();
            assert!(matches!(err, McpError::Protocol(_)), "{err}");
        });
    }

    #[tokio::test]
    async fn connect_all_reports_disabled_and_policy_denied_without_io() {
        let registry = McpRegistry::new(SecurityPolicy::trusted())
            .with_server(McpServerConfig::new("off", "https://mcp.example.com/mcp").disabled())
            .with_server(McpServerConfig::new("local", "http://127.0.0.1:9/mcp"));
        let statuses = registry.connect_all().await;
        assert_eq!(statuses.len(), 2);
        let off = statuses.iter().find(|s| s.server == "off").unwrap();
        assert!(!off.connected);
        assert_eq!(off.error.as_deref(), Some("disabled"));
        let local = statuses.iter().find(|s| s.server == "local").unwrap();
        assert!(!local.connected);
        assert!(local
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("security policy"));
        assert!(registry.tool_specs().await.is_empty());
    }
}
