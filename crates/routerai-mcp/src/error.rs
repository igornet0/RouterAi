//! Errors produced by the MCP adapter.

use thiserror::Error;

/// MCP client / transport / protocol errors.
#[derive(Debug, Error)]
pub enum McpError {
    /// Invalid client or server configuration.
    #[error("invalid MCP configuration: {0}")]
    Config(String),
    /// The server URL was rejected by the security policy (SSRF / host allow-list).
    #[error("MCP server URL denied by security policy: {0}")]
    PolicyDenied(String),
    /// Transport failure (connection, timeout, HTTP status).
    #[error("MCP transport error: {0}")]
    Transport(String),
    /// The server answered with an invalid JSON-RPC payload.
    #[error("MCP protocol error: {0}")]
    Protocol(String),
    /// The server returned a JSON-RPC error object.
    #[error("MCP server error {code}: {message}")]
    Rpc {
        /// JSON-RPC error code.
        code: i64,
        /// JSON-RPC error message.
        message: String,
    },
}

impl McpError {
    pub(crate) fn config(message: impl Into<String>) -> Self {
        Self::Config(message.into())
    }

    pub(crate) fn transport(message: impl Into<String>) -> Self {
        Self::Transport(message.into())
    }

    pub(crate) fn protocol(message: impl Into<String>) -> Self {
        Self::Protocol(message.into())
    }
}
