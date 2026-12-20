//! `AgentTool` implementations for `diagnostics.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::errors::{diag_errors, DiagErrorsOptions};
use super::explain::{diag_explain, DiagExplainOptions};
use super::health::{diag_health, DiagHealthOptions};
use super::lsp::{diag_lsp, DiagLspOptions};

pub struct ErrorsTool;

#[async_trait]
impl AgentTool for ErrorsTool {
    fn name(&self) -> &'static str {
        "diagnostics.errors"
    }
    fn description(&self) -> &'static str {
        "Normalize errors from cargo check / clippy / ruff / eslint into a single \
         shape. Requires Shell permission."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "sources": { "type": "array", "items": { "type": "string" } },
                "timeout_seconds": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: DiagErrorsOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || diag_errors(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("diagnostics.errors task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Diagnostics
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct ExplainTool;

#[async_trait]
impl AgentTool for ExplainTool {
    fn name(&self) -> &'static str {
        "diagnostics.explain"
    }
    fn description(&self) -> &'static str {
        "Return source context around a file:line and the containing symbol via \
         regex MVP symbol extraction (AST upgrade is P9)."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "line": { "type": "integer", "minimum": 1 },
                "context_lines": { "type": "integer", "minimum": 0 }
            },
            "required": ["path", "line"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: DiagExplainOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || diag_explain(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("diagnostics.explain task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Diagnostics
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct HealthTool;

#[async_trait]
impl AgentTool for HealthTool {
    fn name(&self) -> &'static str {
        "diagnostics.health"
    }
    fn description(&self) -> &'static str {
        "Report factual structural and configuration health: config files, \
         structure, tests, CI, git presence, dependency count. No opinionated \
         scoring."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: DiagHealthOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || diag_health(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("diagnostics.health task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Diagnostics
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

/// `diagnostics.lsp` — optional LSP diagnostics via configured language servers.
pub struct LspTool;

#[async_trait]
impl AgentTool for LspTool {
    fn name(&self) -> &'static str {
        "diagnostics.lsp"
    }
    fn description(&self) -> &'static str {
        "Collect diagnostics for a file (or directory) from configured language \
         servers (ROUTERAI_LSP_SERVERS). Uses pull diagnostics when the server \
         supports them and falls back to publishDiagnostics. Requires Shell \
         permission; the server command must pass the agent command allow-list."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "language": { "type": "string" },
                "timeout_seconds": { "type": "integer", "minimum": 1 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: DiagLspOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || diag_lsp(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("diagnostics.lsp task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Diagnostics
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}
