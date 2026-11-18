//! `AgentTool` implementations for `project.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::anomalies::{anomalies, ProjectAnomaliesOptions};
use super::dependencies::{dependencies, ProjectDependenciesOptions};
use super::detect::{detect, ProjectDetectOptions};
use super::scan::{scan as project_scan, ProjectScanOptions};
use super::stats::{stats, ProjectStatsOptions};
use super::structure::{structure, ProjectStructureOptions};

pub struct ScanTool;
pub struct StatsTool;
pub struct AnomaliesTool;
pub struct DetectTool;
pub struct StructureTool;
pub struct DependenciesTool;

#[async_trait]
impl AgentTool for ScanTool {
    fn name(&self) -> &'static str {
        "project.scan"
    }
    fn description(&self) -> &'static str {
        "Lightweight project scan. Returns a TreeReport-shaped JSON object \
         with `root_node.children = []`, `max_depth = 1` by default, and \
         `summary = true`. Use `filesystem.tree` if you need per-file nodes."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "exclude": { "type": "array", "items": { "type": "string" } },
                "include": { "type": "array", "items": { "type": "string" } },
                "max_depth": { "type": ["integer", "null"], "minimum": 0 },
                "include_hidden": { "type": "boolean" },
                "respect_gitignore": { "type": "boolean" },
                "max_file_size": { "type": "integer", "minimum": 0 },
                "tokenizer": {
                    "type": "string",
                    "enum": ["approx", "cl100k_base", "o200k_base"]
                }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ProjectScanOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || project_scan(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("project.scan task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for StatsTool {
    fn name(&self) -> &'static str {
        "project.stats"
    }
    fn description(&self) -> &'static str {
        "Language distribution, empty directories, large files and high-LOC \
         files for the project."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "max_depth": { "type": ["integer", "null"], "minimum": 0 },
                "include_hidden": { "type": "boolean" },
                "respect_gitignore": { "type": "boolean" },
                "large_file_threshold": { "type": "integer", "minimum": 0 },
                "high_loc_threshold": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ProjectStatsOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || stats(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("project.stats task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for AnomaliesTool {
    fn name(&self) -> &'static str {
        "project.anomalies"
    }
    fn description(&self) -> &'static str {
        "Empty files, duplicate content, long lines, TODO/FIXME/HACK \
         comments, and files missing a trailing newline."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "max_depth": { "type": ["integer", "null"], "minimum": 0 },
                "include_hidden": { "type": "boolean" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ProjectAnomaliesOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || anomalies(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("project.anomalies task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for DetectTool {
    fn name(&self) -> &'static str {
        "project.detect"
    }
    fn description(&self) -> &'static str {
        "Detect project kinds (rust/node/python/go/java/php), frameworks, \
         build systems, entry points, test/lint/format tooling."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "max_depth": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ProjectDetectOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || detect(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("project.detect task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for StructureTool {
    fn name(&self) -> &'static str {
        "project.structure"
    }
    fn description(&self) -> &'static str {
        "Classify top-level entries into source/tests/docs/config/ci buckets; \
         optionally include a Rust `mod` graph."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "max_depth": { "type": "integer", "minimum": 0 },
                "rust_modules": { "type": "boolean" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ProjectStructureOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || structure(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("project.structure task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

#[async_trait]
impl AgentTool for DependenciesTool {
    fn name(&self) -> &'static str {
        "project.dependencies"
    }
    fn description(&self) -> &'static str {
        "Parse direct dependencies from Cargo.toml / package.json / \
         pyproject.toml / requirements.txt. Optional workspace-member graph \
         and cycle detection."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "kind": {
                    "type": "string",
                    "enum": ["auto", "rust", "node", "python"]
                },
                "with_graph": { "type": "boolean" },
                "with_cycles": { "type": "boolean" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ProjectDependenciesOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || dependencies(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("project.dependencies task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Project
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}
