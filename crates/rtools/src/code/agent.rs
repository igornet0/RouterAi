//! `AgentTool` implementations for `code.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::diff::{code_diff, CodeDiffOptions};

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