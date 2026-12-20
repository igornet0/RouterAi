//! `project.anomalies` — empty files, duplicate content, long lines, TODOs,
//! missing final newlines.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::context::ToolContext;
use crate::filesystem::tree::report::{TreeNode, TreeOptions};
use crate::filesystem::tree::scan as tree_scan;
use crate::filesystem::tree::TokenizerKind;
use crate::security::WorkspaceSecurity;

use super::error::ProjectError;

pub const LONG_LINE_THRESHOLD: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectAnomaliesOptions {
    pub path: String,
    pub max_depth: Option<u64>,
    pub include_hidden: bool,
}

impl Default for ProjectAnomaliesOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            max_depth: None,
            include_hidden: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub hash: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LongLine {
    pub path: String,
    pub line: u64,
    pub length: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoComment {
    pub path: String,
    pub line: u64,
    pub kind: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectAnomaliesReport {
    pub empty_files: Vec<String>,
    pub duplicate_content: Vec<DuplicateGroup>,
    pub long_lines: Vec<LongLine>,
    pub todo_comments: Vec<TodoComment>,
    pub no_final_newline: Vec<String>,
}

pub fn anomalies(
    ctx: &ToolContext,
    options: ProjectAnomaliesOptions,
) -> Result<ProjectAnomaliesReport, ProjectError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;

    let tree_options = TreeOptions {
        max_depth: options.max_depth,
        include_hidden: options.include_hidden,
        tokenizer: TokenizerKind::default(),
        summary: false,
        ..TreeOptions::default()
    };

    let report = tree_scan(&root, tree_options).map_err(ProjectError::Tree)?;

    static TODO_RE: OnceLock<Regex> = OnceLock::new();
    let todo_re = TODO_RE.get_or_init(|| {
        Regex::new(r"(?m)\b(TODO|FIXME|HACK|XXX)\b[: ]?(.*)$").expect("valid todo marker regex")
    });

    let mut report_out = ProjectAnomaliesReport::default();
    let mut by_size: HashMap<u64, Vec<TreeNode>> = HashMap::new();

    walk_files(&report.root_node, &mut |node| {
        if node.size_bytes == 0 {
            report_out.empty_files.push(node.path.clone());
            return;
        }
        by_size
            .entry(node.size_bytes)
            .or_default()
            .push(node.clone());

        let abs = ctx.workspace().join(&node.path);
        let bytes = match std::fs::read(&abs) {
            Ok(b) => b,
            Err(_) => return,
        };
        let text = match std::str::from_utf8(&bytes) {
            Ok(t) => t,
            Err(_) => return,
        };

        if !text.is_empty() && !text.ends_with('\n') {
            report_out.no_final_newline.push(node.path.clone());
        }

        for (idx, line) in text.lines().enumerate() {
            if line.len() > LONG_LINE_THRESHOLD {
                report_out.long_lines.push(LongLine {
                    path: node.path.clone(),
                    line: idx as u64 + 1,
                    length: line.len() as u64,
                });
            }
            if let Some(cap) = todo_re.captures(line) {
                let kind = cap
                    .get(1)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
                let content = cap
                    .get(2)
                    .map(|m| m.as_str().trim().to_string())
                    .unwrap_or_default();
                report_out.todo_comments.push(TodoComment {
                    path: node.path.clone(),
                    line: idx as u64 + 1,
                    kind,
                    content,
                });
            }
        }
    });

    for (_, group) in by_size.drain() {
        if group.len() < 2 {
            continue;
        }
        let mut by_hash: HashMap<String, Vec<String>> = HashMap::new();
        for node in &group {
            let abs = ctx.workspace().join(&node.path);
            let bytes = match std::fs::read(&abs) {
                Ok(b) => b,
                Err(_) => continue,
            };
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let hex = hex::encode(hasher.finalize().as_slice());
            by_hash.entry(hex).or_default().push(node.path.clone());
        }
        for (hash, paths) in by_hash.drain() {
            if paths.len() < 2 {
                continue;
            }
            let mut paths = paths;
            paths.sort();
            report_out
                .duplicate_content
                .push(DuplicateGroup { hash, paths });
        }
    }

    report_out.empty_files.sort();
    report_out.no_final_newline.sort();
    report_out
        .duplicate_content
        .sort_by(|a, b| a.paths.first().cmp(&b.paths.first()));
    report_out
        .long_lines
        .sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));
    report_out
        .todo_comments
        .sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));

    Ok(report_out)
}

pub fn format_text(report: &ProjectAnomaliesReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Empty files:              {}\n",
        report.empty_files.len()
    ));
    out.push_str(&format!(
        "Duplicate content groups: {}\n",
        report.duplicate_content.len()
    ));
    out.push_str(&format!(
        "Long lines:               {}\n",
        report.long_lines.len()
    ));
    out.push_str(&format!(
        "TODO/FIXME comments:      {}\n",
        report.todo_comments.len()
    ));
    out.push_str(&format!(
        "Missing final newline:    {}\n",
        report.no_final_newline.len()
    ));
    if !report.empty_files.is_empty() {
        out.push_str("\nEmpty files:\n");
        for p in &report.empty_files {
            out.push_str(&format!("  {p}\n"));
        }
    }
    if !report.duplicate_content.is_empty() {
        out.push_str("\nDuplicate content:\n");
        for g in &report.duplicate_content {
            out.push_str(&format!("  {} : {}\n", g.hash, g.paths.join(", ")));
        }
    }
    if !report.long_lines.is_empty() {
        out.push_str("\nLong lines:\n");
        for l in &report.long_lines {
            out.push_str(&format!("  {}:{} ({} chars)\n", l.path, l.line, l.length));
        }
    }
    if !report.todo_comments.is_empty() {
        out.push_str("\nTODO comments:\n");
        for t in &report.todo_comments {
            out.push_str(&format!(
                "  {}:{} [{}] {}\n",
                t.path, t.line, t.kind, t.content
            ));
        }
    }
    if !report.no_final_newline.is_empty() {
        out.push_str("\nMissing final newline:\n");
        for p in &report.no_final_newline {
            out.push_str(&format!("  {p}\n"));
        }
    }
    out
}

fn walk_files(node: &TreeNode, f: &mut dyn FnMut(&TreeNode)) {
    if !node.is_directory && node.skipped.is_none() && node.path != "." {
        f(node);
    }
    for child in &node.children {
        walk_files(child, f);
    }
}
