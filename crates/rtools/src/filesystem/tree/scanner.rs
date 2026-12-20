//! Deterministic tree scanner.
//!
//! Fatal errors only for missing/unreadable root,
//! invalid filters/tokenizer, output errors. Per-entry failures go to
//! `warnings`/`skipped`/`truncated`.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use regex::Regex;

use super::filters::FileFilters;
use super::report::{
    FilterMatchCounts, ScanWarnings, SkippedCounts, SkippedReason, TreeError, TreeNode,
    TreeOptions, TreeReport, WarningKind, TREE_SCHEMA_VERSION,
};
use super::statistics::ProjectStatistics;
use super::tokenizer::Tokenizer;

struct ScanContext<'a> {
    root: &'a Path,
    options: &'a TreeOptions,
    filters: &'a FileFilters,
    tokenizer: &'a Tokenizer,
    warnings: &'a mut ScanWarnings,
    skipped: &'a mut SkippedCounts,
    statistics: &'a mut ProjectStatistics,
    /// Hard limit on emitted nodes (`u64::MAX` when unlimited).
    max_nodes: u64,
    /// Number of nodes actually placed in the tree (root counts as 1).
    nodes_emitted: u64,
    max_depth: Option<usize>,
    /// Gitignore layers applicable to the current directory, ordered from
    /// the outermost (parent / ancestor ignore files, then the global
    /// gitignore) to the innermost (`.git/info/exclude`, `.gitignore`,
    /// `.ignore` of `dir`). Each layer's patterns are anchored at the
    /// directory that holds the ignore file.
    gitignore_stack: Vec<IgnoreLayer>,
    visited_symlinks: HashSet<PathBuf>,
    omitted_nodes: &'a mut u64,
    truncated_flag: &'a mut bool,
    filter_matches: &'a mut FilterMatchCounts,
}

pub fn scan(root: &Path, options: TreeOptions) -> Result<TreeReport, TreeError> {
    let canonical = root.canonicalize().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            TreeError::NotFound {
                path: root.display().to_string(),
            }
        } else {
            TreeError::RootUnreadable {
                path: root.display().to_string(),
                source: e,
            }
        }
    })?;

    let metadata = fs::metadata(&canonical).map_err(|e| TreeError::RootUnreadable {
        path: canonical.display().to_string(),
        source: e,
    })?;
    if !metadata.is_dir() {
        return Err(TreeError::NotADirectory {
            path: canonical.display().to_string(),
        });
    }

    let filters = FileFilters::new(&options.excludes, &options.includes)?;
    let tokenizer = Tokenizer::new(options.tokenizer)?;
    let tokenizer_info = tokenizer.info();

    let mut warnings = ScanWarnings::default();
    let mut skipped = SkippedCounts::default();
    let mut statistics = ProjectStatistics::default();
    let mut filter_matches = FilterMatchCounts::default();

    let max_nodes: u64 = if options.max_nodes == 0 {
        u64::MAX
    } else {
        options.max_nodes
    };
    let max_depth = options.max_depth.and_then(|d| usize::try_from(d).ok());

    let mut omitted_nodes: u64 = 0;
    let mut truncated_flag = false;

    let root_node;
    {
        let mut ctx = ScanContext {
            root: &canonical,
            options: &options,
            filters: &filters,
            tokenizer: &tokenizer,
            warnings: &mut warnings,
            skipped: &mut skipped,
            statistics: &mut statistics,
            max_nodes,
            nodes_emitted: 1, // root is always emitted
            max_depth,
            gitignore_stack: Vec::new(),
            visited_symlinks: HashSet::new(),
            omitted_nodes: &mut omitted_nodes,
            truncated_flag: &mut truncated_flag,
            filter_matches: &mut filter_matches,
        };
        root_node = scan_directory(&mut ctx, &canonical, 0);
    }

    let mut root_node = root_node;
    if !options.includes.is_empty() {
        prune_empty_dirs(&mut root_node);
        // Root was already counted by add_directory; count_dirs only
        // walks descendants.
        statistics.directories = count_dirs(&root_node) + 1;
    }

    if options.summary {
        let total = count_descendants(&root_node);
        root_node.children.clear();
        omitted_nodes = total;
        truncated_flag = true;
    }

    Ok(TreeReport {
        schema_version: TREE_SCHEMA_VERSION,
        root: canonical.display().to_string(),
        options,
        tokenizer: tokenizer_info,
        root_node,
        statistics,
        warnings,
        skipped,
        truncated: truncated_flag,
        omitted_nodes,
        filter_matches,
    })
}

