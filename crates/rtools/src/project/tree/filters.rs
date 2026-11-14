//! Path filters for the tree scanner.
//!
//! - Excludes: fully anchored regex matched against the full relative path
//!   **or** any single path component (Tree-TZ §5.2).
//! - Includes: glob matched against file paths only.

use std::path::{Component, Path};

use globset::{Glob, GlobSet, GlobSetBuilder};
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

    /// `true` if `rel_path` is fully matched by an exclude regex, or any
    /// of its components is fully matched.
    pub fn is_excluded_path(&self, rel_path: &Path) -> bool {
        if self.exclude_set.is_empty() {
            return false;
        }
        let full = rel_path.to_string_lossy().replace('\\', "/");
        if self.exclude_set.is_match(&full) {
            return true;
        }
        for comp in rel_path.components() {
            let s = match comp {
                Component::Normal(os) => os.to_string_lossy().replace('\\', "/"),
                Component::CurDir => ".".to_string(),
                Component::ParentDir => "..".to_string(),
                Component::RootDir => "/".to_string(),
                Component::Prefix(_) => continue,
            };
            if self.exclude_set.is_match(&s) {
                return true;
            }
        }
        false
    }

    /// `true` if `rel_path` matches an include glob (or no include was given).
    /// Only files call this; directories are always traversed.
    pub fn is_included_path(&self, rel_path: &Path) -> bool {
        match &self.include_set {
            None => true,
            Some(set) => {
                let normalized = rel_path.to_string_lossy().replace('\\', "/");
                set.is_match(&normalized)
            }
        }
    }
}

fn anchor(pattern: &str) -> String {
    format!("^(?:{pattern})$")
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
