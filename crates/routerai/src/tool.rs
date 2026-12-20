//! Tool registry + executor (LLM does not execute tools directly).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::agent::Agent;
use crate::ids::ToolId;
use routerai_errors::{Result, UnifiedError};
use routerai_plugin::{PluginRegistry, PluginToolContribution};

pub use routerai_security::{
    CancelSignal, Permission, Permissions, ProgressReporter, ToolCallContext,
};

/// Tool metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Id (`web.search`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Description for agents.
    pub description: String,
    /// JSON Schema input.
    pub input_schema: Value,
    /// Optional output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
    /// Required permissions.
    #[serde(default)]
    pub permissions: Permissions,
}

impl ToolDefinition {
    /// Function-calling schema offered to the model under `function_name`.
    pub fn to_model_tool(&self, function_name: impl Into<String>) -> universal_ai::Tool {
        let parameters = if self.input_schema.is_object() {
            self.input_schema.clone()
        } else {
            json!({ "type": "object" })
        };
        universal_ai::Tool::function(function_name, self.description.clone(), parameters)
    }
}

/// Runtime tool handler.
#[async_trait]
pub trait ToolHandler: Send + Sync {
    /// Execute.
    async fn call(&self, input: Value) -> Result<Value>;

    /// Execute with the per-call context (canonical workspace, session/run ids,
    /// cooperative cancellation and progress reporting).
    ///
    /// Defaults to [`ToolHandler::call`] so existing handlers keep working;
    /// contextual tools (e.g. the `rtools` adapter) override it.
    async fn call_with_context(&self, input: Value, _ctx: &ToolCallContext) -> Result<Value> {
        self.call(input).await
    }
}

/// Registry of definitions + handlers.
#[derive(Clone, Default)]
pub struct ToolRegistry {
    defs: Arc<RwLock<HashMap<String, ToolDefinition>>>,
    handlers: Arc<RwLock<HashMap<String, Arc<dyn ToolHandler>>>>,
}

impl ToolRegistry {
    /// Empty.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register.
    pub async fn register(&self, def: ToolDefinition, handler: Arc<dyn ToolHandler>) -> Result<()> {
        let id = def.id.clone();
        self.defs.write().await.insert(id.clone(), def);
        self.handlers.write().await.insert(id, handler);
        Ok(())
    }

    /// List definitions.
    pub async fn list(&self) -> Vec<ToolDefinition> {
        self.defs.read().await.values().cloned().collect()
    }

    /// Get definition.
    pub async fn get(&self, id: &str) -> Option<ToolDefinition> {
        self.defs.read().await.get(id).cloned()
    }
}

/// Executes tools with agent permission intersection.
#[derive(Clone)]
pub struct ToolExecutor {
    registry: ToolRegistry,
    /// Global deny list (kill / policy).
    global_deny: Arc<RwLock<HashSet<Permission>>>,
    /// Optional started-plugin tools, resolved dynamically at call time.
    plugins: Option<Arc<PluginRegistry>>,
    /// Optional MCP tool registry: `mcp.*` definitions are resolved dynamically
    /// so the servers that were actually connected own the visible tool set.
    mcp: Option<Arc<routerai_mcp::McpRegistry>>,
}

impl ToolExecutor {
    /// Create.
    pub fn new(registry: ToolRegistry) -> Self {
        // No permission is globally denied by default: the security policy,
        // agent permissions and the IDE approval gate decide per call. The
        // kill switch ([`ToolExecutor::deny`]) can still deny a permission at
        // runtime.
        Self {
            registry,
            global_deny: Arc::new(RwLock::new(HashSet::new())),
            plugins: None,
            mcp: None,
        }
    }

    /// Attach an MCP registry. Tools discovered from connected MCP servers
    /// (`mcp.<server>.<tool>`) are visible in [`ToolExecutor::list`] and
    /// executable through the same permission / approval pipeline as every
    /// other tool.
    pub fn with_mcp(mut self, mcp: Arc<routerai_mcp::McpRegistry>) -> Self {
        self.mcp = Some(mcp);
        self
    }

