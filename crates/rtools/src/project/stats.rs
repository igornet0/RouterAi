//! `project.stats` — language distribution, empty dirs, large files, high LOC.
//!
//! Walks the tree via `filesystem.tree::scan` (summary=false) and aggregates
//! per-extension statistics on top of the per-file node data.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::report::{TreeNode, TreeOptions};
use crate::filesystem::tree::scan as tree_scan;
use crate::filesystem::tree::TokenizerKind;
use crate::security::WorkspaceSecurity;

use super::error::ProjectError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectStatsOptions {
    pub path: String,
    pub max_depth: Option<u64>,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
    pub large_file_threshold: u64,
    pub high_loc_threshold: u64,
}

impl Default for ProjectStatsOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            max_depth: None,
            include_hidden: false,
            respect_gitignore: true,
            large_file_threshold: 1_048_576,
            high_loc_threshold: 1000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageStat {
    pub name: String,
    pub files: u64,
    pub loc: u64,
    pub tokens: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeFile {
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HighLocFile {
    pub path: String,
    pub lines: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectStatsReport {
    pub languages: Vec<LanguageStat>,
    pub empty_dirs: Vec<String>,
    pub large_files: Vec<LargeFile>,
    pub high_loc_files: Vec<HighLocFile>,
}

pub fn stats(
    ctx: &ToolContext,
    options: ProjectStatsOptions,
) -> Result<ProjectStatsReport, ProjectError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;

    let tree_options = TreeOptions {
        max_depth: options.max_depth,
        include_hidden: options.include_hidden,
        respect_gitignore: options.respect_gitignore,
        tokenizer: TokenizerKind::default(),
        summary: false,
        ..TreeOptions::default()
    };

    let report = tree_scan(&root, tree_options).map_err(ProjectError::Tree)?;

    let mut languages: BTreeMap<String, LanguageStat> = BTreeMap::new();
    let mut empty_dirs: Vec<String> = Vec::new();
    let mut large_files: Vec<LargeFile> = Vec::new();
    let mut high_loc_files: Vec<HighLocFile> = Vec::new();

    walk(&report.root_node, &mut |node| {
        if node.path == "." {
            return;
        }
        if node.is_directory {
            if node.children.is_empty() {
                empty_dirs.push(node.path.clone());
            }
            return;
        }
        if node.skipped.is_some() {
            return;
        }
        let ext = node
            .name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        if ext.is_empty() {
            return;
        }
        let lang = ext_to_language(&ext);
        let entry = languages
            .entry(lang.to_string())
            .or_insert_with(|| LanguageStat {
                name: lang.to_string(),
                files: 0,
                loc: 0,
                tokens: 0,
                bytes: 0,
            });
        entry.files += 1;
        entry.loc += node.lines;
        entry.tokens += node.tokens;
        entry.bytes += node.size_bytes;
        if options.large_file_threshold > 0 && node.size_bytes >= options.large_file_threshold {
            large_files.push(LargeFile {
                path: node.path.clone(),
                size: node.size_bytes,
            });
        }
        if options.high_loc_threshold > 0 && node.lines >= options.high_loc_threshold {
            high_loc_files.push(HighLocFile {
                path: node.path.clone(),
                lines: node.lines,
            });
        }
    });

    let mut languages: Vec<LanguageStat> = languages.into_values().collect();
    languages.sort_by(|a, b| b.loc.cmp(&a.loc).then_with(|| a.name.cmp(&b.name)));
    large_files.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    high_loc_files.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.path.cmp(&b.path)));
    empty_dirs.sort();

    Ok(ProjectStatsReport {
        languages,
        empty_dirs,
        large_files,
        high_loc_files,
    })
}

pub fn format_text(report: &ProjectStatsReport) -> String {
    let mut out = String::new();
    out.push_str("Languages:\n");
    if report.languages.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for l in &report.languages {
            out.push_str(&format!(
                "  {}: {} files, {} LOC, {} tokens, {} bytes\n",
                l.name, l.files, l.loc, l.tokens, l.bytes
            ));
        }
    }
    if !report.empty_dirs.is_empty() {
        out.push_str("Empty directories:\n");
        for d in &report.empty_dirs {
            out.push_str(&format!("  {d}\n"));
        }
    }
    if !report.large_files.is_empty() {
        out.push_str("Large files:\n");
        for f in &report.large_files {
            out.push_str(&format!("  {} ({} bytes)\n", f.path, f.size));
        }
    }
    if !report.high_loc_files.is_empty() {
        out.push_str("High-LOC files:\n");
        for f in &report.high_loc_files {
            out.push_str(&format!("  {} ({} lines)\n", f.path, f.lines));
        }
    }
    out
}

fn walk(node: &TreeNode, f: &mut dyn FnMut(&TreeNode)) {
    f(node);
    for child in &node.children {
        walk(child, f);
    }
}

fn ext_to_language(ext: &str) -> &'static str {
    match ext {
        "rs" => "rust",
        "py" => "python",
        "js" | "mjs" | "cjs" => "javascript",
        "ts" | "tsx" => "typescript",
        "jsx" => "javascript",
        "go" => "go",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "cs" => "csharp",
        "rb" => "ruby",
        "php" => "php",
        "swift" => "swift",
        "scala" => "scala",
        "sh" | "bash" | "zsh" => "shell",
        "sql" => "sql",
        "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "md" | "markdown" => "markdown",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "json" => "json",
        _ => "other",
    }
}
