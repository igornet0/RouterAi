pub mod registry;
pub mod context;
pub mod security;

pub mod cli;
pub mod filesystem;
pub mod project;
pub mod execution;
pub mod git;

pub use context::ToolContext;

pub use registry::{
    AgentTool,
    Permission,
    Permissions,
    ToolCategory,
    ToolDefinition,
    ToolError,
    ToolRegistry,
    ToolResult,
};

/// Register all default tools, including `project.tree`.
pub fn register_default_tools(registry: &mut ToolRegistry) {
    registry.register(crate::project::tree::agent::TreeTool);
}