//! Path filters shared by the tree scanner, `fs.list` and the search tools.
//!
//! Exclude expressions are the user's unmodified regular expressions, each
//! anchored as `^(?:<expression>)$`. The filter never rewrites an expression
//! (for example, it never strips a trailing `/`). Instead, it tests the
//! expression against path candidates expressed with `/` separators:
//!
//! - the normalized relative path;
//! - every directory prefix of that path, with a trailing `/`;
//! - the directory-shaped form of the full path (`<path>/`) when the entry is
//!   a directory;
//! - each individual path component as-is;
//! - each non-final path component with a trailing `/`, plus the final
//!   component with a trailing `/` when the entry is a directory. This keeps
//!   directory expressions (`target/`, `vendor/`) working at any depth without
//!   making `^foo/$` match a regular file named `foo`.
//!
//! Consequences:
//!
//! - `target` (unanchored) matches the component `target` at any depth.
//! - `target/` and `^target/` match any `target` directory at any depth: a
//!   non-final component is also offered in trailing-`/` form, so a rooted
//!   directory expression remains depth-independent. Anchor the full path
//!   (`^src/target/`) to target one directory.
//! - `^src/target/` matches the `src/target/` directory itself and every file
//!   beneath it (via the directory-prefix candidate), regardless of depth.
//! - `^foo/$` matches a directory named exactly `foo` at any depth, never a
//!   regular file named `foo`.
//! - A backslash is never treated as a separator in the expression or in the
//!   candidate list; candidate paths use `/` on every platform.
//!
//! Include globs are matched against file paths only; directories are always
//! traversed. A file is included when any include glob matches the normalized
//! relative path or its basename.

use std::path::{Component, Path};

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use regex::RegexSet;

use super::report::TreeError;

#[derive(Clone)]
pub struct FileFilters {
    exclude_set: RegexSet,
    include_set: Option<GlobSet>,
}

impl FileFilters {
    pub fn new(excludes: &[String], includes: &[String]) -> Result<Self, TreeError> {
        let patterns: Vec<String> = excludes.iter().map(|p| anchor(p)).collect();
        let exclude_set = RegexSet::new(&patterns).map_err(|e| TreeError::InvalidExclude {
            pattern: excludes.join("|"),
            source: e,
        })?;

        let include_set = if includes.is_empty() {
            None
        } else {
            let mut b = GlobSetBuilder::new();
            for p in includes {
                b.add(Glob::new(p).map_err(|e| TreeError::InvalidInclude {
                    pattern: p.clone(),
                    source: e,
                })?);
            }
            Some(b.build().map_err(|e| TreeError::InvalidInclude {
                pattern: includes.join(","),
                source: e,
            })?)
        };

        Ok(Self {
            exclude_set,
            include_set,
        })
    }

    /// `true` if `rel_path` matches any exclude expression.
    ///
    /// This compatibility entry point has no filesystem kind information, so
    /// it treats the path as a file when checking candidates. Directory
    /// prefixes still match (a file `target/debug/out` has prefix `target/`),
    /// which preserves subtree exclusion for directory-shaped expressions.
    pub fn is_excluded_path(&self, rel_path: &Path) -> bool {
        self.matches_exclude(rel_path, false)
    }

    /// Like [`is_excluded_path`](Self::is_excluded_path), with directory kind
    /// information supplied by callers that have it. Kind information is used
    /// to add the directory-shaped form of the path itself; prefix and
    /// component candidates are always available so a directory exclude also
    /// applies to files beneath it.
    pub fn is_excluded_path_kind(&self, rel_path: &Path, is_dir: bool) -> bool {
        self.matches_exclude(rel_path, is_dir)
    }

    fn matches_exclude(&self, rel_path: &Path, is_dir: bool) -> bool {
        if self.exclude_set.is_empty() {
            return false;
        }
        for candidate in path_candidates(rel_path, is_dir) {
            if self.exclude_set.is_match(&candidate) {
                return true;
            }
        }
        false
    }

    /// `true` if `rel_path` is excluded by an expression whose match does not
    /// depend on the directory-prefix, directory-shaped, or trailing-`/`
    /// component candidates.
    ///
    /// Walker pruning uses this conservative subset so that an expression such
    /// as `^target/` only prunes the root-level `target/` directory and never
    /// accidentally hides a nested `src/target/`. Expressions that do use
    /// directory-shaped candidates (`target/`, `^target/`, `target/|\.git/`)
    /// are intentionally deferred to the post-walk
    /// [`is_excluded_path_kind`](Self::is_excluded_path_kind) check.
    pub fn is_excluded_entry_exact(&self, rel_path: &Path) -> bool {
        if self.exclude_set.is_empty() {
            return false;
        }
        let normalized = normalize(rel_path);
        if self.exclude_set.is_match(&normalized) {
            return true;
        }
        for component in normalized_components(rel_path) {
            if self.exclude_set.is_match(&component) {
                return true;
            }
        }
        false
    }