fn scan_directory(ctx: &mut ScanContext, dir: &Path, depth: usize) -> TreeNode {
    let name = display_name(dir);
    let relative = relative_path(ctx.root, dir);
    let mut node = new_dir_node(name, relative.clone());
    ctx.statistics.add_directory();

    if let Some(max) = ctx.max_depth {
        if depth >= max {
            node.truncated = true;
            *ctx.truncated_flag = true;
            return node;
        }
    }

    // FUNC-01: the gitignore stack is loaded once for the scan root (see
    // `load_gitignore_chain`) and extended per directory as the walk
    // descends; pop what this directory pushed on the way out.
    let pushed_before = ctx.gitignore_stack.len();
    if ctx.options.respect_gitignore {
        if depth == 0 {
            ctx.gitignore_stack = load_gitignore_chain(dir);
        } else {
            push_dir_gitignores(ctx, dir);
        }
    }

    let entries_iter = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            ctx.skipped.unreadable_directories += 1;
            ctx.warnings.push(
                WarningKind::PermissionDenied,
                Some(relative),
                format!("cannot read directory {}: {e}", dir.display()),
            );
            node.truncated = true;
            *ctx.truncated_flag = true;
            if ctx.options.respect_gitignore && depth != 0 {
                ctx.gitignore_stack.truncate(pushed_before);
            }
            return node;
        }
    };

    let mut entries: Vec<fs::DirEntry> = entries_iter.filter_map(|r| r.ok()).collect();
    entries.sort_by(|a, b| {
        let an = a.file_name();
        let bn = b.file_name();
        let al = an.to_string_lossy().to_lowercase();
        let bl = bn.to_string_lossy().to_lowercase();
        al.cmp(&bl).then_with(|| an.cmp(&bn))
    });

    for entry in entries {
        let path = entry.path();
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                ctx.warnings.push(
                    WarningKind::Other,
                    Some(relative_path(ctx.root, &path)),
                    format!("cannot stat {}: {e}", path.display()),
                );
                continue;
            }
        };

        let rel = relative_path(ctx.root, &path);
        let rel_path = Path::new(&rel);
        let entry_is_dir = if ft.is_dir() {
            true
        } else if ft.is_symlink() {
            // Treat a symlink as directory-shaped when it resolves to one so
            // directory excludes such as `target/` also cover symlinked
            // directories that are followed or displayed by the scanner.
            fs::metadata(&path).is_ok_and(|meta| meta.is_dir())
        } else {
            false
        };

        // Check excludes before the hidden skip so that a user-supplied
        // `--exclude '\.git'` counts as matching even when `.git` would
        // otherwise be hidden (no spurious `filter_matched_nothing` warning).
        if ctx.filters.is_excluded_path_kind(rel_path, entry_is_dir) {
            ctx.filter_matches.excluded_paths += 1;
            continue;
        }

        if !ctx.options.include_hidden && is_hidden(&path) {
            continue;
        }

        if is_gitignored(ctx, &path, ft.is_dir()) {
            continue;
        }

        if ft.is_symlink() {
            if let Some(child) = handle_symlink(ctx, &path, &rel, depth + 1) {
                push_child(ctx, &mut node, child);
            }
            continue;
        }

        if ft.is_dir() {
            let child = scan_directory(ctx, &path, depth + 1);
            push_child(ctx, &mut node, child);
        } else if ft.is_file() {
            if let Some(child) = handle_file(ctx, &path, &rel) {
                push_child(ctx, &mut node, child);
            }
        } else {
            ctx.skipped.record(SkippedReason::Other);
            let size = fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
            ctx.statistics.add_skipped_file(size);
            let child = new_skipped_node(&rel, false, false, SkippedReason::Other, size);
            push_child(ctx, &mut node, child);
        }
    }

    if ctx.options.respect_gitignore && depth != 0 {
        ctx.gitignore_stack.truncate(pushed_before);
    }

    aggregate_node(&mut node);
    node
}