    /// Attached MCP registry, if any.
    pub fn mcp(&self) -> Option<&Arc<routerai_mcp::McpRegistry>> {
        self.mcp.as_ref()
    }

    /// Attach a plugin registry. Tools from started plugins are visible without
    /// copying them into the static registry, so lifecycle changes take effect
    /// immediately.
    pub fn with_plugins(mut self, plugins: Arc<PluginRegistry>) -> Self {
        self.plugins = Some(plugins);
        self
    }

    /// Attached plugin registry, if any.
    pub fn plugins(&self) -> Option<&Arc<PluginRegistry>> {
        self.plugins.as_ref()
    }

    pub(crate) async fn definition(&self, tool_id: &str) -> Option<ToolDefinition> {
        if let Some(def) = self.registry.get(tool_id).await {
            return Some(def);
        }
        if let Some(mcp) = &self.mcp {
            if tool_id.starts_with(routerai_mcp::MCP_TOOL_PREFIX) {
                let specs = mcp.tool_specs().await;
                if let Some(spec) = specs.into_iter().find(|spec| spec.tool_id == tool_id) {
                    return Some(definition_from_mcp(spec));
                }
            }
        }
        let plugins = self.plugins.as_ref()?;
        let (_, contribution) = plugins.find_tool(tool_id).await?;
        Some(definition_from_plugin(contribution))
    }

    /// Definitions visible to this executor (static + started plugins +
    /// connected MCP tools).
    pub async fn list(&self) -> Vec<ToolDefinition> {
        let mut defs = self.registry.list().await;
        if let Some(plugins) = &self.plugins {
            for (_, tool) in plugins.tools().await {
                defs.push(definition_from_plugin(tool));
            }
        }
        if let Some(mcp) = &self.mcp {
            for spec in mcp.tool_specs().await {
                defs.push(definition_from_mcp(spec));
            }
        }
        defs.sort_by(|a, b| a.id.cmp(&b.id));
        defs
    }

    /// Borrow registry.
    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// Kill switch: deny a permission globally.
    pub async fn deny(&self, p: Permission) {
        self.global_deny.write().await.insert(p);
    }

    /// Execute an operator-configured tool action (handler / schedule).
    ///
    /// `agent_allowed_tools` empty means unrestricted, so this must not be used for
    /// model-requested calls — agent runs go through [`ToolExecutor::execute_for_agent`].
    pub async fn execute(
        &self,
        tool_id: &str,
        input: Value,
        agent_allowed_tools: &[String],
    ) -> Result<Value> {
        if !agent_allowed_tools.is_empty() && !agent_allowed_tools.iter().any(|t| t == tool_id) {
            return Err(UnifiedError::permission_denied(format!(
                "tool {tool_id} not in agent allow-list"
            )));
        }
        let def = self
            .definition(tool_id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("tool {tool_id}")))?;
        self.check_global_deny(&def).await?;
        self.call_handler_with_context(tool_id, input, &ToolCallContext::default())
            .await
    }

    /// Resolve a tool for an agent under its policy: the tool must be on the agent's
    /// allow-list (an empty list grants no tools), registered, not globally denied,
    /// and every permission it requires must be granted to the agent.
    pub async fn authorize_for_agent(
        &self,
        tool_id: &str,
        agent: &Agent,
    ) -> Result<ToolDefinition> {
        if !agent.tools.iter().any(|t| t == tool_id) {
            return Err(UnifiedError::permission_denied(format!(
                "tool {tool_id} not in agent allow-list"
            )));
        }
        let def = self
            .definition(tool_id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("tool {tool_id}")))?;
        self.check_global_deny(&def).await?;
        if let Some(missing) = def
            .permissions
            .allow
            .iter()
            .find(|p| !agent.permissions.allows(**p))
        {
            return Err(UnifiedError::permission_denied(format!(
                "tool {tool_id} requires permission {missing:?} not granted to agent"
            )));
        }
        Ok(def)
    }

    /// Execute a model-requested tool call on behalf of an agent (strict policy).
    pub async fn execute_for_agent(
        &self,
        tool_id: &str,
        input: Value,
        agent: &Agent,
    ) -> Result<Value> {
        self.execute_for_agent_with_context(tool_id, input, agent, &ToolCallContext::default())
            .await
    }

    /// Execute a model-requested tool call on behalf of an agent with the
    /// per-call context (canonical workspace root, session/run ids, cancellation
    /// signal and progress reporter).
    pub async fn execute_for_agent_with_context(
        &self,
        tool_id: &str,
        input: Value,
        agent: &Agent,
        ctx: &ToolCallContext,
    ) -> Result<Value> {
        self.authorize_for_agent(tool_id, agent).await?;
        self.call_handler_with_context(tool_id, input, ctx).await
    }

    async fn check_global_deny(&self, def: &ToolDefinition) -> Result<()> {
        let deny = self.global_deny.read().await;
        if let Some(p) = def.permissions.allow.iter().find(|p| deny.contains(p)) {
            return Err(UnifiedError::permission_denied(format!(
                "permission {p:?} denied by runtime policy"
            )));
        }
        Ok(())
    }

    async fn call_handler_with_context(
        &self,
        tool_id: &str,
        input: Value,
        ctx: &ToolCallContext,
    ) -> Result<Value> {
        let handler = self.registry.handlers.read().await.get(tool_id).cloned();
        if let Some(handler) = handler {
            tracing::info!(tool_id, "executing static tool");
            return handler.call_with_context(input, ctx).await;
        }

        if let Some(mcp) = &self.mcp {
            if tool_id.starts_with(routerai_mcp::MCP_TOOL_PREFIX) {
                tracing::info!(tool_id, "executing MCP tool");
                return call_mcp_tool(mcp, tool_id, input).await;
            }
        }

        let plugins = self
            .plugins
            .as_ref()
            .ok_or_else(|| UnifiedError::not_found(format!("tool handler {tool_id}")))?;
        let (plugin_id, _) = plugins
            .find_tool(tool_id)
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("tool handler {tool_id}")))?;
        tracing::info!(tool_id, plugin_id, "executing plugin tool");
        plugins.invoke_tool(&plugin_id, tool_id, input).await
    }
}

