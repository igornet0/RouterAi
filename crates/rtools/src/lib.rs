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
pub mod terminal;

pub use context::ToolContext;

pub use registry::{
    AgentTool, Permission, Permissions, ToolCategory, ToolError, ToolRegistry, ToolResult,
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
/// P9 (Phase 4): `fs.copy`, `fs.move`, `fs.stat`, `fs.edit`, `fs.tree`,
/// `fs.search`, `fs.find`; `git.add`, `git.show`, `git.checkout`;
/// `terminal.start`, `terminal.read`, `terminal.write`, `terminal.stop`,
/// `terminal.list`, `terminal.execute`.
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
    // Phase 6: optional LSP diagnostics (configured via ROUTERAI_LSP_SERVERS).
    registry.register(crate::diagnostics::agent::LspTool);

    // Phase 4 — contextual IDE tools
    registry.register(crate::filesystem::ops::CopyTool);
    registry.register(crate::filesystem::ops::MoveTool);
    registry.register(crate::filesystem::ops::StatTool);
    registry.register(crate::filesystem::ops::EditTool);
    registry.register(crate::filesystem::ops::TreeTool);
    registry.register(crate::filesystem::ops::SearchTool);
    registry.register(crate::filesystem::ops::FindTool);
    registry.register(crate::git::agent::AddTool);
    registry.register(crate::git::agent::ShowTool);
    registry.register(crate::git::agent::CheckoutTool);
    registry.register(crate::terminal::StartTool);
    registry.register(crate::terminal::ReadTool);
    registry.register(crate::terminal::WriteTool);
    registry.register(crate::terminal::StopTool);
    registry.register(crate::terminal::ListTool);
    registry.register(crate::terminal::ExecuteTool);
}

/// Sorted names of every tool registered by [`register_default_tools`].
pub fn default_tool_names() -> Vec<String> {
    let mut registry = ToolRegistry::new();
    register_default_tools(&mut registry);
    registry.list()
}
