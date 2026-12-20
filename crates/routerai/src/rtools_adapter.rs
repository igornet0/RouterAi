//! Adapter that exposes the `rtools` tool suite through the RouterAi
//! [`ToolRegistry`](crate::tool::ToolRegistry).
//!
//! Every `rtools` tool is registered as a RouterAi [`ToolDefinition`] carrying
//! the tool's JSON Schema and required [`Permissions`], backed by a
//! [`ToolHandler`] that:
//!
//! 1. validates the model-supplied arguments against the tool's JSON Schema
//!    (including union `type` arrays such as `["integer", "null"]`);
//! 2. requires a canonical workspace in the [`ToolCallContext`];
//! 3. builds an `rtools::ToolContext` with the full permission set (the
//!    RouterAi executor and the IDE approval gate enforce authorization before
//!    the handler runs), the call's cancellation signal and progress reporter;
//! 4. binds the cancellation signal for terminal sessions started by the call;
//! 5. maps `rtools::ToolError` onto the unified RouterAi error taxonomy.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use routerai_errors::{ErrorCategory, ErrorCode, ErrorSeverity, Result, UnifiedError};

use crate::tool::{ToolCallContext, ToolDefinition, ToolHandler, ToolRegistry};

/// Register every default `rtools` tool into `registry`.
///
/// Existing tools with the same id are replaced. Registration is
/// deterministic: the same tools as `rtools::default_tool_names()`.
pub async fn register_rtools_tools(registry: &ToolRegistry) -> Result<usize> {
    let mut rtools_registry = rtools::ToolRegistry::new();
    rtools::register_default_tools(&mut rtools_registry);
    let rtools_registry = Arc::new(rtools_registry);
    let names = rtools_registry.list();
    let mut count = 0usize;
    for name in names {
        let Some(tool) = rtools_registry.get(&name) else {
            continue;
        };
        let schema = tool.schema();
        let def = ToolDefinition {
            id: name.clone(),
            name: name.clone(),
            description: tool.description().to_string(),
            input_schema: schema.clone(),
            output_schema: None,
            permissions: tool.required_permissions(),
        };
        let handler = Arc::new(RtoolsToolHandler {
            tool_name: name.clone(),
            schema,
            registry: Arc::clone(&rtools_registry),
        });
        registry.register(def, handler).await?;
        count += 1;
    }
    Ok(count)
}

/// RouterAi [`ToolHandler`] backed by an `rtools` tool.
struct RtoolsToolHandler {
    tool_name: String,
    schema: Value,
    registry: Arc<rtools::ToolRegistry>,
}

#[async_trait]
impl ToolHandler for RtoolsToolHandler {
    async fn call(&self, input: Value) -> Result<Value> {
        // Legacy callers without a context get a clear error rather than a
        // panic: contextual tools require a workspace.
        let ctx = ToolCallContext::empty();
        self.call_with_context(input, &ctx).await
    }

    async fn call_with_context(&self, input: Value, ctx: &ToolCallContext) -> Result<Value> {
        validate_schema(&self.schema, &input).map_err(|message| {
            UnifiedError::new(
                ErrorCode::ToolInvalidInput,
                ErrorCategory::Tool,
                ErrorSeverity::Warning,
                format!("invalid arguments for {}: {message}", self.tool_name),
            )
            .with_context(routerai_errors::ErrorContext::new().tool_id(self.tool_name.clone()))
        })?;

        let Some(workspace) = ctx.workspace.clone() else {
            return Err(UnifiedError::new(
                ErrorCode::ToolInvalidInput,
                ErrorCategory::Tool,
                ErrorSeverity::Warning,
                format!(
                    "tool {} requires a workspace (no project root or workspace_root configured)",
                    self.tool_name
                ),
            )
            .with_context(routerai_errors::ErrorContext::new().tool_id(self.tool_name.clone())));
        };

        let rctx = rtools::ToolContext::new_with_permissions(workspace, rtools::Permissions::all())
            .map_err(|e| map_rtools_error(&self.tool_name, e))?
            .with_cancel(ctx.cancel.clone())
            .with_progress(ctx.progress.clone());

        // Defence in depth: the executor and the IDE approval gate authorize
        // the call before the handler runs, but the rtools guard (FsGuard /
        // CommandGuard / PathGuard) still enforces the workspace boundary,
        // secret-path, `.git` protection and command allow/deny policy here.
        let out = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => {
                return Err(UnifiedError::cancelled()
                    .with_context(routerai_errors::ErrorContext::new().tool_id(self.tool_name.clone())));
            }
            result = rtools::terminal::bind_run_cancel(
                ctx.cancel.clone(),
                self.registry.execute(&self.tool_name, input, &rctx),
            ) => result,
        };
        out.map_err(|e| map_rtools_error(&self.tool_name, e))
    }
}

