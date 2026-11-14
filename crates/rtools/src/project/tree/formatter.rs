use super::scanner::{TreeNode, TreeReport};

pub fn format_tree(report: &TreeReport) -> String {
    let mut output = String::new();

    output.push_str(&format!(
        "{}\n",
        report.root.name
    ));

    format_node(
        &report.root,
        "",
        true,
        &mut output,
    );

    output.push_str("\n");
    output.push_str("────────────────────────────────────────────────────\n");
    output.push_str("PROJECT STATISTICS\n\n");

    let stats = &report.statistics;

    output.push_str(&format!(
        "Directories:       {}\n",
        stats.directories
    ));

    output.push_str(&format!(
        "Files:             {}\n",
        stats.files
    ));

    output.push_str(&format!(
        "Total LOC:         {}\n",
        stats.total_lines
    ));

    output.push_str(&format!(
        "Non-empty LOC:     {}\n",
        stats.non_empty_lines
    ));

    output.push_str(&format!(
        "Total tokens:      {}\n",
        stats.total_tokens
    ));

    output.push_str(&format!(
        "Total size:        {}\n",
        stats.size_human()
    ));

    output.push_str("────────────────────────────────────────────────────\n");

    output
}

fn format_node(
    node: &TreeNode,
    prefix: &str,
    is_last: bool,
    output: &mut String,
) {
    for (index, child) in node.children.iter().enumerate() {
        let last = index == node.children.len() - 1;

        let connector = if last {
            "└── "
        } else {
            "├── "
        };

        let suffix = if child.is_directory {
            "/".to_string()
        } else {
            String::new()
        };

        let line = if child.is_directory {
            format!(
                "{}{}{}",
                child.name,
                suffix,
                format!(
                    " [LOC: {} | TOK: {}]",
                    child.lines,
                    child.tokens
                )
            )
        } else {
            format!(
                "{:<30} [LOC: {:>6} | TOK: {:>8} | SIZE: {:>8} B]",
                child.name,
                child.lines,
                child.tokens,
                child.size_bytes
            )
        };

        output.push_str(prefix);
        output.push_str(connector);
        output.push_str(&line);
        output.push('\n');

        if child.is_directory {
            let next_prefix = format!(
                "{}{}",
                prefix,
                if last { "    " } else { "│   " }
            );

            format_node(
                child,
                &next_prefix,
                last,
                output,
            );
        }
    }

    let _ = is_last;
}