fn push_child(ctx: &mut ScanContext, parent: &mut TreeNode, child: TreeNode) {
    // continue for statistics even past the limit; only
    // stop storing nodes. `statistics` was already updated by the caller.
    if ctx.nodes_emitted >= ctx.max_nodes {
        *ctx.omitted_nodes += 1;
        *ctx.truncated_flag = true;
        return;
    }
    ctx.nodes_emitted += 1;
    parent.children.push(child);
}

fn handle_symlink(ctx: &mut ScanContext, path: &Path, rel: &str, depth: usize) -> Option<TreeNode> {
    let link_len = fs::symlink_metadata(path).map(|m| m.len()).unwrap_or(0);

    if !ctx.options.follow_symlinks {
        ctx.skipped.record(SkippedReason::Symlink);
        ctx.statistics.add_skipped_file(link_len);
        return Some(new_skipped_node(
            rel,
            false,
            true,
            SkippedReason::Symlink,
            link_len,
        ));
    }

    let target = match path.canonicalize() {
        Ok(t) => t,
        Err(e) => {
            ctx.warnings.push(
                WarningKind::Other,
                Some(rel.to_string()),
                format!("cannot resolve symlink {}: {e}", path.display()),
            );
            ctx.skipped.record(SkippedReason::Symlink);
            ctx.statistics.add_skipped_file(link_len);
            return Some(new_skipped_node(
                rel,
                false,
                true,
                SkippedReason::Symlink,
                link_len,
            ));
        }
    };

    if !target.starts_with(ctx.root) {
        ctx.warnings.push(
            WarningKind::SymlinkOutsideRoot,
            Some(rel.to_string()),
            format!("symlink target outside workspace: {}", target.display()),
        );
        ctx.skipped.record(SkippedReason::Symlink);
        ctx.statistics.add_skipped_file(link_len);
        return Some(new_skipped_node(
            rel,
            false,
            true,
            SkippedReason::Symlink,
            link_len,
        ));
    }

    if ctx.visited_symlinks.contains(&target) {
        ctx.warnings.push(
            WarningKind::SymlinkCycle,
            Some(rel.to_string()),
            format!("symlink cycle at {}", path.display()),
        );
        ctx.skipped.record(SkippedReason::Symlink);
        ctx.statistics.add_skipped_file(link_len);
        return Some(new_skipped_node(
            rel,
            false,
            true,
            SkippedReason::Symlink,
            link_len,
        ));
    }

    let target_meta = match fs::metadata(&target) {
        Ok(m) => m,
        Err(e) => {
            ctx.warnings.push(
                WarningKind::Other,
                Some(rel.to_string()),
                format!("cannot stat symlink target {}: {e}", target.display()),
            );
            ctx.skipped.record(SkippedReason::Symlink);
            ctx.statistics.add_skipped_file(link_len);
            return Some(new_skipped_node(
                rel,
                false,
                true,
                SkippedReason::Symlink,
                link_len,
            ));
        }
    };

    if target_meta.is_dir() {
        ctx.visited_symlinks.insert(target.clone());
        // FIX: use the symlink's own depth (depth), not 0, so --depth is
        // honoured inside symlinked subtrees.
        let mut child = scan_directory(ctx, path, depth);
        child.is_symlink = true;
        ctx.visited_symlinks.remove(&target);
        Some(child)
    } else {
        let mut child = handle_file(ctx, path, rel)?;
        child.is_symlink = true;
        Some(child)
    }
}

