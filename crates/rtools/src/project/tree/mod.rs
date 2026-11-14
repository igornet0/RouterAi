pub mod filters;
pub mod formatter;
pub mod scanner;
pub mod statistics;
pub mod tokenizer;

#[cfg(test)]
mod tests;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use scanner::{TreeNode, TreeOptions, TreeReport};
pub use statistics::ProjectStatistics;
pub use tokenizer::TokenizerKind;

/// Основная функция сканирования проекта.
pub fn scan(
    root: impl AsRef<Path>,
    options: TreeOptions,
) -> anyhow::Result<TreeReport> {
    scanner::scan(root.as_ref(), options)
}

/// Формирование текстового дерева.
pub fn format(report: &TreeReport) -> String {
    formatter::format_tree(report)
}

/// Формирование JSON.
pub fn format_json(report: &TreeReport) -> anyhow::Result<String> {
    Ok(serde_json::to_string_pretty(report)?)
}