//! `AgentTool` implementations for `code.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::analyze::{code_analyze, CodeAnalyzeOptions};
use super::diff::{code_diff, CodeDiffOptions};
use super::format::{code_format, CodeFormatOptions};
use super::lint::{code_lint, CodeLintOptions};

pub struct DiffTool;

#[async_trait]
impl AgentTool for DiffTool {
    fn name(&self) -> &'static str {
        "code.diff"
    }
    fn description(&self) -> &'static str {
        "Compute a unified diff between two text files within the workspace. \
         Provide `base` and `head` for explicit paths, or `path` with one of \
         them to diff against the other. Returns the patch text and per-file \
         addition/deletion counts."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "base": { "type": ["string", "null"] },
                "head": { "type": ["string", "null"] },
                "unified_context": { "type": "integer", "minimum": 0 },
                "max_bytes": { "type": "integer", "minimum": 0 }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: CodeDiffOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || code_diff(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("code.diff task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::CodeAnalysis
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct AnalyzeTool;

#[async_trait]
impl AgentTool for AnalyzeTool {
    fn name(&self) -> &'static str {
        "code.analyze"
    }
    fn description(&self) -> &'static str {
        "Regex MVP structural analysis: extract functions, structs, imports and \
         public exports from rust / python / js / ts files. `complexity` is a \
         simple branch-count heuristic; AST upgrade is P9."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "include": { "type": "array", "items": { "type": "string" } },
                "max_files": { "type": "integer", "minimum": 0 },
                "with_complexity": { "type": "boolean" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: CodeAnalyzeOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || code_analyze(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("code.analyze task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::CodeAnalysis
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct LintTool;

#[async_trait]
impl AgentTool for LintTool {
    fn name(&self) -> &'static str {
        "code.lint"
    }
    fn description(&self) -> &'static str {
        "Static analysis via cargo clippy / ruff / eslint (auto-detected). \
         Returns normalized diagnostics and an errors/warnings/infos summary. \
         Requires Shell permission."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "kind": { "type": "string" },
                "timeout_seconds": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: CodeLintOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || code_lint(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("code.lint task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::CodeAnalysis
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct FormatTool;

#[async_trait]
impl AgentTool for FormatTool {
    fn name(&self) -> &'static str {
        "code.format"
    }
    fn description(&self) -> &'static str {
        "Check (or apply, with `check=false`) formatting via rustfmt / ruff / \
         prettier. Returns per-file changed flags and errors. Requires Shell \
         permission."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "paths": { "type": "array", "items": { "type": "string" } },
                "kind": { "type": "string" },
                "check": { "type": "boolean" },
                "timeout_seconds": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: CodeFormatOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || code_format(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("code.format task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::CodeAnalysis
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}