/// Call an MCP-discovered tool through the attached registry, mapping MCP
/// failures onto the unified error model (policy denial -> permission denied,
/// timeouts -> timeout, everything else -> tool failure).
async fn call_mcp_tool(
    mcp: &Arc<routerai_mcp::McpRegistry>,
    tool_id: &str,
    input: Value,
) -> Result<Value> {
    let call = mcp.call_tool(tool_id, input);
    // MCP clients enforce their own per-request timeout; this outer bound also
    // covers the handshake/list calls that run with the same configured
    // timeout, keeping cancellation deterministic.
    let timeout = mcp
        .servers()
        .iter()
        .map(|config| config.timeout())
        .max()
        .unwrap_or_else(|| std::time::Duration::from_secs(30));
    match tokio::time::timeout(timeout.saturating_mul(2), call).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(routerai_mcp::McpError::PolicyDenied(message))) => {
            Err(UnifiedError::permission_denied(format!(
                "MCP tool {tool_id} denied by security policy: {message}"
            )))
        }
        Ok(Err(routerai_mcp::McpError::Rpc { code, message })) => Err(UnifiedError::tool_failed(
            format!("MCP tool {tool_id} failed (RPC error {code}): {message}"),
        )),
        Ok(Err(err)) => Err(UnifiedError::tool_failed(format!(
            "MCP tool {tool_id} failed: {err}"
        ))),
        Err(_) => Err(UnifiedError::timeout(format!(
            "MCP tool {tool_id} timed out"
        ))),
    }
}

fn definition_from_mcp(spec: routerai_mcp::McpToolSpec) -> ToolDefinition {
    ToolDefinition {
        id: spec.tool_id,
        name: spec.tool,
        description: spec.description,
        input_schema: spec.input_schema,
        output_schema: spec.output_schema,
        permissions: routerai_mcp::mcp_tool_permissions(),
    }
}

fn definition_from_plugin(tool: PluginToolContribution) -> ToolDefinition {
    ToolDefinition {
        id: tool.id,
        name: tool.name,
        description: tool.description,
        input_schema: tool.input_schema,
        output_schema: tool.output_schema,
        permissions: tool.permissions,
    }
}

