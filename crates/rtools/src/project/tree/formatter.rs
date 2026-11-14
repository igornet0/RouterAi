//! Text rendering (Tree-TZ §7.1).

use unicode_width::UnicodeWidthStr;

use super::report::{SkippedReason, TreeNode, TreeReport};

pub fn format_text(report: &TreeReport) -> String {
    let mut out = String::new();

    if report.options.summary {
        out.push_str(&format!("{}\n\n", report.root_node.name));
        write_statistics(&mut out, report);
        return out;
    }

    out.push_str(&format!("{}\n", report.root_node.name));
    format_children(&report.root_node, "", &mut out);

    out.push('\n');
    out.push_str("────────────────────────────────────────────────────\n");
    write_statistics(&mut out, report);
    out
}

fn write_statistics(out: &mut String, report: &TreeReport) {
    out.push_str("PROJECT STATISTICS\n\n");
    let s = &report.statistics;

    out.push_str(&format!("Directories:       {}\n", s.directories));
    out.push_str(&format!("Files:             {}\n", s.files));
    out.push_str(&format!("Skipped files:     {}\n", s.skipped_files));
    out.push_str(&format!("Total LOC:         {}\n", s.total_lines));
    out.push_str(&format!("Non-empty LOC:     {}\n", s.non_empty_lines));
    out.push_str(&format!("Code LOC:          {}\n", s.code_lines));
    out.push_str(&format!("Comment LOC:       {}\n", s.comment_lines));
    out.push_str(&format!("Blank LOC:         {}\n", s.blank_lines));
    out.push_str(&format!("Total tokens:      {}\n", s.total_tokens));
    out.push_str(&format!("Total size:        {}\n", s.size_human()));
    out.push_str(&format!(
        "Tokenizer:         {}{}\n",
        report.tokenizer.name,
        if report.tokenizer.approximate {
            " (approx)"
        } else {
            ""
        }
    ));
    out.push_str(&format!("Truncated:         {}\n", report.truncated));
    if report.omitted_nodes > 0 {
        out.push_str(&format!("Omitted nodes:     {}\n", report.omitted_nodes));
    }
    out.push_str("────────────────────────────────────────────────────\n");
}

fn format_children(node: &TreeNode, prefix: &str, out: &mut String) {
    for (index, child) in node.children.iter().enumerate() {
        let last = index == node.children.len() - 1;
        let connector = if last { "└── " } else { "├── " };

        out.push_str(prefix);
        out.push_str(connector);
        out.push_str(&render_line(child));
        out.push('\n');

        if child.is_directory && !child.children.is_empty() {
            let next = format!("{}{}", prefix, if last { "    " } else { "│   " });
            format_children(child, &next, out);
        }
    }
}

fn render_line(node: &TreeNode) -> String {
    let suffix = if node.is_directory { "/" } else { "" };
    let display = format!("{}{}", node.name, suffix);
    let pad = 30usize.saturating_sub(UnicodeWidthStr::width(display.as_str()));
    let padded = format!("{}{}", display, " ".repeat(pad));

    if let Some(reason) = node.skipped {
        let tag = match reason {
            SkippedReason::Binary => "binary",
            SkippedReason::InvalidUtf8 => "invalid_utf8",
            SkippedReason::TooLarge => "too_large",
            SkippedReason::Symlink => "symlink",
            SkippedReason::PermissionDenied => "permission_denied",
            SkippedReason::Other => "other",
        };
        return format!("{}[skipped: {}]", padded, tag);
    }

    if node.is_directory {
        if node.truncated {
            format!(
                "{}[LOC: {} | TOK: {} | truncated]",
                padded, node.lines, node.tokens
            )
        } else {
            format!("{}[LOC: {} | TOK: {}]", padded, node.lines, node.tokens)
        }
    } else {
        format!(
            "{}[LOC: {:>6} | TOK: {:>8} | SIZE: {:>8} B]",
            padded, node.lines, node.tokens, node.size_bytes
        )
    }
}
