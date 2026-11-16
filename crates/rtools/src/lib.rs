pub mod registry;
pub mod context;
pub mod security;

pub mod common;
pub mod code;
pub mod cli;
pub mod filesystem;
pub mod project;
pub mod search;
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

/// Register all default tools.
///
/// P0: `filesystem.tree`. P1: `fs.read`, `fs.list`, `search.text`, `search.files`.
/// P2: `fs.write`, `fs.patch`, `fs.delete`, `code.diff`.
pub fn register_default_tools(registry: &mut ToolRegistry) {
    // P0
    registry.register(crate::filesystem::tree::agent::TreeTool);

    // P1
    registry.register(crate::filesystem::agent::ReadTool);
    registry.register(crate::filesystem::agent::ListTool);
    registry.register(crate::search::agent::TextTool);
    registry.register(crate::search::agent::FilesTool);

    // P2
    registry.register(crate::filesystem::agent::WriteTool);
    registry.register(crate::filesystem::agent::PatchTool);
    registry.register(crate::filesystem::agent::DeleteTool);
    registry.register(crate::code::agent::DiffTool);
}