//! `AgentTool` implementation for `filesystem.tree`.

use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::report::{TreeError, TreeOptions};
use super::{scan, TokenizerKind};

#[derive(Default)]
pub struct TreeTool;

#[async_trait]
impl AgentTool for TreeTool {
    fn name(&self) -> &'static str {
        "filesystem.tree"
    }

    fn description(&self) -> &'static str {
        "Scan a directory tree under the workspace. Returns a JSON tree with per-file line \
         counts, token counts and sizes. Paths are relative to the workspace; the root node's \
         path is `.`. Symlinks are not followed by default. Hidden files are skipped by default. \
         .gitignore is respected by default. Binary, non-UTF-8, oversized and skipped entries \
         appear as nodes with an explicit skip reason. Token counts may be approximate when \
         tokenizer=approx."
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "exclude": {
                    "type": "array",
                    "items": { "type": "string" }
                },
                "include": {
                    "type": "array",
                    "items": { "type": "string" }
                },
                "depth": { "type": ["integer", "null"], "minimum": 0 },
                "tokenizer": {
                    "type": "string",
                    "enum": ["approx", "cl100k_base", "o200k_base"]
                },
                "follow_symlinks": { "type": "boolean" },
                "include_hidden": { "type": "boolean" },
                "respect_gitignore": { "type": "boolean" },
                "max_file_size": { "type": "integer", "minimum": 0 },
                "max_nodes": { "type": "integer", "minimum": 0 },
                "summary": { "type": "boolean" }
            }
        })
    }

    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let parsed = parse_input(&input, context)?;

        let report = tokio::task::spawn_blocking(move || scan(parsed.root, parsed.options))
            .await
            .map_err(|e| ToolError::Execution(format!("tree scan task failed: {e}")))?
            .map_err(map_tree_error)?;

        serde_json::to_value(&report)
            .map_err(|e| ToolError::Execution(format!("serialize report: {e}")))
    }

    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }

    fn version(&self) -> &'static str {
        "1.0.0"
    }

    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

struct ParsedInput {
    root: PathBuf,
    options: TreeOptions,
}

fn parse_input(input: &Value, context: &ToolContext) -> ToolResult<ParsedInput> {
    let obj = input
        .as_object()
        .ok_or_else(|| ToolError::InvalidArguments("input must be a JSON object".into()))?;

    // Enforce `additionalProperties: false`.
    const KNOWN_KEYS: &[&str] = &[
        "path",
        "exclude",
        "include",
        "depth",
        "tokenizer",
        "follow_symlinks",
        "include_hidden",
        "respect_gitignore",
        "max_file_size",
        "max_nodes",
        "summary",
    ];
    for key in obj.keys() {
        if !KNOWN_KEYS.contains(&key.as_str()) {
            return Err(ToolError::InvalidArguments(format!(
                "unknown field {key:?}; allowed: {KNOWN_KEYS:?}"
            )));
        }
    }

    let workspace = context.workspace().to_path_buf();

    let rel = match obj.get("path") {
        None => ".",
        Some(v) => v
            .as_str()
            .ok_or_else(|| ToolError::InvalidArguments("path must be a string".into()))?,
    };

    let candidate = workspace.join(rel);
    let root = candidate
        .canonicalize()
        .map_err(|e| ToolError::InvalidArguments(format!("invalid path {rel:?}: {e}")))?;
    if !root.starts_with(&workspace) {
        return Err(ToolError::PermissionDenied(format!(
            "path {rel:?} escapes the workspace"
        )));
    }

    let mut options = TreeOptions::default();

    if let Some(arr) = obj.get("exclude").and_then(|v| v.as_array()) {
        options.excludes = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
    }
    if let Some(arr) = obj.get("include").and_then(|v| v.as_array()) {
        options.includes = arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
    }
    if let Some(d) = obj.get("depth") {
        if d.is_null() {
            options.max_depth = None;
        } else if let Some(n) = d.as_u64() {
            options.max_depth = Some(n);
        } else {
            return Err(ToolError::InvalidArguments(
                "depth must be a non-negative integer or null".into(),
            ));
        }
    }
    if let Some(t) = obj.get("tokenizer").and_then(|v| v.as_str()) {
        options.tokenizer = t.parse::<TokenizerKind>().map_err(|_| {
            ToolError::InvalidArguments(format!(
                "invalid tokenizer {t:?}; expected approx|cl100k_base|o200k_base"
            ))
        })?;
    }
    if let Some(b) = obj.get("follow_symlinks").and_then(|v| v.as_bool()) {
        options.follow_symlinks = b;
    }
    if let Some(b) = obj.get("include_hidden").and_then(|v| v.as_bool()) {
        options.include_hidden = b;
    }
    if let Some(b) = obj.get("respect_gitignore").and_then(|v| v.as_bool()) {
        options.respect_gitignore = b;
    }
    if let Some(n) = obj.get("max_file_size").and_then(|v| v.as_u64()) {
        options.max_file_size = n;
    }
    if let Some(n) = obj.get("max_nodes").and_then(|v| v.as_u64()) {
        options.max_nodes = n;
    }
    if let Some(b) = obj.get("summary").and_then(|v| v.as_bool()) {
        options.summary = b;
    }

    Ok(ParsedInput { root, options })
}

fn map_tree_error(e: TreeError) -> ToolError {
    match e {
        TreeError::NotFound { path } => {
            ToolError::InvalidArguments(format!("path not found: {path}"))
        }
        TreeError::NotADirectory { path } => {
            ToolError::InvalidArguments(format!("not a directory: {path}"))
        }
        TreeError::RootUnreadable { path, source } => {
            ToolError::Execution(format!("root unreadable {path}: {source}"))
        }
        TreeError::InvalidExclude { pattern, source } => {
            ToolError::InvalidArguments(format!("invalid exclude {pattern:?}: {source}"))
        }
        TreeError::InvalidInclude { pattern, source } => {
            ToolError::InvalidArguments(format!("invalid include {pattern:?}: {source}"))
        }
        TreeError::InvalidTokenizer(s) => {
            ToolError::InvalidArguments(format!("invalid tokenizer {s:?}"))
        }
        TreeError::InvalidMaxFileSize(s) => {
            ToolError::InvalidArguments(format!("invalid max_file_size {s:?}"))
        }
        TreeError::InvalidMaxNodes(s) => {
            ToolError::InvalidArguments(format!("invalid max_nodes {s:?}"))
        }
        TreeError::Output(e) => ToolError::Execution(format!("output: {e}")),
        TreeError::Json(e) => ToolError::Execution(format!("json: {e}")),
        TreeError::Csv(e) => ToolError::Execution(format!("csv: {e}")),
    }
}
