//! `AgentTool` implementations for `fs.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::delete::{delete_path, FsDeleteOptions};
use super::list::{list_files, FsListOptions};
use super::patch::{patch_file, FsPatchOptions};
use super::read::{read_file, FsReadOptions};
use super::write::{write_file, FsWriteOptions};

pub struct ReadTool;
pub struct ListTool;
pub struct WriteTool;
#[derive(Default)]
pub struct PatchTool;
pub struct DeleteTool;

#[async_trait]
impl AgentTool for ReadTool {
    fn name(&self) -> &'static str {
        "fs.read"
    }
    fn description(&self) -> &'static str {
        "Read a file within the workspace. Supports whole-file reads, byte \
         ranges (offset/limit), and line ranges (start_line/end_line, both \
         1-based inclusive). UTF-8 only; UTF-16 BOM files are rejected in \
         this version."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "start_line": { "type": ["integer", "null"], "minimum": 1 },
                "end_line": { "type": ["integer", "null"], "minimum": 1 },
                "offset": { "type": "integer", "minimum": 0 },
                "limit": { "type": "integer", "minimum": 0 },
                "encoding": {
                    "type": "string",
                    "enum": ["utf-8", "utf-16le", "utf-16be"]
                },
                "max_bytes": { "type": "integer", "minimum": 0 }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsReadOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || read_file(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.read task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for ListTool {
    fn name(&self) -> &'static str {
        "fs.list"
    }
    fn description(&self) -> &'static str {
        "List files and directories under a path. Supports recursion, depth \
         limits, glob include and regex exclude filters. Uses the same \
         filter semantics as `filesystem.tree`."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "recursive": { "type": "boolean" },
                "max_depth": { "type": ["integer", "null"], "minimum": 0 },
                "include": { "type": "array", "items": { "type": "string" } },
                "exclude": { "type": "array", "items": { "type": "string" } },
                "max_entries": { "type": "integer", "minimum": 0 },
                "include_hidden": { "type": "boolean" },
                "respect_gitignore": { "type": "boolean" },
                "with_metadata": { "type": "boolean" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsListOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || list_files(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.list task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for WriteTool {
    fn name(&self) -> &'static str {
        "fs.write"
    }
    fn description(&self) -> &'static str {
        "Write a file inside the workspace. Modes: create (fails if the file \
         exists), overwrite (atomic via temp+rename), append. With \
         create_dirs=true, missing parent directories are created inside the \
         workspace."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "content": { "type": "string" },
                "mode": {
                    "type": "string",
                    "enum": ["create", "overwrite", "append"]
                },
                "create_dirs": { "type": "boolean" }
            },
            "required": ["path", "content"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsWriteOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || write_file(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.write task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::write()
    }
}

#[async_trait]
impl AgentTool for PatchTool {
    fn name(&self) -> &'static str {
        "fs.patch"
    }
    fn description(&self) -> &'static str {
        "Apply a targeted edit to an existing file. Modes: replace \
         (old_string/new_string), line_range (replace start_line..=end_line \
         with new_content), insert (anchor or line, before/after), delete \
         (remove start_line..=end_line). When `expected_content` is set, the \
         file is read first and rejected on mismatch."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "mode": {
                    "type": "string",
                    "enum": ["replace", "line_range", "insert", "delete"]
                },
                "old_string": { "type": "string" },
                "new_string": { "type": "string" },
                "replace_all": { "type": "boolean" },
                "start_line": { "type": ["integer", "null"], "minimum": 1 },
                "end_line": { "type": ["integer", "null"], "minimum": 1 },
                "new_content": { "type": "string" },
                "anchor": { "type": "string" },
                "line": { "type": ["integer", "null"], "minimum": 1 },
                "position": { "type": "string", "enum": ["before", "after"] },
                "expected_content": { "type": "string" }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsPatchOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || patch_file(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.patch task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::write()
    }
}

#[async_trait]
impl AgentTool for DeleteTool {
    fn name(&self) -> &'static str {
        "fs.delete"
    }
    fn description(&self) -> &'static str {
        "Delete a file, symlink, empty directory, or (with recursive=true) a \
         whole tree. With preview=true, nothing is deleted — a list of \
         affected entries and their total size is returned instead. The \
         workspace root cannot be deleted."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "recursive": { "type": "boolean" },
                "missing_ok": { "type": "boolean" },
                "preview": { "type": "boolean" }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsDeleteOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || delete_path(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.delete task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::write()
    }
}
