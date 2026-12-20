//! Deterministic tree scanner.
//!
//! Fatal errors only for missing/unreadable root,
//! invalid filters/tokenizer, output errors. Per-entry failures go to
//! `warnings`/`skipped`/`truncated`.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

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
    gitignore_stack: Vec<Gitignore>,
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

    let gitignore_pushed = if ctx.options.respect_gitignore {
        match read_gitignore(dir) {
            Some(g) => {
                ctx.gitignore_stack.push(g);
                true
            }
            None => false,
        }
    } else {
        false
    };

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
            if gitignore_pushed {
                ctx.gitignore_stack.pop();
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

    if gitignore_pushed {
        ctx.gitignore_stack.pop();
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

fn read_gitignore(dir: &Path) -> Option<Gitignore> {
    let path = dir.join(".gitignore");
    if !path.is_file() {
        return None;
    }
    let mut builder = GitignoreBuilder::new(dir);
    let _ = builder.add(&path);
    builder.build().ok()
}

fn is_gitignored(ctx: &ScanContext, path: &Path, is_dir: bool) -> bool {
    // Inner-most matcher wins; a whitelist (`!pattern`) match un-ignores.
    for gi in ctx.gitignore_stack.iter().rev() {
        let m = gi.matched(path, is_dir);
        if m.is_ignore() {
            return true;
        }
        if m.is_whitelist() {
            return false;
        }
    }
    false
}
