//! Optional Model Context Protocol (MCP) client adapter for RouterAi.
//!
//! RouterAi stays the central runtime: this crate only translates the MCP
//! wire protocol into the RouterAi tool contract. Discovered external tools
//! are registered into the **same** [`routerai::ToolRegistry`] and executed by
//! the **same** [`routerai::ToolExecutor`] as builtin and `rtools` tools, so
//! every permission declaration, agent allow-list check and operator approval
//! gate (the IDE approval pipeline) applies unchanged.
//!
//! Transport: MCP *Streamable HTTP* — JSON-RPC 2.0 over HTTP `POST` to the
//! server endpoint with `Accept: application/json, text/event-stream`
//! (responses may be JSON or a single SSE `data:` frame). The client runs the
//! `initialize` → `notifications/initialized` handshake once per session,
//! reuses `Mcp-Session-Id` and `MCP-Protocol-Version` headers, optionally sends
//! `Authorization: Bearer <token>`, and rejects redirects so a server cannot
//! bounce requests to a host outside the operator's policy.
//!
//! Every request URL is checked against the runtime [`SecurityPolicy`]
//! (SSRF rules in [`routerai_security::check_url`] plus the optional
//! `network_hosts` allow-list) before any network I/O; tools obtained from a
//! server declare [`Permissions::network`] so each call requires the agent's
//! `Network` permission and passes through the approval gate.
//!
//! ```no_run
//! use routerai_mcp::{McpRegistry, McpServerConfig};
//! use routerai_security::SecurityPolicy;
//!
//! # async fn demo() {
//! let config = McpServerConfig::new("crm", "https://mcp.example.com/mcp");
//! let registry = McpRegistry::new(SecurityPolicy::trusted()).with_server(config);
//! let report = registry.connect_all().await;
//! # let _ = report;
//! # }
//! ```

#![deny(missing_docs)]
#![forbid(unsafe_code)]

mod client;
mod config;
mod error;
mod registry;
mod rpc;

pub use client::{McpClient, McpServerInfo, McpToolCallResult, McpToolInfo};
pub use config::{McpClientConfig, McpServerConfig, DEFAULT_TIMEOUT_SECS, MAX_TOOL_DESCRIPTION_LEN};
pub use error::McpError;
pub use registry::{
    mcp_tool_permissions, split_tool_id, McpRegistry, McpServerStatus, McpToolCatalog, McpToolSpec,
    RuntimeConnectOutcome,
};
pub use rpc::{MCP_PROTOCOL_VERSION, MCP_SESSION_HEADER, MCP_VERSION_HEADER};

/// Prefix of every tool id registered from an MCP server (`mcp.<server>.<tool>`).
pub const MCP_TOOL_PREFIX: &str = "mcp.";
