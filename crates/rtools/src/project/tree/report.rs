//! Public contract for `project.tree`.
//!
//! Implements `docs/Tools/Tree-TZ.md` §4.1–§4.7.

use std::io;

use serde::{Deserialize, Serialize};

use super::statistics::ProjectStatistics;
use super::tokenizer::TokenizerKind;

/// Schema version of the serialized [`TreeReport`].
///
/// Increment on any breaking change to the JSON contract.
pub const TREE_SCHEMA_VERSION: u32 = 1;

/// Non-serialized counters used by the CLI to emit
/// `WarningKind::FilterMatchedNothing` (Tree-TZ §4.6).
///
/// The scanner increments these independently of the tree so that the
/// CLI can tell whether a *user-supplied* `--exclude` / `--include`
/// pattern matched at least one path, without having to expose the
/// patterns in the report.
#[derive(Debug, Clone, Default)]
pub struct FilterMatchCounts {
    /// Number of paths fully matched by any effective exclude regex.
    pub excluded_paths: u64,
    /// Number of files that passed the include glob filter
    /// (only counted when at least one include glob is active).
    pub included_files: u64,
}

/// Scanner options.
///
/// `Default` is defined by Tree-TZ §4.1.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct TreeOptions {
    /// Regex patterns matched against the full relative path or a single
    /// path component. A path is excluded if any pattern matches fully
    /// (the pattern is anchored as `^(?:<pattern>)$` by the scanner).
    pub excludes: Vec<String>,
    /// Glob patterns matched against file paths only (directories are
    /// always traversed). Repeated `--include` on CLI is comma-split at
    /// the top level before reaching this field.
    pub includes: Vec<String>,
    /// `None` = unlimited; `Some(0)` = root only; `Some(n)` = descend at
    /// most `n` directory levels below the root. `u64` for a
    /// platform-independent JSON contract.
    pub max_depth: Option<u64>,
    /// Tokenizer used to count tokens per file.
    pub tokenizer: TokenizerKind,
    /// Follow symlinks during traversal. `false` by default.
    pub follow_symlinks: bool,
    /// Include entries whose name starts with `.`. `false` by default.
    pub include_hidden: bool,
    /// Respect `.gitignore`, `.ignore`, global gitignore and
    /// `.git/info/exclude`. `true` by default.
    pub respect_gitignore: bool,
    /// Maximum file size in bytes to read. `0` = unlimited. Default 2 MiB.
    pub max_file_size: u64,
    /// Maximum number of nodes to emit. `0` = unlimited. Default 100_000.
    /// When exceeded, traversal continues for statistics but nodes are
    /// not stored; `truncated` becomes `true` and `omitted_nodes` reports
    /// the exact count.
    pub max_nodes: u64,
    /// Emit only statistics (no tree). `false` by default. When `true`,
    /// `root_node.children` is empty and `omitted_nodes` equals the
    /// number of descendants that would otherwise be emitted.
    pub summary: bool,
}

impl Default for TreeOptions {
    fn default() -> Self {
        Self {
            excludes: vec![r"^(?:\.git|target|node_modules)$".to_string()],
            includes: Vec::new(),
            max_depth: None,
            tokenizer: TokenizerKind::default(),
            follow_symlinks: false,
            include_hidden: false,
            respect_gitignore: true,
            max_file_size: 2 * 1024 * 1024,
            max_nodes: 100_000,
            summary: false,
        }
    }
}

/// A single tree node (directory, file, or a skipped entry).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeNode {
    /// For the root — the directory name, or `"."` for `/`.
    pub name: String,
    /// `"."` for the root, otherwise the relative path with `/`.
    pub path: String,
    /// `true` iff the on-disk entry is a directory (or a symlink resolved
    /// to one with `follow_symlinks = true`).
    pub is_directory: bool,
    /// `true` iff the on-disk entry is a symlink (regardless of
    /// `follow_symlinks`).
    pub is_symlink: bool,
    /// Reason the entry was skipped; `None` for regular entries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<SkippedReason>,

    pub lines: u64,
    pub non_empty_lines: u64,
    pub code_lines: u64,
    pub comment_lines: u64,
    pub blank_lines: u64,
    pub tokens: u64,
    pub size_bytes: u64,

    /// `true` for a directory at the `--depth` boundary or an unreadable
    /// directory.
    pub truncated: bool,
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    /// Total aggregate size of a tree node, regardless of `skipped`.
    /// Returns `size_bytes` for files and `sum(children)` for directories.
    pub fn aggregate_size_bytes(&self) -> u64 {
        if self.is_directory {
            self.children.iter().map(|c| c.aggregate_size_bytes()).sum()
        } else {
            self.size_bytes
        }
    }
}