fn handle_file(ctx: &mut ScanContext, path: &Path, rel: &str) -> Option<TreeNode> {
    let rel_path = Path::new(rel);
    if !ctx.filters.is_included_path(rel_path) {
        return None;
    }
    if !ctx.options.includes.is_empty() {
        ctx.filter_matches.included_files += 1;
    }

    let metadata = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            ctx.warnings.push(
                WarningKind::Other,
                Some(rel.to_string()),
                format!("cannot stat {}: {e}", path.display()),
            );
            ctx.skipped.record(SkippedReason::Other);
            // FIX: keep statistics.skipped_files consistent with the
            // existence of this node (size unknown => 0).
            ctx.statistics.add_skipped_file(0);
            return Some(new_skipped_node(rel, false, false, SkippedReason::Other, 0));
        }
    };

    if !metadata.is_file() {
        ctx.skipped.record(SkippedReason::Other);
        ctx.statistics.add_skipped_file(metadata.len());
        return Some(new_skipped_node(
            rel,
            false,
            false,
            SkippedReason::Other,
            metadata.len(),
        ));
    }

    if ctx.options.max_file_size > 0 && metadata.len() > ctx.options.max_file_size {
        ctx.skipped.record(SkippedReason::TooLarge);
        ctx.statistics.add_skipped_file(metadata.len());
        return Some(new_skipped_node(
            rel,
            false,
            false,
            SkippedReason::TooLarge,
            metadata.len(),
        ));
    }

    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            let reason = if e.kind() == io::ErrorKind::PermissionDenied {
                SkippedReason::PermissionDenied
            } else {
                SkippedReason::Other
            };
            ctx.warnings.push(
                WarningKind::PermissionDenied,
                Some(rel.to_string()),
                format!("cannot read {}: {e}", path.display()),
            );
            ctx.skipped.record(reason);
            ctx.statistics.add_skipped_file(metadata.len());
            return Some(new_skipped_node(rel, false, false, reason, metadata.len()));
        }
    };

    if bytes.contains(&0) {
        ctx.skipped.record(SkippedReason::Binary);
        ctx.statistics.add_skipped_file(metadata.len());
        return Some(new_skipped_node(
            rel,
            false,
            false,
            SkippedReason::Binary,
            metadata.len(),
        ));
    }

    let text = match std::str::from_utf8(&bytes) {
        Ok(t) => t,
        Err(_) => {
            ctx.skipped.record(SkippedReason::InvalidUtf8);
            ctx.statistics.add_skipped_file(metadata.len());
            return Some(new_skipped_node(
                rel,
                false,
                false,
                SkippedReason::InvalidUtf8,
                metadata.len(),
            ));
        }
    };

    let (lines, non_empty, code, comment, blank) = count_lines(text, rel_path);
    let tokens = ctx.tokenizer.count(text);
    ctx.statistics.add_file(
        lines,
        non_empty,
        code,
        comment,
        blank,
        tokens,
        metadata.len(),
    );

    Some(TreeNode {
        name: display_name(path),
        path: rel.to_string(),
        is_directory: false,
        is_symlink: false,
        skipped: None,
        lines,
        non_empty_lines: non_empty,
        code_lines: code,
        comment_lines: comment,
        blank_lines: blank,
        tokens,
        size_bytes: metadata.len(),
        truncated: false,
        children: Vec::new(),
    })
}

// ---- Helpers ----

fn count_lines(text: &str, rel_path: &Path) -> (u64, u64, u64, u64, u64) {
    let ext = rel_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    let mut lines: u64 = 0;
    let mut non_empty: u64 = 0;
    let mut code: u64 = 0;
    let mut comment: u64 = 0;
    let mut blank: u64 = 0;

    for raw in text.lines() {
        lines += 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            blank += 1;
            continue;
        }
        non_empty += 1;
        if is_comment_line(trimmed, &ext) {
            comment += 1;
        } else {
            code += 1;
        }
    }
    (lines, non_empty, code, comment, blank)
}

