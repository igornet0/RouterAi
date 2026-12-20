//! `AgentTool` implementations for `git.*`.

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::blame::{git_blame, GitBlameOptions};
use super::branch::{git_branch, GitBranchOptions};
use super::changes::{git_changes, GitChangesOptions};
use super::commit::{git_commit, GitCommitOptions};
use super::diff::{git_diff, GitDiffOptions};
use super::log::{git_log, GitLogOptions};
use super::ops::{
    git_add, git_checkout, git_show, GitAddOptions, GitCheckoutOptions, GitShowOptions,
};
use super::status::{git_status, GitStatusOptions};

pub struct StatusTool;

#[async_trait]
impl AgentTool for StatusTool {
    fn name(&self) -> &'static str {
        "git.status"
    }
    fn description(&self) -> &'static str {
        "Working-tree status of a git repository: branch, ahead/behind, clean flag, staged/unstaged/untracked entries."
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
        let opts: GitStatusOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_status(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.status task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct DiffTool;

#[async_trait]
impl AgentTool for DiffTool {
    fn name(&self) -> &'static str {
        "git.diff"
    }
    fn description(&self) -> &'static str {
        "Unified diff of a git working tree. Supports staged, base ref, head ref, and a single-file filter."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "staged": { "type": "boolean" },
                "base": { "type": "string" },
                "head": { "type": "string" },
                "file": { "type": "string" },
                "max_bytes": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitDiffOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_diff(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.diff task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct LogTool;

#[async_trait]
impl AgentTool for LogTool {
    fn name(&self) -> &'static str {
        "git.log"
    }
    fn description(&self) -> &'static str {
        "Commit history: hash, author, email, timestamp, message, parents."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "limit": { "type": "integer", "minimum": 0 },
                "since": { "type": "integer" },
                "until": { "type": "integer" },
                "author": { "type": "string" },
                "message_pattern": { "type": "string" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitLogOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_log(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.log task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct BlameTool;

#[async_trait]
impl AgentTool for BlameTool {
    fn name(&self) -> &'static str {
        "git.blame"
    }
    fn description(&self) -> &'static str {
        "Per-line authorship for a file. Optional start_line / end_line range."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "start_line": { "type": "integer", "minimum": 1 },
                "end_line": { "type": "integer", "minimum": 1 }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitBlameOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_blame(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.blame task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct BranchTool;

#[async_trait]
impl AgentTool for BranchTool {
    fn name(&self) -> &'static str {
        "git.branch"
    }
    fn description(&self) -> &'static str {
        "List branches with current marker and ahead/behind where available."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "name": { "type": "string" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitBranchOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_branch(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.branch task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct ChangesTool;

#[async_trait]
impl AgentTool for ChangesTool {
    fn name(&self) -> &'static str {
        "git.changes"
    }
    fn description(&self) -> &'static str {
        "Aggregated working-tree change report for commit-message generation: branch, \
         staged/unstaged/untracked paths, per-file additions & deletions, and unified \
         patches (index vs HEAD and workdir vs index) with byte-budget truncation. \
         `summary_only=true` skips patch bodies."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "max_bytes": { "type": "integer", "minimum": 0 },
                "summary_only": { "type": "boolean" }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitChangesOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_changes(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.changes task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct CommitTool;

#[async_trait]
impl AgentTool for CommitTool {
    fn name(&self) -> &'static str {
        "git.commit"
    }
    fn description(&self) -> &'static str {
        "Create a git commit from already-staged files. Requires GitWrite permission. \
         When `files` is empty, commits the full index and reports the differing paths. \
         `dry_run=true` previews without mutating the repository."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "message": { "type": "string" },
                "files": { "type": "array", "items": { "type": "string" } },
                "dry_run": { "type": "boolean" }
            },
            "required": ["message"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitCommitOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_commit(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.commit task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::git_write()
    }
}

pub struct AddTool;

#[async_trait]
impl AgentTool for AddTool {
    fn name(&self) -> &'static str {
        "git.add"
    }
    fn description(&self) -> &'static str {
        "Stage one or more workspace files in the git index. Requires GitWrite permission. \
         Secret files and paths outside the workspace are rejected."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "files": { "type": "array", "items": { "type": "string" }, "minItems": 1 }
            },
            "required": ["files"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitAddOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_add(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.add task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::git_write()
    }
}

pub struct ShowTool;

#[async_trait]
impl AgentTool for ShowTool {
    fn name(&self) -> &'static str {
        "git.show"
    }
    fn description(&self) -> &'static str {
        "Show a commit (metadata, changed files, patch) or a file at a revision. \
         `ref` defaults to HEAD; pass `file` to return the blob content at that revision."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "ref": { "type": "string", "default": "HEAD" },
                "file": { "type": "string" },
                "max_bytes": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitShowOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_show(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.show task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

pub struct CheckoutTool;

#[async_trait]
impl AgentTool for CheckoutTool {
    fn name(&self) -> &'static str {
        "git.checkout"
    }
    fn description(&self) -> &'static str {
        "Switch to an existing branch (or commit) or create a new branch with `create=true`. \
         Requires GitWrite permission. Refuses to switch when the working tree has \
         uncommitted changes unless `force=true`."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "branch": { "type": "string" },
                "create": { "type": "boolean", "default": false },
                "start_point": { "type": "string" },
                "force": { "type": "boolean", "default": false }
            },
            "required": ["branch"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: GitCheckoutOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || git_checkout(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("git.checkout task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Git
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::git_write()
    }
}
