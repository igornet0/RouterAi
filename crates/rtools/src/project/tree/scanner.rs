use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    filters::FileFilters,
    statistics::ProjectStatistics,
    tokenizer::{Tokenizer, TokenizerKind},
};

#[derive(Debug, Clone)]
pub struct TreeOptions {
    pub excludes: Vec<String>,
    pub includes: Vec<String>,
    pub max_depth: Option<usize>,
    pub tokenizer: TokenizerKind,
    pub follow_symlinks: bool,
}

impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            excludes: vec![
                ".git".into(),
                "target".into(),
                "node_modules".into(),
                ".tmp-icons".into(),
            ],
            includes: Vec::new(),
            max_depth: None,
            tokenizer: TokenizerKind::Cl100kBase,
            follow_symlinks: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeNode {
    pub name: String,
    pub path: String,

    pub is_directory: bool,

    pub lines: usize,
    pub non_empty_lines: usize,
    pub tokens: usize,
    pub size_bytes: u64,

    pub children: Vec<TreeNode>,
}

impl TreeNode {
    fn directory(name: String, path: String) -> Self {
        Self {
            name,
            path,
            is_directory: true,
            lines: 0,
            non_empty_lines: 0,
            tokens: 0,
            size_bytes: 0,
            children: Vec::new(),
        }
    }

    fn file(
        name: String,
        path: String,
        lines: usize,
        non_empty_lines: usize,
        tokens: usize,
        size_bytes: u64,
    ) -> Self {
        Self {
            name,
            path,
            is_directory: false,
            lines,
            non_empty_lines,
            tokens,
            size_bytes,
            children: Vec::new(),
        }
    }

    pub fn aggregate(&mut self) {
        if !self.is_directory {
            return;
        }

        self.lines = 0;
        self.non_empty_lines = 0;
        self.tokens = 0;
        self.size_bytes = 0;

        for child in &mut self.children {
            child.aggregate();

            self.lines += child.lines;
            self.non_empty_lines += child.non_empty_lines;
            self.tokens += child.tokens;
            self.size_bytes += child.size_bytes;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeReport {
    pub root: TreeNode,
    pub statistics: ProjectStatistics,
}

pub fn scan(
    root: &Path,
    options: TreeOptions,
) -> anyhow::Result<TreeReport> {
    let root = root.canonicalize()?;

    let filters = FileFilters::new(
        &options.excludes,
        &options.includes,
    )?;

    let tokenizer = Tokenizer::new(options.tokenizer)?;

    let mut statistics = ProjectStatistics::default();

    let mut root_node = scan_directory(
        &root,
        &root,
        0,
        &options,
        &filters,
        &tokenizer,
        &mut statistics,
    )?;

    root_node.aggregate();

    Ok(TreeReport {
        root: root_node,
        statistics,
    })
}

fn scan_directory(
    directory: &Path,
    root: &Path,
    depth: usize,
    options: &TreeOptions,
    filters: &FileFilters,
    tokenizer: &Tokenizer,
    statistics: &mut ProjectStatistics,
) -> anyhow::Result<TreeNode> {
    let name = directory
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(".")
        .to_string();

    let relative = directory
        .strip_prefix(root)?
        .to_string_lossy()
        .to_string();

    let mut node = TreeNode::directory(name, relative);

    statistics.add_directory();

    if options
        .max_depth
        .is_some_and(|max| depth >= max)
    {
        return Ok(node);
    }

    let mut entries = fs::read_dir(directory)?
        .collect::<Result<Vec<_>, _>>()?;

    entries.sort_by_key(|entry| {
        entry.file_name().to_string_lossy().to_lowercase()
    });

    for entry in entries {
        let path = entry.path();

        let file_type = entry.file_type()?;

        // Символические ссылки пропускаются по умолчанию.
        if file_type.is_symlink() && !options.follow_symlinks {
            continue;
        }

        let relative_path = path.strip_prefix(root)?;

        if filters.is_excluded(relative_path) {
            continue;
        }

        let metadata = fs::metadata(&path)?;

        if metadata.is_dir() {
            let child = scan_directory(
                &path,
                root,
                depth + 1,
                options,
                filters,
                tokenizer,
                statistics,
            )?;

            node.children.push(child);
        } else if metadata.is_file() {
            if !filters.is_included(relative_path) {
                continue;
            }

            let bytes = fs::read(&path)?;

            // Пропускаем бинарные файлы.
            if bytes.contains(&0) {
                continue;
            }

            let text = match std::str::from_utf8(&bytes) {
                Ok(text) => text,
                Err(_) => continue,
            };

            let lines = text.lines().count();

            let non_empty_lines = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();

            let tokens = tokenizer.count(text);

            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();

            let relative = relative_path
                .to_string_lossy()
                .to_string();

            statistics.add_file(
                lines,
                non_empty_lines,
                tokens,
                metadata.len(),
            );

            node.children.push(TreeNode::file(
                name,
                relative,
                lines,
                non_empty_lines,
                tokens,
                metadata.len(),
            ));
        }
    }

    Ok(node)
}