fn is_comment_line(trimmed: &str, ext: &str) -> bool {
    let slash = matches!(
        ext,
        "rs" | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "java"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "go"
            | "kt"
            | "kts"
            | "swift"
            | "scala"
            | "cs"
            | "php"
            | "dart"
            | "zig"
            | "css"
            | "scss"
            | "less"
    );
    let hash = matches!(
        ext,
        "py" | "rb"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "yml"
            | "yaml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "properties"
            | "makefile"
            | "dockerfile"
    );
    let dash = matches!(ext, "sql" | "lua" | "hs" | "elm");
    let angle = matches!(ext, "html" | "htm" | "xml" | "svg" | "vue" | "svelte");
    let percent = matches!(ext, "tex");

    if slash && (trimmed.starts_with("//") || trimmed.starts_with("/*")) {
        return true;
    }
    if hash && trimmed.starts_with('#') {
        return true;
    }
    if dash && trimmed.starts_with("--") {
        return true;
    }
    if angle && trimmed.starts_with("<!--") {
        return true;
    }
    if percent && trimmed.starts_with('%') {
        return true;
    }
    false
}

fn aggregate_node(node: &mut TreeNode) {
    node.size_bytes = node.children.iter().map(|c| c.size_bytes).sum();
    node.lines = node.children.iter().map(|c| c.lines).sum();
    node.non_empty_lines = node.children.iter().map(|c| c.non_empty_lines).sum();
    node.code_lines = node.children.iter().map(|c| c.code_lines).sum();
    node.comment_lines = node.children.iter().map(|c| c.comment_lines).sum();
    node.blank_lines = node.children.iter().map(|c| c.blank_lines).sum();
    node.tokens = node.children.iter().map(|c| c.tokens).sum();
}

fn prune_empty_dirs(node: &mut TreeNode) {
    for child in &mut node.children {
        if child.is_directory {
            prune_empty_dirs(child);
        }
    }
    node.children
        .retain(|c| !c.is_directory || !c.children.is_empty());
}

fn count_dirs(node: &TreeNode) -> u64 {
    let mut n = 0;
    for c in &node.children {
        if c.is_directory {
            n += 1;
            n += count_dirs(c);
        }
    }
    n
}

fn count_descendants(node: &TreeNode) -> u64 {
    let mut n = 0;
    for c in &node.children {
        n += 1;
        n += count_descendants(c);
    }
    n
}

fn new_dir_node(name: String, path: String) -> TreeNode {
    TreeNode {
        name,
        path,
        is_directory: true,
        is_symlink: false,
        skipped: None,
        lines: 0,
        non_empty_lines: 0,
        code_lines: 0,
        comment_lines: 0,
        blank_lines: 0,
        tokens: 0,
        size_bytes: 0,
        truncated: false,
        children: Vec::new(),
    }
}

