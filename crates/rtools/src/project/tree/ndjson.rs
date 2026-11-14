//! NDJSON rendering (Tree-TZ §7.4).

use std::io::Write;

use serde_json::json;

use super::report::{SkippedReason, TreeError, TreeNode, TreeReport};

pub fn format(report: &TreeReport) -> Result<String, TreeError> {
    let mut buf: Vec<u8> = Vec::new();
    write(report, &mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn write(report: &TreeReport, out: &mut dyn Write) -> Result<(), TreeError> {
    let meta = json!({
        "type": "meta",
        "schema_version": report.schema_version,
        "root": &report.root,
        "tokenizer": &report.tokenizer,
        "options": &report.options,
    });
    writeln!(out, "{}", serde_json::to_string(&meta)?)?;

    if !report.options.summary {
        write_node(out, &report.root_node, 0)?;
    }

    let summary = json!({
        "type": "summary",
        "statistics": &report.statistics,
        "warnings": &report.warnings,
        "skipped": &report.skipped,
        "truncated": report.truncated,
        "omitted_nodes": report.omitted_nodes,
    });
    writeln!(out, "{}", serde_json::to_string(&summary)?)?;
    Ok(())
}

fn write_node(out: &mut dyn Write, node: &TreeNode, depth: usize) -> Result<(), TreeError> {
    let kind = if node.is_symlink {
        "symlink"
    } else if node.is_directory {
        "directory"
    } else {
        "file"
    };
    let skipped = node.skipped.map(reason_str);
    let rec = json!({
        "type": "node",
        "depth": depth,
        "path": &node.path,
        "name": &node.name,
        "type_kind": kind,
        "is_symlink": node.is_symlink,
        "size_bytes": node.size_bytes,
        "lines": node.lines,
        "non_empty_lines": node.non_empty_lines,
        "code_lines": node.code_lines,
        "comment_lines": node.comment_lines,
        "blank_lines": node.blank_lines,
        "tokens": node.tokens,
        "skipped": skipped,
        "truncated": node.truncated,
    });
    writeln!(out, "{}", serde_json::to_string(&rec)?)?;
    for child in &node.children {
        write_node(out, child, depth + 1)?;
    }
    Ok(())
}

fn reason_str(r: SkippedReason) -> &'static str {
    match r {
        SkippedReason::Binary => "binary",
        SkippedReason::InvalidUtf8 => "invalid_utf8",
        SkippedReason::TooLarge => "too_large",
        SkippedReason::Symlink => "symlink",
        SkippedReason::PermissionDenied => "permission_denied",
        SkippedReason::Other => "other",
    }
}