/// Builtin core tools.
pub struct BuiltinTools;

impl BuiltinTools {
    /// Register safe builtins into a registry.
    pub async fn register_all(registry: &ToolRegistry) -> Result<()> {
        registry
            .register(
                ToolDefinition {
                    id: "event.emit".into(),
                    name: "Emit Event".into(),
                    description: "Emit a follow-up platform event".into(),
                    input_schema: json!({
                        "type": "object",
                        "properties": {
                            "event_type": { "type": "string" },
                            "payload": {}
                        },
                        "required": ["event_type"]
                    }),
                    output_schema: None,
                    permissions: Permissions::ai_safe(),
                },
                Arc::new(EventEmitTool),
            )
            .await?;

        registry
            .register(
                ToolDefinition {
                    id: "json.echo".into(),
                    name: "JSON Echo".into(),
                    description: "Return input unchanged (test helper)".into(),
                    input_schema: json!({ "type": "object" }),
                    output_schema: None,
                    permissions: Permissions::none(),
                },
                Arc::new(EchoTool),
            )
            .await?;

        registry
            .register(
                ToolDefinition {
                    id: "web.search".into(),
                    name: "Web Search".into(),
                    description: "Stub web search (returns placeholder results)".into(),
                    input_schema: json!({
                        "type": "object",
                        "properties": { "query": { "type": "string" } },
                        "required": ["query"]
                    }),
                    output_schema: None,
                    permissions: Permissions::network(),
                },
                Arc::new(WebSearchStub),
            )
            .await?;

        let _ = ToolId::new(); // keep id type used
        Ok(())
    }
}

struct EchoTool;
#[async_trait]
impl ToolHandler for EchoTool {
    async fn call(&self, input: Value) -> Result<Value> {
        Ok(input)
    }
}

struct EventEmitTool;
#[async_trait]
impl ToolHandler for EventEmitTool {
    async fn call(&self, input: Value) -> Result<Value> {
        // Actual emit is done by runtime; this returns a plan.
        Ok(json!({ "planned": input, "status": "planned" }))
    }
}

struct WebSearchStub;
#[async_trait]
impl ToolHandler for WebSearchStub {
    async fn call(&self, input: Value) -> Result<Value> {
        let q = input
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok(json!({
            "query": q,
            "results": [
                { "title": "Stub result", "url": "https://example.com", "snippet": "Placeholder" }
            ]
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn denies_unlisted_tool() {
        let reg = ToolRegistry::new();
        BuiltinTools::register_all(&reg).await.unwrap();
        let exec = ToolExecutor::new(reg);
        let err = exec
            .execute("json.echo", json!({"a": 1}), &["web.search".into()])
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::ToolPermissionDenied);
    }

    #[tokio::test]
    async fn agent_policy_is_strict() {
        let reg = ToolRegistry::new();
        BuiltinTools::register_all(&reg).await.unwrap();
        let exec = ToolExecutor::new(reg);

        // Empty allow-list grants nothing (unlike operator `execute`).
        let agent = Agent::new("a", "b");
        let err = exec
            .execute_for_agent("json.echo", json!({}), &agent)
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::ToolPermissionDenied);

        // Listed, but agent lacks the Network permission web.search needs.
        let mut agent = Agent::new("a", "b");
        agent.tools = vec!["web.search".into()];
        let err = exec
            .execute_for_agent("web.search", json!({"query": "x"}), &agent)
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::ToolPermissionDenied);

        agent.permissions.allow.insert(Permission::Network);
        let out = exec
            .execute_for_agent("web.search", json!({"query": "x"}), &agent)
            .await
            .unwrap();
        assert_eq!(out["query"], "x");
    }

    #[tokio::test]
    async fn echo_works() {
        let reg = ToolRegistry::new();
        BuiltinTools::register_all(&reg).await.unwrap();
        let exec = ToolExecutor::new(reg);
        let out = exec
            .execute("json.echo", json!({"a": 1}), &["json.echo".into()])
            .await
            .unwrap();
        assert_eq!(out["a"], 1);
    }
}