fn new_skipped_node(
    rel: &str,
    is_directory: bool,
    is_symlink: bool,
    reason: SkippedReason,
    size_bytes: u64,
) -> TreeNode {
    TreeNode {
        name: rel.rsplit('/').next().unwrap_or(rel).to_string(),
        path: rel.to_string(),
        is_directory,
        is_symlink,
        skipped: Some(reason),
        lines: 0,
        non_empty_lines: 0,
        code_lines: 0,
        comment_lines: 0,
        blank_lines: 0,
        tokens: 0,
        size_bytes,
        truncated: false,
        children: Vec::new(),
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".to_string())
}

fn relative_path(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(p) => {
            if p.as_os_str().is_empty() {
                ".".to_string()
            } else {
                p.to_string_lossy().replace('\\', "/")
            }
        }
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .map(|n| n.to_string_lossy().starts_with('.'))
        .unwrap_or(false)
}

/// Loads the ignore chain that applies to the scan root: ignore files in
/// parent directories (only inside a git repository, since git ignores
/// parent ignore files that are outside the work tree), the global gitignore
/// (`core.excludesFile` / `$XDG_CONFIG_HOME/git/ignore` /
/// `~/.config/git/ignore`), and the root's own ignore files
/// (`.git/info/exclude`, `.gitignore`, `.ignore`). Later entries have higher
/// precedence.
///
/// Every layer is anchored at the directory that contains its ignore file,
/// so patterns such as `/sub/foo` keep their meaning even when the scan root
/// is a subdirectory of the directory holding the ignore file.
fn load_gitignore_chain(root: &Path) -> Vec<IgnoreLayer> {
    let mut chain: Vec<IgnoreLayer> = Vec::new();

    // 1. Parent ignore files, outermost first. Only applied inside a git
    //    repository (a `.git` directory or gitdir file at or above `root`).
    let in_repo =
        git_dir_of(root).is_some() || root.ancestors().skip(1).any(|a| git_dir_of(a).is_some());
    if in_repo {
        let mut parents: Vec<PathBuf> = root.ancestors().skip(1).map(Path::to_path_buf).collect();
        parents.reverse();
        for parent in parents {
            for path in ignore_files_in(&parent) {
                if let Some(layer) = compile_gitignore_file(&path, &parent) {
                    chain.push(layer);
                }
            }
        }
    }

    // 2. Global gitignore: matched relative to the scan root.
    if let Some(path) = global_gitignore_path() {
        if let Some(layer) = compile_gitignore_file(&path, root) {
            chain.push(layer);
        }
    }

    // 3. The root's own ignore files (increasing precedence).
    for path in ignore_files_in(root) {
        if let Some(layer) = compile_gitignore_file(&path, root) {
            chain.push(layer);
        }
    }

    chain
}

/// Pushes the ignore files that live directly in `dir` (lower precedence
/// first: `.git/info/exclude`, `.gitignore`, `.ignore`). The caller truncates
/// the stack back to its previous length after scanning `dir`.
fn push_dir_gitignores(ctx: &mut ScanContext, dir: &Path) {
    for path in ignore_files_in(dir) {
        if let Some(layer) = compile_gitignore_file(&path, dir) {
            ctx.gitignore_stack.push(layer);
        }
    }
}

/// Ignore files of `dir` in increasing precedence order: the repository's
/// `.git/info/exclude` (when `dir` is the repository root), then `.gitignore`,
/// then `.ignore` (which is the highest precedence, like ripgrep).
fn ignore_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    // `.git/info/exclude` is relative to the repository root; only apply it
    // where it lives (`dir/.git/info/exclude`, or `dir/.git` is a gitdir
    // file for worktrees).
    let git_dir = git_dir_of(dir);
    if let Some(gd) = git_dir {
        let exclude = gd.join("info").join("exclude");
        if exclude.is_file() {
            files.push(exclude);
        }
    }
    let gitignore = dir.join(".gitignore");
    if gitignore.is_file() {
        files.push(gitignore);
    }
    let dot_ignore = dir.join(".ignore");
    if dot_ignore.is_file() {
        files.push(dot_ignore);
    }
    files
}

/// Returns the git directory for `dir` if `dir` itself is a repository root
/// (`.git` directory or a `.git` gitdir file).
fn git_dir_of(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let text = fs::read_to_string(&dot_git).ok()?;
        let rest = text.trim().strip_prefix("gitdir:")?.trim();
        let p = Path::new(rest);
        return Some(if p.is_absolute() {
            p.to_path_buf()
        } else {
            dir.join(p)
        });
    }
    None
}

/// One ignore file compiled to a list of anchored regexes with gitignore
/// semantics (matching `git` and the `ignore` crate).
///
/// Patterns are anchored at the directory the ignore file lives in; for a
/// layer whose ignore file sits above the scan root, entry paths are first
/// rebased to that directory, so anchored patterns like `/sub/foo` keep
/// their meaning.
struct IgnoreLayer {
    /// Directory containing the ignore file; patterns match paths relative
    /// to it.
    dir: PathBuf,
    patterns: Vec<ParsedPattern>,
}

struct ParsedPattern {
    regex: Regex,
    whitelist: bool,
    only_dir: bool,
}

