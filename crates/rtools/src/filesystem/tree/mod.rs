pub mod agent;
pub mod csv;
pub mod filters;
pub mod formatter;
pub mod json;
pub mod ndjson;
pub mod report;
pub mod scanner;
pub mod statistics;
pub mod tokenizer;

#[cfg(test)]
mod tests;

use std::io::Write;
use std::path::Path;

pub use report::{
    FilterMatchCounts, ScanWarning, ScanWarnings, SkippedCounts, SkippedReason, TokenizerInfo,
    TreeError, TreeNode, TreeOptions, TreeReport, WarningKind, TREE_SCHEMA_VERSION,
};
pub use statistics::ProjectStatistics;
pub use tokenizer::TokenizerKind;

/// Scan a project tree
pub fn scan(root: impl AsRef<Path>, options: TreeOptions) -> Result<TreeReport, TreeError> {
    scanner::scan(root.as_ref(), options)
}

/// Backwards-compatible alias for [`format_text`].
pub fn format(report: &TreeReport) -> String {
    formatter::format_text(report)
}

/// Text rendering
pub fn format_text(report: &TreeReport) -> String {
    formatter::format_text(report)
}

/// JSON rendering. Compact by default; `pretty` only for humans.
pub fn format_json(report: &TreeReport, pretty: bool) -> Result<String, TreeError> {
    json::format(report, pretty)
}

/// CSV rendering.
pub fn format_csv(report: &TreeReport) -> Result<String, TreeError> {
    csv::format(report)
}

/// NDJSON rendering.
pub fn format_ndjson(report: &TreeReport) -> Result<String, TreeError> {
    ndjson::format(report)
}

/// Streaming JSON writer.
pub fn write_json(report: &TreeReport, pretty: bool, out: &mut dyn Write) -> Result<(), TreeError> {
    json::write(report, pretty, out)
}

/// Streaming CSV writer.
pub fn write_csv(report: &TreeReport, out: &mut dyn Write) -> Result<(), TreeError> {
    csv::write(report, out)
}

/// Streaming NDJSON writer.
pub fn write_ndjson(report: &TreeReport, out: &mut dyn Write) -> Result<(), TreeError> {
    ndjson::write(report, out)
}
