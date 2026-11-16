//! `project.scan` — lightweight tree scan (aggregates + top-level entries).
//!
//! Wraps `filesystem.tree::scan` with `summary = true` and `max_depth = Some(1)`
//! by default. The full, node-level scan lives in `filesystem.tree` (tool id
//! `filesystem.tree`); `project.scan` is a lighter alternative for agents that
//! only need aggregate statistics.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::filesystem::tree::report::{TreeOptions, TreeReport};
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

pub fn scan(
    ctx: &ToolContext,
    options: ProjectScanOptions,
) -> Result<TreeReport, ProjectError> {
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
    tree_options.summary = true;

    let report = tree_scan(&root, tree_options).map_err(ProjectError::Tree)?;
    Ok(report)
}