/// Full scan report.
///
/// See Tree-TZ §4.4.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeReport {
    pub schema_version: u32,
    /// Absolute canonical root path.
    pub root: String,
    /// Effective options (defaults merged with CLI overrides).
    pub options: TreeOptions,
    pub tokenizer: TokenizerInfo,
    pub root_node: TreeNode,
    pub statistics: ProjectStatistics,
    pub warnings: ScanWarnings,
    pub skipped: SkippedCounts,
    /// `true` if the tree was truncated by `max_depth`, `max_nodes`, or an
    /// unreadable directory.
    pub truncated: bool,
    /// Number of nodes omitted from `root_node` due to `max_nodes`/`summary`.
    pub omitted_nodes: u64,
    /// CLI-only side-channel for `FilterMatchedNothing`. Not serialized.
    #[serde(skip)]
    pub filter_matches: FilterMatchCounts,
}

/// Tokenizer metadata, always present in the report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenizerInfo {
    /// `"approx"` | `"cl100k_base"` | `"o200k_base"`.
    pub name: String,
    /// `true` when the token count is a heuristic estimate.
    pub approximate: bool,
}

/// Why a file or entry was skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkippedReason {
    Binary,
    InvalidUtf8,
    TooLarge,
    Symlink,
    PermissionDenied,
    Other,
}

/// Aggregate skipped-entry counts. `total_files == sum(components)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SkippedCounts {
    pub binary: u64,
    pub invalid_utf8: u64,
    pub too_large: u64,
    pub symlink: u64,
    pub permission_denied: u64,
    pub other: u64,
    pub total_files: u64,
    pub unreadable_directories: u64,
}

impl SkippedCounts {
    pub fn record(&mut self, reason: SkippedReason) {
        match reason {
            SkippedReason::Binary => self.binary += 1,
            SkippedReason::InvalidUtf8 => self.invalid_utf8 += 1,
            SkippedReason::TooLarge => self.too_large += 1,
            SkippedReason::Symlink => self.symlink += 1,
            SkippedReason::PermissionDenied => self.permission_denied += 1,
            SkippedReason::Other => self.other += 1,
        }
        self.total_files += 1;
    }
}

/// Warning category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    PermissionDenied,
    Vanished,
    SymlinkCycle,
    SymlinkOutsideRoot,
    GitignoreParse,
    NodeLimit,
    FilterMatchedNothing,
    Other,
}

/// A single scan warning.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanWarning {
    pub kind: WarningKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

/// Capped collection of warnings.
///
/// The full list is capped at `MAX_WARNINGS`; excess is reported in
/// `omitted`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanWarnings {
    pub total: u64,
    pub items: Vec<ScanWarning>,
    pub omitted: u64,
}

impl ScanWarnings {
    /// Maximum stored warning entries.
    pub const MAX_WARNINGS: usize = 1000;

    pub fn push(&mut self, kind: WarningKind, path: Option<String>, message: String) {
        self.total += 1;
        if self.items.len() < Self::MAX_WARNINGS {
            self.items.push(ScanWarning {
                kind,
                path,
                message,
            });
        } else {
            self.omitted += 1;
        }
    }
}

/// Fatal scan errors only.
#[derive(Debug, thiserror::Error)]
pub enum TreeError {
    #[error("tree path does not exist: {path}")]
    NotFound { path: String },
    #[error("tree path is not a directory: {path}")]
    NotADirectory { path: String },
    #[error("cannot access tree root {path}: {source}")]
    RootUnreadable {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("invalid exclude regex {pattern:?}: {source}")]
    InvalidExclude {
        pattern: String,
        #[source]
        source: regex::Error,
    },
    #[error("invalid include glob {pattern:?}: {source}")]
    InvalidInclude {
        pattern: String,
        #[source]
        source: globset::Error,
    },
    #[error("invalid tokenizer {0:?}; expected approx|cl100k_base|o200k_base")]
    InvalidTokenizer(String),
    #[error("invalid max_file_size {0:?}")]
    InvalidMaxFileSize(String),
    #[error("invalid max_nodes {0:?}")]
    InvalidMaxNodes(String),
    #[error("output error: {0}")]
    Output(#[from] io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("csv error: {0}")]
    Csv(#[from] csv::Error),
}