/// Map an `rtools::ToolError` onto the unified RouterAi error taxonomy.
fn map_rtools_error(tool_name: &str, err: rtools::ToolError) -> UnifiedError {
    let ctx = routerai_errors::ErrorContext::new().tool_id(tool_name.to_string());
    match err {
        rtools::ToolError::NotFound(id) => UnifiedError::tool_not_found(id).with_context(ctx),
        rtools::ToolError::InvalidArguments(message) => UnifiedError::new(
            ErrorCode::ToolInvalidInput,
            ErrorCategory::Tool,
            ErrorSeverity::Warning,
            format!("invalid arguments for {tool_name}: {message}"),
        )
        .with_context(ctx),
        rtools::ToolError::PermissionDenied(message) => {
            UnifiedError::permission_denied(format!("tool {tool_name}: {message}"))
                .with_context(ctx)
        }
        rtools::ToolError::Execution(message) => {
            UnifiedError::tool_failed(format!("tool {tool_name} failed: {message}"))
                .with_context(ctx)
        }
    }
}

/// Validate `value` against the subset of JSON Schema used by `rtools`
/// (and other RouterAi tool definitions).
///
/// Supported keywords: `type` (string or array, including `"null"`),
/// `enum`, `required`, `properties`, `additionalProperties` (bool or schema),
/// `items`, `minItems`, `minimum`. Unknown keywords are ignored, matching
/// standard JSON Schema behaviour.
pub fn validate_schema(schema: &Value, value: &Value) -> std::result::Result<(), String> {
    validate_at(schema, value, "$")
}

fn validate_at(schema: &Value, value: &Value, path: &str) -> std::result::Result<(), String> {
    let Some(obj) = schema.as_object() else {
        // Boolean schemas: `true` accepts everything, `false` nothing.
        return match schema {
            Value::Bool(true) => Ok(()),
            Value::Bool(false) => Err(format!("{path}: value is not allowed")),
            _ => Ok(()),
        };
    };

    if let Some(types) = obj.get("type") {
        let accepted: Vec<&str> = match types {
            Value::String(s) => vec![s.as_str()],
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        if !accepted.is_empty() && !accepted.iter().any(|t| matches_type(t, value)) {
            return Err(format!(
                "{path}: expected type {}, got {}",
                accepted.join(" or "),
                json_type(value)
            ));
        }
    }

    if let Some(Value::Array(allowed)) = obj.get("enum") {
        if !allowed.iter().any(|candidate| candidate == value) {
            return Err(format!(
                "{path}: value {value} is not one of the allowed values"
            ));
        }
    }

    match value {
        Value::Object(map) => {
            if let Some(Value::Array(required)) = obj.get("required") {
                for key in required.iter().filter_map(Value::as_str) {
                    if !map.contains_key(key) {
                        return Err(format!("{path}: missing required property '{key}'"));
                    }
                }
            }
            let properties = obj.get("properties").and_then(Value::as_object);
            let additional = obj.get("additionalProperties");
            for (key, child) in map {
                let child_path = format!("{path}.{key}");
                if let Some(prop_schema) = properties.and_then(|p| p.get(key)) {
                    validate_at(prop_schema, child, &child_path)?;
                } else {
                    match additional {
                        Some(Value::Bool(false)) => {
                            return Err(format!("{path}: unknown property '{key}'"));
                        }
                        Some(Value::Object(_)) => {
                            if let Some(additional_schema) = additional {
                                validate_at(additional_schema, child, &child_path)?;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(min) = obj.get("minItems").and_then(Value::as_u64) {
                if (items.len() as u64) < min {
                    return Err(format!("{path}: expected at least {min} items"));
                }
            }
            if let Some(item_schema) = obj.get("items") {
                for (index, item) in items.iter().enumerate() {
                    validate_at(item_schema, item, &format!("{path}[{index}]"))?;
                }
            }
        }
        Value::Number(number) => {
            if let Some(min) = obj.get("minimum").and_then(Value::as_f64) {
                let Some(actual) = number.as_f64() else {
                    return Err(format!("{path}: invalid number"));
                };
                if actual < min {
                    return Err(format!("{path}: value {actual} is below minimum {min}"));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn matches_type(expected: &str, value: &Value) -> bool {
    match expected {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value.as_f64().map(|f| f.fract() == 0.0).unwrap_or(false)
        }
        _ => true,
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