    /// `true` if `rel_path` matches an include glob (or no include was given).
    /// Only files call this; directories are always traversed.
    ///
    /// A glob matches when it matches the normalized relative path or the
    /// file's basename, so `*.rs` selects `src/main.rs` and `main.rs`.
    pub fn is_included_path(&self, rel_path: &Path) -> bool {
        let Some(set) = &self.include_set else {
            return true;
        };
        let normalized = normalize(rel_path);
        if set.is_match(&normalized) {
            return true;
        }
        if let Some(name) = rel_path.file_name().and_then(|n| n.to_str()) {
            if set.is_match(name) {
                return true;
            }
        }
        false
    }
}

fn anchor(pattern: &str) -> String {
    format!("^(?:{pattern})$")
}

fn normalize(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn normalized_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|comp| match comp {
            Component::Normal(os) => Some(os.to_string_lossy().replace('\\', "/")),
            Component::CurDir => Some(".".to_string()),
            Component::ParentDir => Some("..".to_string()),
            Component::RootDir => Some("/".to_string()),
            Component::Prefix(_) => None,
        })
        .collect()
}

/// Candidate strings tested against the anchored exclude regex set.
///
/// Order is deliberate and deterministic:
/// 1. the normalized full path;
/// 2. every normalized directory prefix with a trailing `/`. For a file the
///    trailing-`/` form of its own full path is not added because the file
///    itself is not a directory; its directory prefixes are covered by this
///    loop;
/// 3. the directory-shaped full path (`<path>/`), when `is_dir` is true;
/// 4. each path component as-is;
/// 5. each non-final path component with a trailing `/`, and the final
///    component with a trailing `/` when `is_dir` is true. A component of
///    `src/target/x` is offered as `src/` and `target/`, which keeps a
///    directory expression such as `vendor/` or `^target/` working at any
///    depth, while a regular file named `foo` is never offered as `foo/` so
///    `^foo/$` only matches a directory named `foo`.
fn path_candidates(rel_path: &Path, is_dir: bool) -> Vec<String> {
    let normalized = normalize(rel_path);
    let trimmed = normalized.trim_end_matches('/');
    let mut out = Vec::new();
    if normalized.is_empty() {
        out.push(String::new());
        return out;
    }
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
        let mut acc = String::new();
        for segment in trimmed.split('/').filter(|s| !s.is_empty()) {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(segment);
            // For a regular file, only proper directory prefixes end in `/`.
            if is_dir || acc.len() < trimmed.len() {
                out.push(format!("{acc}/"));
            }
        }
        if is_dir {
            out.push(format!("{trimmed}/"));
        }
    } else {
        out.push("/".to_string());
    }

    let components = normalized_components(rel_path);
    let mut seen = Vec::new();
    for component in &components {
        if !seen.contains(component) {
            seen.push(component.clone());
        }
    }
    for component in &seen {
        out.push(component.clone());
    }
    let last = components.len().saturating_sub(1);
    for (idx, component) in components.iter().enumerate() {
        if !is_dir && idx == last {
            continue;
        }
        let with_slash = format!("{component}/");
        if !out.contains(&with_slash) {
            out.push(with_slash);
        }
    }
    out
}

/// Configure a walker to prune entries that are excluded by the
/// component/full-path contract and to apply include globs only to files.
///
/// Only the conservative [`FileFilters::is_excluded_entry_exact`] subset is
/// pruned here. Directory-shaped expressions (`target/`, `^target/`,
/// `target/|\.git/`) are deferred to the caller's post-walk
/// [`FileFilters::is_excluded_path_kind`] check so that components are never
/// pruned from the wrong depth.
pub(crate) fn configure_walker(walker: &mut WalkBuilder, root: &Path, filters: &FileFilters) {
    let filters = filters.clone();
    let root = root.to_path_buf();
    walker.filter_entry(move |entry| {
        let dir = entry.depth() == 0;
        if dir {
            return true;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(&root) else {
            return true;
        };
        let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
        if filters.is_excluded_entry_exact(rel) {
            return false;
        }
        if !is_dir && entry.file_type().is_some_and(|ft| ft.is_file()) {
            return filters.is_included_path(rel);
        }
        true
    });
}

/// Split an `--include` value by top-level commas (ignoring commas inside
/// `{...}`). Returns non-empty trimmed patterns.
pub fn split_includes(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in value.chars() {
        match ch {
            '{' => {
                depth += 1;
                current.push(ch);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth == 0 => {
                let trimmed = current.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_string());
    }
    out
}
