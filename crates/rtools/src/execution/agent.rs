//! `AgentTool` implementations for `exec.*`.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{AgentTool, Permissions, ToolCategory, ToolError, ToolResult};

use super::build::{exec_build, ExecBuildOptions};
use super::check::{exec_check, ExecCheckOptions};
use super::command::{resolve_cwd, run_command, ExecCommandOptions};
use super::policy::ShellPolicy;
use super::test::{exec_test, ExecTestOptions};

fn command_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "command": { "type": "array", "items": { "type": "string" } },
            "cwd": { "type": "string", "default": "." },
            "timeout_seconds": { "type": "integer", "minimum": 0 },
            "env": { "type": "object", "additionalProperties": { "type": "string" } },
            "stdin": { "type": ["string", "null"] }
        },
        "required": ["command"]
    })
}

pub struct CommandTool;

#[async_trait]
impl AgentTool for CommandTool {
    fn name(&self) -> &'static str {
        "exec.command"
    }
    fn description(&self) -> &'static str {
        "Run a subprocess (argv form, no shell by default) under ShellPolicy: \
         allowlist (RTOOLS_ALLOW_CMDS), denylist substrings, workspace-confined cwd, \
         sanitized env, 256 KiB output caps, and timeout."
    }
    fn schema(&self) -> Value {
        command_schema()
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ExecCommandOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || run_command_tool(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("exec.command task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report)
            .map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

fn run_command_tool(
    ctx: &ToolContext,
    opts: ExecCommandOptions,
) -> Result<super::command::CommandResult, super::error::ExecError> {
    let cwd = if opts.cwd.is_empty() {
        ".".to_string()
    } else {
        opts.cwd.clone()
    };
    let cwd_abs = resolve_cwd(ctx.workspace(), &cwd)?;
    let policy = ShellPolicy::from_env();
    let timeout = Duration::from_secs(if opts.timeout_seconds == 0 {
        60
    } else {
        opts.timeout_seconds
    });
    let env: BTreeMap<String, String> = opts.env;
    run_command(
        &policy,
        ctx.workspace(),
        &cwd_abs,
        &opts.command,
        timeout,
        &env,
        opts.stdin.as_deref(),
    )
}

pub struct BuildTool;

#[async_trait]
impl AgentTool for BuildTool {
    fn name(&self) -> &'static str {
        "exec.build"
    }
    fn description(&self) -> &'static str {
        "Build the project using cargo / npm / make, auto-detected from the workspace. \
         Requires ShellPolicy allowlist."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "kind": { "type": "string" },
                "target": { "type": "string" },
                "release": { "type": "boolean" },
                "features": { "type": "array", "items": { "type": "string" } },
                "timeout_seconds": { "type": "integer", "minimum": 0 },
                "cwd": { "type": "string" },
                "env": { "type": "object", "additionalProperties": { "type": "string" } }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ExecBuildOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || {
            exec_build(&ctx, opts, &ShellPolicy::from_env())
        })
        .await
        .map_err(|e| ToolError::Execution(format!("exec.build task: {e}")))?
        .map_err(ToolError::from)?;
        serde_json::to_value(&report)
            .map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct TestTool;

#[async_trait]
impl AgentTool for TestTool {
    fn name(&self) -> &'static str {
        "exec.test"
    }
    fn description(&self) -> &'static str {
        "Run tests using cargo / pytest / npm, auto-detected. Reports passed/failed/ignored \
         counts when a summary line is parseable. Requires ShellPolicy allowlist."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "kind": { "type": "string" },
                "filter": { "type": "string" },
                "timeout_seconds": { "type": "integer", "minimum": 0 },
                "cwd": { "type": "string" },
                "env": { "type": "object", "additionalProperties": { "type": "string" } }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ExecTestOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || {
            exec_test(&ctx, opts, &ShellPolicy::from_env())
        })
        .await
        .map_err(|e| ToolError::Execution(format!("exec.test task: {e}")))?
        .map_err(ToolError::from)?;
        serde_json::to_value(&report)
            .map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}

pub struct CheckTool;

#[async_trait]
impl AgentTool for CheckTool {
    fn name(&self) -> &'static str {
        "exec.check"
    }
    fn description(&self) -> &'static str {
        "Orchestrate build / test / deps under one runner. Lint and format are \
         deferred to P8 and reported as skipped when requested."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string", "default": "." },
                "checks": { "type": "array", "items": { "type": "string" } },
                "timeout_seconds": { "type": "integer", "minimum": 0 }
            }
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: ExecCheckOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || {
            exec_check(&ctx, opts, &ShellPolicy::from_env())
        })
        .await
        .map_err(|e| ToolError::Execution(format!("exec.check task: {e}")))?
        .map_err(ToolError::from)?;
        serde_json::to_value(&report)
            .map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Execution
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::shell()
    }
}
