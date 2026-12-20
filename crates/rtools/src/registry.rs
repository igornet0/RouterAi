use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::context::ToolContext;

/// Result of a tool operation.
pub type ToolResult<T> = std::result::Result<T, ToolError>;

/// Permission flags for tools (unified with `routerai-security`).
pub use routerai_security::Permission;
/// Set of permissions (unified with `routerai-security`).
pub use routerai_security::Permissions;

/// Tool category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    Filesystem,
    Execution,
    Git,
    Project,
    Search,
    CodeAnalysis,
    Diagnostics,
    Custom,
}

/// Tool execution errors.
#[derive(Debug, Error)]
pub enum ToolError {
    #[error("Tool not found: {0}")]
    NotFound(String),

    #[error("Invalid arguments: {0}")]
    InvalidArguments(String),

    #[error("Permission denied: {0}")]
    PermissionDenied(String),

    #[error("Execution failed: {0}")]
    Execution(String),
}

/// Executable tool interface.
#[async_trait]
pub trait AgentTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn schema(&self) -> Value;
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value>;
    fn category(&self) -> ToolCategory {
        ToolCategory::Custom
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::none()
    }
}

/// Registry of available tools.
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn AgentTool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: HashMap::new(),
        }
    }

    pub fn register<T: AgentTool + 'static>(&mut self, tool: T) {
        self.tools.insert(tool.name().to_string(), Arc::new(tool));
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn AgentTool>> {
        self.tools.get(name).cloned()
    }

    pub fn list(&self) -> Vec<String> {
        let mut names: Vec<String> = self.tools.keys().cloned().collect();
        names.sort();
        names
    }

    pub async fn execute(
        &self,
        name: &str,
        input: Value,
        context: &ToolContext,
    ) -> ToolResult<Value> {
        let tool = self
            .get(name)
            .ok_or_else(|| ToolError::NotFound(name.to_string()))?;

        if let Some(p) = context.permissions() {
            let required = tool.required_permissions();
            if !p.is_superset_of(&required) {
                return Err(ToolError::PermissionDenied(format!(
                    "tool {:?} requires {:?}",
                    tool.name(),
                    required
                )));
            }
        }

        tool.execute(input, context).await
    }
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}
