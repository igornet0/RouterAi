//! CSV rendering (Tree-TZ §7.3).

use std::io::Write;

use csv::Writer;

use super::report::{SkippedReason, TreeError, TreeNode, TreeReport};

const HEADER: [&str; 11] = [
    "path",
    "depth",
    "type",
    "size_bytes",
    "lines",
    "non_empty_lines",
    "code_lines",
    "comment_lines",
    "blank_lines",
    "tokens",
    "skipped_reason",
];

pub fn format(report: &TreeReport) -> Result<String, TreeError> {
    let mut buf: Vec<u8> = Vec::new();
    write(report, &mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

pub fn write(report: &TreeReport, out: &mut dyn Write) -> Result<(), TreeError> {
    let mut w = Writer::from_writer(&mut *out);
    w.write_record(HEADER)?;

    if report.options.summary {
        let s = &report.statistics;
        let row: [String; 11] = [
            ".".to_string(),
            "0".to_string(),
            "summary".to_string(),
            s.total_bytes.to_string(),
            s.total_lines.to_string(),
            s.non_empty_lines.to_string(),
            s.code_lines.to_string(),
            s.comment_lines.to_string(),
            s.blank_lines.to_string(),
            s.total_tokens.to_string(),
            String::new(),
        ];
        w.write_record(row.iter().map(|v| v.as_bytes()))?;
    } else {
        write_node(&mut w, &report.root_node, 0)?;
    }

    w.flush()?;
    Ok(())
}

fn write_node(
    w: &mut Writer<&mut dyn Write>,
    node: &TreeNode,
    depth: usize,
) -> Result<(), TreeError> {
    let kind = if node.is_symlink {
        "symlink"
    } else if node.is_directory {
        "directory"
    } else {
        "file"
    };
    let skipped = node.skipped.map(reason_str).unwrap_or("");
    let row: [String; 11] = [
        node.path.clone(),
        depth.to_string(),
        kind.to_string(),
        node.size_bytes.to_string(),
        node.lines.to_string(),
        node.non_empty_lines.to_string(),
        node.code_lines.to_string(),
        node.comment_lines.to_string(),
        node.blank_lines.to_string(),
        node.tokens.to_string(),
        skipped.to_string(),
    ];
    w.write_record(row.iter().map(|v| v.as_bytes()))?;
    for child in &node.children {
        write_node(w, child, depth + 1)?;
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
