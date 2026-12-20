//! `AgentTool` implementations for `search.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::files::{search_files, SearchFilesOptions};
use super::references::{search_references, SearchReferencesOptions};
use super::symbols::{search_symbols, SearchSymbolsOptions};
use super::text::{search_text, SearchTextOptions};

#[derive(Default)]
pub struct TextTool;

#[async_trait]
impl AgentTool for TextTool {
    fn name(&self) -> &'static str {
        "search.text"
    }
    fn description(&self) -> &'static str {
        "Search file contents with a regular expression. Returns matches with \
         path, line, column, the matching line, and optional context."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "pattern": { "type": "string" },
                "path": { "type": "string", "default": "." },
                "include": { "type": "array", "items": { "type": "string" } },
                "exclude": { "type": "array", "items": { "type": "string" } },
                "case_insensitive": { "type": "boolean" },
                "max_results": { "type": "integer", "minimum": 0 },
                "context_before": { "type": "integer", "minimum": 0 },
                "context_after": { "type": "integer", "minimum": 0 }
            },
            "required": ["pattern"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: SearchTextOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || search_text(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("search.text task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Search
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[derive(Default)]
pub struct FilesTool;

#[async_trait]
impl AgentTool for FilesTool {
    fn name(&self) -> &'static str {
        "search.files"
    }
    fn description(&self) -> &'static str {
        "Search files by name glob, extension, size and modification time. \
         Respects .gitignore by default; hidden files are skipped unless \
         include_hidden is set. `modified_after_ms` / `modified_before_ms` \
         take epoch milliseconds (RFC3339 support deferred)."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "name": { "type": "string" },
                "extension": { "type": "string" },
                "min_size": { "type": "integer", "minimum": 0 },
                "max_size": { "type": "integer", "minimum": 0 },
                "modified_after_ms": { "type": ["integer", "null"] },
                "modified_before_ms": { "type": ["integer", "null"] },
                "include_hidden": { "type": "boolean" },
                "respect_gitignore": { "type": "boolean" },
                "exclude": { "type": "array", "items": { "type": "string" } },
                "max_results": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: SearchFilesOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || search_files(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("search.files task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Search
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct SymbolsTool;

#[async_trait]
impl AgentTool for SymbolsTool {
    fn name(&self) -> &'static str {
        "search.symbols"
    }
    fn description(&self) -> &'static str {
        "Search symbols (functions, structs, classes, ...) with a regex MVP. \
         Supports Rust, Python, JavaScript, TypeScript."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "include": { "type": "array", "items": { "type": "string" } },
                "exclude": { "type": "array", "items": { "type": "string" } },
                "kind": { "type": "string" },
                "name_pattern": { "type": "string" },
                "max_symbols": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: SearchSymbolsOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || search_symbols(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("search.symbols task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Search
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct ReferencesTool;

#[async_trait]
impl AgentTool for ReferencesTool {
    fn name(&self) -> &'static str {
        "search.references"
    }
    fn description(&self) -> &'static str {
        "Search references (calls, imports, impls) to a symbol with a regex MVP."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "symbol": { "type": "string" },
                "path": { "type": "string", "default": "." },
                "include": { "type": "array", "items": { "type": "string" } },
                "exclude": { "type": "array", "items": { "type": "string" } },
                "include_strings": { "type": "boolean" },
                "max_results": { "type": "integer", "minimum": 0 }
            },
            "required": ["symbol"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: SearchReferencesOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || search_references(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("search.references task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Search
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}
