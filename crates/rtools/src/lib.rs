pub mod context;
pub mod registry;
pub mod security;

pub mod cli;
pub mod code;
pub mod common;
pub mod diagnostics;
pub mod execution;
pub mod filesystem;
pub mod git;
pub mod github;
pub mod project;
pub mod search;

pub use context::ToolContext;

pub use registry::{
    AgentTool, Permission, Permissions, ToolCategory, ToolDefinition, ToolError, ToolRegistry,
    ToolResult,
};

/// Register all default tools.
///
/// P0: `filesystem.tree`. P1: `fs.read`, `fs.list`, `search.text`, `search.files`.
/// P2: `fs.write`, `fs.patch`, `fs.delete`, `code.diff`.
/// P3: `project.scan`, `project.stats`, `project.anomalies`, `project.detect`,
///     `project.structure`, `project.dependencies`.
/// P4: `search.symbols`, `search.references` (regex MVP).
/// P5: `git.status`, `git.diff`, `git.log`, `git.blame`, `git.branch` (read-only),
///     `git.changes` (read-only aggregated change report for commit-message generation).
/// P6: `git.commit` (mutating, GitWrite).
/// P7: `exec.command`, `exec.build`, `exec.test`, `exec.check`.
/// P8: `code.analyze`, `code.lint`, `code.format`, `diagnostics.errors`,
///     `diagnostics.explain`, `diagnostics.health`.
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

    // P3
    registry.register(crate::project::agent::ScanTool);
    registry.register(crate::project::agent::StatsTool);
    registry.register(crate::project::agent::AnomaliesTool);
    registry.register(crate::project::agent::DetectTool);
    registry.register(crate::project::agent::StructureTool);
    registry.register(crate::project::agent::DependenciesTool);

    // P4
    registry.register(crate::search::agent::SymbolsTool);
    registry.register(crate::search::agent::ReferencesTool);

    // P5
    registry.register(crate::git::agent::StatusTool);
    registry.register(crate::git::agent::DiffTool);
    registry.register(crate::git::agent::LogTool);
    registry.register(crate::git::agent::BlameTool);
    registry.register(crate::git::agent::BranchTool);

    registry.register(crate::git::agent::ChangesTool);

    // P6
    registry.register(crate::git::agent::CommitTool);

    // P7
    registry.register(crate::execution::agent::CommandTool);
    registry.register(crate::execution::agent::BuildTool);
    registry.register(crate::execution::agent::TestTool);
    registry.register(crate::execution::agent::CheckTool);

    // P8
    registry.register(crate::code::agent::AnalyzeTool);
    registry.register(crate::code::agent::LintTool);
    registry.register(crate::code::agent::FormatTool);
    registry.register(crate::diagnostics::agent::ErrorsTool);
    registry.register(crate::diagnostics::agent::ExplainTool);
    registry.register(crate::diagnostics::agent::HealthTool);
}