impl IgnoreLayer {
    /// Matches `rel` (relative to `self.dir`) against this layer's
    /// patterns. `is_dir` is the kind of `rel` itself; ancestors in the
    /// candidate list are always treated as directories. The last matching
    /// pattern wins (gitignore semantics).
    fn matched(&self, rel: &Path, is_dir: bool) -> MatchKind {
        let candidates = match_candidates(rel, is_dir);
        let mut best: Option<(usize, MatchKind)> = None;
        for (candidate, candidate_is_dir) in &candidates {
            for (i, p) in self.patterns.iter().enumerate() {
                if p.only_dir && !candidate_is_dir {
                    continue;
                }
                if !p.regex.is_match(candidate) {
                    continue;
                }
                let kind = if p.whitelist {
                    MatchKind::Whitelist
                } else {
                    MatchKind::Ignore
                };
                if best.is_none_or(|(prev, _)| i >= prev) {
                    best = Some((i, kind));
                }
            }
        }
        best.map(|(_, k)| k).unwrap_or(MatchKind::None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchKind {
    None,
    Ignore,
    Whitelist,
}

/// Candidate paths for `rel` plus each of its parent directories, since an
/// ignored directory ignores everything below it.
fn match_candidates(rel: &Path, is_dir: bool) -> Vec<(String, bool)> {
    // `rel` itself keeps the entry's own kind; every ancestor is a directory.
    let mut out = Vec::new();
    let mut cur = Some(rel);
    let mut first = true;
    while let Some(p) = cur {
        let s = p.to_string_lossy().replace('\\', "/");
        if !s.is_empty() && s != "." {
            out.push((s, if first { is_dir } else { true }));
        }
        cur = p.parent();
        first = false;
    }
    out
}

/// Translates the glob part of a gitignore pattern (with a leading `/`
/// removed, no trailing `/`) into a regex fragment that matches a whole
/// relative path. `*`, `?`, `[...]` never cross a `/`; `**` crosses
/// directories in the three gitignore positions.
fn glob_to_regex(pat: &str) -> String {
    let chars: Vec<char> = pat.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' {
            let mut j = i;
            while j < chars.len() && chars[j] == '*' {
                j += 1;
            }
            let run = j - i;
            let at_segment_start = i == 0 || chars[i - 1] == '/';
            let next_is_slash = j < chars.len() && chars[j] == '/';
            let at_end = j == chars.len();
            if run >= 2 && at_segment_start && next_is_slash {
                // `**/` matches zero or more leading directories.
                out.push_str("(?:.*/)?");
                i = j + 1;
                continue;
            }
            if run >= 2 && at_segment_start && at_end {
                out.push_str(".*");
                i = j;
                continue;
            }
            out.push_str("[^/]*");
            i = j;
            continue;
        }
        match c {
            '?' => out.push_str("[^/]"),
            '[' => {
                // Character class. A `!` or `^` right after `[` negates it;
                // a `]` right after the opening bracket is a literal.
                let mut j = i + 1;
                let mut class = String::from("[");
                if j < chars.len() && (chars[j] == '!' || chars[j] == '^') {
                    class.push('^');
                    j += 1;
                }
                if j < chars.len() && chars[j] == ']' {
                    class.push_str("\\]");
                    j += 1;
                }
                let mut closed = false;
                while j < chars.len() {
                    let cc = chars[j];
                    if cc == ']' {
                        closed = true;
                        j += 1;
                        break;
                    }
                    if cc == '\\' || cc == '[' || cc == '^' {
                        class.push('\\');
                    }
                    class.push(cc);
                    j += 1;
                }
                if closed {
                    class.push(']');
                    out.push_str(&class);
                    i = j;
                    continue;
                }
                // Unclosed class: git treats `[` literally.
                out.push_str("\\[");
            }
            '\\' => {
                // Backslash escapes the next character.
                if i + 1 < chars.len() {
                    let next = chars[i + 1];
                    out.push_str(&regex::escape(&next.to_string()));
                    i += 2;
                    continue;
                }
                out.push_str("\\\\");
            }
            _ => out.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    out
}

/// Parses a single ignore file with gitignore semantics and compiles it to a
/// list of anchored regexes. Returns `None` when the file has no usable
/// patterns.
fn compile_gitignore_file(path: &Path, dir: &Path) -> Option<IgnoreLayer> {
    let text = fs::read_to_string(path).ok()?;
    let mut patterns: Vec<ParsedPattern> = Vec::new();
    for raw in text.lines() {
        let line = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let line = trim_trailing_unescaped_spaces(line);
        let mut line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // `\#` and `\!` escape a leading `#` / `!`.
        let mut whitelist = false;
        let mut is_absolute = false;
        if line.starts_with("\\#") || line.starts_with("\\!") {
            line = &line[1..];
        } else {
            if let Some(rest) = line.strip_prefix('!') {
                whitelist = true;
                line = rest;
            }
            if let Some(rest) = line.strip_prefix('/') {
                line = rest;
                is_absolute = true;
            }
        }
        if line.is_empty() {
            continue;
        }
        let mut only_dir = false;
        if let Some(rest) = line.strip_suffix('/') {
            only_dir = true;
            line = rest.strip_suffix('\\').unwrap_or(rest);
            if line.is_empty() {
                continue;
            }
        }
        // A literal slash (or a leading `/`) anchors the pattern at the
        // ignore file's directory; a bare name matches at any depth. A
        // trailing `/**` matches everything inside the directory, and a bare
        // `**` matches everything.
        let anchored = is_absolute || line.contains('/');
        let body = glob_to_regex(line);
        let regex = if line == "**" {
            ".*".to_string()
        } else if let Some(dir_part) = line.strip_suffix("/**") {
            format!("^{}/.+$", glob_to_regex(dir_part))
        } else if anchored {
            format!("^{body}$")
        } else {
            format!("^(?:.*/)?{body}$")
        };
        let Ok(regex) = Regex::new(&regex) else {
            continue;
        };
        patterns.push(ParsedPattern {
            regex,
            whitelist,
            only_dir,
        });
    }
    if patterns.is_empty() {
        return None;
    }
    Some(IgnoreLayer {
        dir: dir.to_path_buf(),
        patterns,
    })
}

fn trim_trailing_unescaped_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        // Count the backslashes immediately before the space.
        let mut bs = 0;
        let mut i = end - 1;
        while i > 0 && bytes[i - 1] == b'\\' {
            bs += 1;
            i -= 1;
        }
        if bs % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

/// Path of the user's global gitignore, following git's lookup order:
/// `core.excludesFile` from `$GIT_CONFIG_GLOBAL` / `$HOME/.gitconfig`,
/// otherwise `$XDG_CONFIG_HOME/git/ignore`, otherwise
/// `$HOME/.config/git/ignore`.
fn global_gitignore_path() -> Option<PathBuf> {
    let home: Option<PathBuf> = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(home) = &home {
        let config_path = std::env::var_os("GIT_CONFIG_GLOBAL")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .unwrap_or_else(|| home.join(".gitconfig"));
        if let Ok(text) = fs::read_to_string(&config_path) {
            let mut in_core = false;
            for raw in text.lines() {
                let line = raw.trim();
                if line.starts_with('[') {
                    in_core = line.eq_ignore_ascii_case("[core]");
                    continue;
                }
                if !in_core {
                    continue;
                }
                let Some((key, value)) = line.split_once('=') else {
                    continue;
                };
                if !key.trim().eq_ignore_ascii_case("excludesfile") {
                    continue;
                }
                let mut value = value.trim().to_string();
                if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
                    value = value[1..value.len() - 1].to_string();
                }
                if let Some(rest) = value.strip_prefix("~/") {
                    return Some(home.join(rest));
                }
                let p = PathBuf::from(&value);
                return Some(if p.is_absolute() {
                    p
                } else {
                    config_path.parent().map(|d| d.join(&p)).unwrap_or(p)
                });
            }
        }
    }
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let candidate = match (xdg, home) {
        (Some(dir), _) => dir.join("git").join("ignore"),
        (None, Some(home)) => home.join(".config").join("git").join("ignore"),
        (None, None) => return None,
    };
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

fn is_gitignored(ctx: &ScanContext, path: &Path, is_dir: bool) -> bool {
    // Inner-most layer wins; a whitelist (`!pattern`) match un-ignores.
    // Layers are ordered outermost first, so walk them in reverse.
    for layer in ctx.gitignore_stack.iter().rev() {
        let Ok(rel) = path.strip_prefix(&layer.dir) else {
            continue;
        };
        match layer.matched(rel, is_dir) {
            MatchKind::Ignore => return true,
            MatchKind::Whitelist => return false,
            MatchKind::None => {}
        }
    }
    false
}
