//! `project.scan` — lightweight tree scan (aggregates + top-level entries).
//!
//! Wraps `filesystem.tree::scan` with `summary = true` and `max_depth = Some(1)`
//! by default. The full, node-level scan lives in `filesystem.tree` (tool id
//! `filesystem.tree`); `project.scan` is a lighter alternative for agents that
//! only need aggregate statistics.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::report::{TreeNode, TreeOptions, TreeReport};
use crate::filesystem::tree::scan as tree_scan;
use crate::filesystem::tree::TokenizerKind;
use crate::security::WorkspaceSecurity;

use super::error::ProjectError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectScanOptions {
    pub path: String,
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    pub max_depth: Option<u64>,
    pub include_hidden: bool,
    pub respect_gitignore: bool,
    pub max_file_size: u64,
    pub tokenizer: TokenizerKind,
}

impl Default for ProjectScanOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            exclude: Vec::new(),
            include: Vec::new(),
            max_depth: Some(1),
            include_hidden: false,
            respect_gitignore: true,
            max_file_size: 2 * 1024 * 1024,
            tokenizer: TokenizerKind::default(),
        }
    }
}

pub fn scan(ctx: &ToolContext, options: ProjectScanOptions) -> Result<TreeReport, ProjectError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;

    let mut tree_options = TreeOptions::default();
    if !options.exclude.is_empty() {
        tree_options.excludes = options.exclude;
    }
    tree_options.includes = options.include;
    tree_options.max_depth = options.max_depth.or(Some(1));
    tree_options.tokenizer = options.tokenizer;
    tree_options.include_hidden = options.include_hidden;
    tree_options.respect_gitignore = options.respect_gitignore;
    if options.max_file_size > 0 {
        tree_options.max_file_size = options.max_file_size;
    }
    // `project.scan` is documented as "aggregates + top-level entries", so it
    // keeps the top-level children in `root_node` (BUG-10) even though the
    // underlying `tree` summary mode omits the whole tree. `summary` is reset
    // below so the report carries the real tree flag.
    tree_options.summary = false;

    let mut report = tree_scan(&root, tree_options).map_err(ProjectError::Tree)?;
    // Keep only the top-level entries in `root_node`; everything below is
    // already folded into each entry's aggregates and into `statistics`.
    let mut omitted = report.omitted_nodes;
    for child in &mut report.root_node.children {
        let descendants = count_descendants(child);
        if descendants > 0 {
            child.children.clear();
            omitted += descendants;
        }
    }
    report.omitted_nodes = omitted;
    report.options.summary = true;
    Ok(report)
}

fn count_descendants(node: &TreeNode) -> u64 {
    node.children.iter().map(|c| 1 + count_descendants(c)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_project_summary_includes_top_level_dirs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("alpha/sub")).unwrap();
        std::fs::create_dir_all(dir.path().join("beta")).unwrap();
        std::fs::write(dir.path().join("alpha/sub/deep.rs"), "fn a() {}\n").unwrap();
        std::fs::write(dir.path().join("alpha/top.rs"), "fn b() {}\n").unwrap();
        std::fs::write(dir.path().join("beta/lib.rs"), "fn c() {}\n").unwrap();
        std::fs::write(dir.path().join("root.txt"), "hello\n").unwrap();

        let ctx = ToolContext::new(dir.path()).unwrap();
        let report = scan(
            &ctx,
            ProjectScanOptions {
                max_depth: Some(2),
                ..Default::default()
            },
        )
        .unwrap();

        let names: Vec<&str> = report
            .root_node
            .children
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert!(names.contains(&"alpha"), "children: {names:?}");
        assert!(names.contains(&"beta"), "children: {names:?}");
        assert!(names.contains(&"root.txt"), "children: {names:?}");

        // Top-level entries keep their aggregates but not their subtrees.
        let alpha = report
            .root_node
            .children
            .iter()
            .find(|c| c.name == "alpha")
            .unwrap();
        assert!(alpha.is_directory);
        assert!(alpha.children.is_empty(), "summary must drop nested nodes");
        // Only `alpha/top.rs` is inside `max_depth = 2` (depth 2); `sub` is
        // truncated at the limit.
        assert_eq!(alpha.code_lines, 1);
        assert!(alpha.size_bytes > 0);

        // Statistics still cover the whole tree, and omitted_nodes counts the
        // descendants removed from the materialized tree.
        // `alpha/sub/deep.rs` is beyond `max_depth = 2` and is not read.
        assert_eq!(report.statistics.files, 3);
        assert_eq!(report.statistics.directories, 4); // root + alpha + alpha/sub + beta
                                                      // The three visible descendants (`alpha/sub`, `alpha/top.rs`,
                                                      // `beta/lib.rs`) were removed by the summary and counted as omitted;
                                                      // `alpha/sub/deep.rs` was never materialized (`max_depth`).
        assert_eq!(report.omitted_nodes, 3);
        assert!(report.options.summary);
    }

    #[test]
    fn test_project_summary_default_max_depth_one_has_no_descendants() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        std::fs::write(dir.path().join("a/b/c.rs"), "fn c() {}\n").unwrap();
        std::fs::write(dir.path().join("a/d.rs"), "fn d() {}\n").unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let report = scan(&ctx, ProjectScanOptions::default()).unwrap();
        let names: Vec<&str> = report
            .root_node
            .children
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, vec!["a"]);
        assert_eq!(report.omitted_nodes, 0);
    }
}
