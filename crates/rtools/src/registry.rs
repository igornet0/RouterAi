use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::context::ToolContext;

/// Result of a tool operation.
pub type ToolResult<T> = std::result::Result<T, ToolError>;

/// Permission flags for tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Network,
    FsRead,
    FsWrite,
    Shell,
    EventEmit,
    Ai,
    Messaging,
    GitWrite,
}

/// Set of permissions.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Permissions {
    #[serde(default)]
    pub allow: HashSet<Permission>,
}

impl Permissions {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn ai_safe() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::Ai);
        allow.insert(Permission::EventEmit);
        Self { allow }
    }

    pub fn network() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::Network);
        Self { allow }
    }

    pub fn read() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::FsRead);
        Self { allow }
    }

    pub fn write() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::FsRead);
        allow.insert(Permission::FsWrite);
        Self { allow }
    }

    pub fn shell() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::FsRead);
        allow.insert(Permission::Shell);
        Self { allow }
    }

    pub fn git_write() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::FsRead);
        allow.insert(Permission::FsWrite);
        allow.insert(Permission::GitWrite);
        Self { allow }
    }

    pub fn all() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::Network);
        allow.insert(Permission::FsRead);
        allow.insert(Permission::FsWrite);
        allow.insert(Permission::Shell);
        allow.insert(Permission::EventEmit);
        allow.insert(Permission::Ai);
        allow.insert(Permission::Messaging);
        allow.insert(Permission::GitWrite);
        Self { allow }
    }

    pub fn allows(&self, permission: Permission) -> bool {
        self.allow.contains(&permission)
    }

    pub fn extend(&mut self, other: &Permissions) {
        for p in &other.allow {
            self.allow.insert(*p);
        }
    }

    pub fn is_superset_of(&self, other: &Permissions) -> bool {
        self.allow.is_superset(&other.allow)
    }
}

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

/// Tool metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Unique identifier, e.g. `filesystem.read`.
    pub id: String,

    /// Display name.
    pub name: String,

    /// Description for AI agents.
    pub description: String,

    /// JSON Schema for input.
    pub input_schema: Value,

    /// Optional output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,

    /// Required permissions.
    #[serde(default)]
    pub permissions: Permissions,

    /// Tool category.
    pub category: ToolCategory,

    /// Tool version.
    pub version: String,
}
