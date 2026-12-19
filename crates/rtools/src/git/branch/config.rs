//! `.rtools/branch.toml` — branch policy configuration.
//!
//! A managed branch carries a manifest that declares which files may exist in
//! it. The policy is intentionally simple: `[paths].include` lists allowed
//! patterns and `[paths].exclude` removes matches from that set. Everything
//! that does not match `include` (or matches `exclude`) is "disallowed" for
//! the branch and is reconciled away during synchronization.
//!
//! This module is purely local: it never talks to GitHub or the network.

use std::collections::BTreeSet;
use std::path::Path;

use globset::{Glob, GlobMatcher};
use serde::{Deserialize, Serialize};

use crate::git::error::GitError;

/// Path of the policy file relative to the repository root.
pub const BRANCH_CONFIG_PATH: &str = ".rtools/branch.toml";

/// Policy mode. Only `managed` is supported; `unmanaged` branches are left
/// alone by synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BranchPolicy {
    Managed,
    Unmanaged,
}

impl BranchPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            BranchPolicy::Managed => "managed",
            BranchPolicy::Unmanaged => "unmanaged",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchSection {
    pub name: String,
    #[serde(default = "default_policy")]
    pub policy: BranchPolicy,
}

fn default_policy() -> BranchPolicy {
    BranchPolicy::Managed
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathsSection {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// Parsed `.rtools/branch.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BranchConfig {
    pub branch: BranchSection,
    #[serde(default)]
    pub paths: PathsSection,
}

/// A single pattern compiled for matching.
#[derive(Debug, Clone)]
struct Pattern {
    raw: String,
    matcher: GlobMatcher,
}

/// Compiled policy: include/exclude patterns ready for matching.
#[derive(Debug, Clone)]
pub struct BranchMatcher {
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
}

impl BranchConfig {
    /// Parse a `.rtools/branch.toml` document.
    pub fn parse(text: &str) -> Result<Self, GitError> {
        let cfg: BranchConfig = toml::from_str(text)
            .map_err(|e| GitError::InvalidArgument(format!("invalid {BRANCH_CONFIG_PATH}: {e}")))?;
        cfg.compile()?;
        Ok(cfg)
    }

    /// Serialize the config back to a canonical TOML document.
    pub fn to_toml(&self) -> Result<String, GitError> {
        toml::to_string_pretty(self).map_err(|e| {
            GitError::InvalidArgument(format!("cannot serialize {BRANCH_CONFIG_PATH}: {e}"))
        })
    }

    /// Validate the config structure and compile the patterns.
    pub fn compile(&self) -> Result<BranchMatcher, GitError> {
        let name = self.branch.name.trim();
        if name.is_empty() {
            return Err(GitError::InvalidArgument(
                "[branch].name must not be empty".into(),
            ));
        }
        if name != self.branch.name {
            return Err(GitError::InvalidArgument(format!(
                "[branch].name must not have leading/trailing whitespace: {:?}",
                self.branch.name
            )));
        }
        if self.branch.policy == BranchPolicy::Managed && self.paths.include.is_empty() {
            return Err(GitError::InvalidArgument(
                "[paths].include must not be empty for a managed branch".into(),
            ));
        }
        let include = compile_patterns(&self.paths.include, "include")?;
        let exclude = compile_patterns(&self.paths.exclude, "exclude")?;
        Ok(BranchMatcher { include, exclude })
    }

    /// Convenience: compile and check that the policy admits a path.
    pub fn admits(&self, path: &str) -> Result<bool, GitError> {
        Ok(self.compile()?.admits(path))
    }
}

fn compile_patterns(raw: &[String], section: &str) -> Result<Vec<Pattern>, GitError> {
    let mut out = Vec::with_capacity(raw.len());
    for p in raw {
        let normalized = normalize_pattern(p).map_err(|msg| {
            GitError::InvalidArgument(format!("[paths].{section}: {msg} (pattern {p:?})"))
        })?;
        let glob = Glob::new(&normalized).map_err(|e| {
            GitError::InvalidArgument(format!("[paths].{section}: invalid glob {p:?}: {e}"))
        })?;
        out.push(Pattern {
            raw: p.clone(),
            matcher: glob.compile_matcher(),
        });
    }
    Ok(out)
}

/// Normalize a user pattern to the repository-relative, forward-slash form.
///
/// * `\` → `/`
/// * reject absolute patterns and `..` components (path traversal)
/// * strip leading `./` and `/`
/// * a trailing `/` is treated as `/**` (directory)
fn normalize_pattern(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("pattern must not be empty".into());
    }
    let replaced = trimmed.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err("pattern must be relative to the repository root".into());
    }
    for part in replaced.split('/') {
        if part == ".." {
            return Err("pattern must not contain `..` (path traversal)".into());
        }
    }
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    let s = s.trim_start_matches('/');
    if s.is_empty() {
        return Err("pattern must not be empty".into());
    }
    if s.ends_with('/') {
        return Ok(format!("{}**", s));
    }
    Ok(s.to_string())
}

impl BranchMatcher {
    /// Whether `path` (repository-relative, forward slashes) is admitted by
    /// the policy: it must match at least one include pattern and no exclude
    /// pattern. Exclude wins over include.
    pub fn admits(&self, path: &str) -> bool {
        if !is_safe_repo_path(path) {
            return false;
        }
        let included = self.include.iter().any(|p| p.matches(path));
        if !included {
            return false;
        }
        !self.exclude.iter().any(|p| p.matches(path))
    }

    /// Raw include patterns as written in the config.
    pub fn include_patterns(&self) -> Vec<&str> {
        self.include.iter().map(|p| p.raw.as_str()).collect()
    }

    /// Raw exclude patterns as written in the config.
    pub fn exclude_patterns(&self) -> Vec<&str> {
        self.exclude.iter().map(|p| p.raw.as_str()).collect()
    }
}

/// A repository-relative path is safe when it is non-empty, relative, uses
/// forward slashes, and has no `.`/`..`/empty components (no traversal).
pub fn is_safe_repo_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    path.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

impl Pattern {
    fn matches(&self, path: &str) -> bool {
        if self.matcher.is_match(path) {
            return true;
        }
        // A directory pattern (`docs/**`) also matches the directory entry
        // itself when the path has no trailing slash.
        if let Some(prefix) = self.matcher_str().strip_suffix("/**") {
            return path == prefix || path.starts_with(&format!("{prefix}/"));
        }
        false
    }

    fn matcher_str(&self) -> String {
        // `globset` matches `docs/**` against `docs/x` but not against `docs`
        // itself; keep the normalized form so the prefix check above works.
        normalize_pattern(&self.raw).unwrap_or_else(|_| self.raw.clone())
    }
}

/// Read the policy file from the working tree of a repository.
pub fn read_worktree_config(root: &Path) -> Result<Option<String>, GitError> {
    let path = root.join(BRANCH_CONFIG_PATH);
    match std::fs::read_to_string(&path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(GitError::Io(e)),
    }
}

/// A minimal conflict description between two branch policies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyConflict {
    pub kind: String,
    pub path: String,
    pub message: String,
}

/// Detect unambiguous policy conflicts for a `source -> target` sync.
///
/// Conflicts are *hard* policy errors that must stop synchronization:
///  * the source policy explicitly lists a path that the target excludes
///    (the target policy wins, but the user should be told the source and
///    target disagree — unless the source path is simply outside the target
///    include set, which is the normal case for `docs/` in `dev -> main`).
///
/// Normal "allowed in source, not allowed in target" is NOT a conflict: that
/// is exactly what synchronization reconciles. A conflict is raised when the
/// two policies are internally contradictory for the same path in a way that
/// makes the intended outcome ambiguous: e.g. the target include list and
/// target exclude list both match the same literal pattern, or the source
/// explicitly requires a file that the target explicitly excludes (a
/// deliberate conflict rather than an inherited default).
pub fn detect_policy_conflicts(
    source: &BranchConfig,
    target: &BranchConfig,
) -> Result<Vec<PolicyConflict>, GitError> {
    let src_matcher = source.compile()?;
    let tgt_matcher = target.compile()?;
    let mut conflicts = Vec::new();

    // Target-level contradiction: an exact literal include that is also
    // excluded.
    for inc in &target.paths.include {
        if inc.contains('*') || inc.contains('?') || inc.contains('[') {
            continue;
        }
        if target.paths.exclude.iter().any(|ex| ex == inc) {
            conflicts.push(PolicyConflict {
                kind: "target-contradiction".into(),
                path: inc.clone(),
                message: format!(
                    "target policy {BRANCH_CONFIG_PATH} both includes and excludes {inc:?}"
                ),
            });
        }
    }

    // Source explicitly excludes a path that the target includes as a literal
    // requirement. This means the source cannot supply what the target needs.
    for tinc in &target.paths.include {
        if tinc.contains('*') || tinc.contains('?') || tinc.contains('[') {
            continue;
        }
        if source.paths.exclude.iter().any(|ex| ex == tinc) {
            conflicts.push(PolicyConflict {
                kind: "source-excludes-target-include".into(),
                path: tinc.clone(),
                message: format!(
                    "source policy excludes {tinc:?} while the target policy requires it"
                ),
            });
        }
    }

    // Same branch name in two configs is not a conflict per se (a branch can
    // be renamed), but the target config name must match the target branch.
    if target.branch.name.trim().is_empty() {
        conflicts.push(PolicyConflict {
            kind: "empty-target-name".into(),
            path: String::new(),
            message: "target policy has an empty [branch].name".into(),
        });
    }
    if source.branch.name.trim().is_empty() {
        conflicts.push(PolicyConflict {
            kind: "empty-source-name".into(),
            path: String::new(),
            message: "source policy has an empty [branch].name".into(),
        });
    }

    let _ = (&src_matcher, &tgt_matcher);
    Ok(conflicts)
}

/// Result of validating a policy against an actual file listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyValidation {
    pub branch: String,
    pub policy: String,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub allowed_files: usize,
    pub disallowed_files: Vec<String>,
    pub missing_required: Vec<String>,
}

/// Validate a policy against the file list of a branch manifest.
pub fn validate_config_against_files(
    config: &BranchConfig,
    files: &BTreeSet<String>,
) -> Result<PolicyValidation, GitError> {
    validate_config_against_files_with(config, files, BRANCH_CONFIG_PATH)
}

/// Same as [`validate_config_against_files`], with an explicit policy file
/// path that must be present in `files` for a managed branch (used for
/// `.github/branch.toml` entries, where the legacy policy file is optional).
pub fn validate_config_against_files_with(
    config: &BranchConfig,
    files: &BTreeSet<String>,
    config_path: &str,
) -> Result<PolicyValidation, GitError> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut disallowed_files = Vec::new();
    let mut missing_required = Vec::new();

    let matcher = match config.compile() {
        Ok(m) => m,
        Err(e) => {
            errors.push(e.to_string());
            return Ok(PolicyValidation {
                branch: config.branch.name.clone(),
                policy: config.branch.policy.as_str().to_string(),
                valid: false,
                errors,
                warnings,
                allowed_files: 0,
                disallowed_files,
                missing_required,
            });
        }
    };

    if config.branch.policy == BranchPolicy::Managed && !files.contains(config_path) {
        errors.push(format!("branch manifest is missing {config_path}"));
    }

    for inc in &config.paths.include {
        if inc.contains('*') || inc.contains('?') || inc.contains('[') {
            continue;
        }
        if !files.contains(inc) {
            missing_required.push(inc.clone());
        }
    }
    if !missing_required.is_empty() {
        warnings.push(format!(
            "{} literal include pattern(s) not present in the branch: {}",
            missing_required.len(),
            missing_required.join(", ")
        ));
    }

    let mut allowed = 0usize;
    for f in files {
        if matcher.admits(f) {
            allowed += 1;
        } else {
            disallowed_files.push(f.clone());
        }
    }

    if config.branch.policy == BranchPolicy::Managed
        && !disallowed_files.is_empty()
        && !disallowed_files.contains(&config_path.to_string())
    {
        warnings.push(format!(
            "{} file(s) in the branch are outside the policy and will be removed by sync: {}",
            disallowed_files.len(),
            disallowed_files
                .iter()
                .take(20)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    Ok(PolicyValidation {
        branch: config.branch.name.clone(),
        policy: config.branch.policy.as_str().to_string(),
        valid: errors.is_empty(),
        errors,
        warnings,
        allowed_files: allowed,
        disallowed_files,
        missing_required,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BranchConfig {
        BranchConfig::parse(
            r#"
[branch]
name = "dev"
policy = "managed"

[paths]
include = ["src/**", "tests/**", "docs/**", "Cargo.toml", ".rtools/**"]
exclude = ["target/**", ".env", "*.log"]
"#,
        )
        .unwrap()
    }

    #[test]
    fn parse_and_match() {
        let cfg = sample();
        let m = cfg.compile().unwrap();
        assert!(m.admits("src/main.rs"));
        assert!(m.admits("docs/DEVELOPMENT.md"));
        assert!(m.admits("Cargo.toml"));
        assert!(m.admits(".rtools/branch.toml"));
        assert!(!m.admits("target/debug/app"));
        assert!(!m.admits(".env"));
        assert!(!m.admits("debug.log"));
        assert!(!m.admits("examples/demo.dc"));
    }

    #[test]
    fn rejects_traversal_and_absolute() {
        let err = BranchConfig::parse(
            r#"
[branch]
name = "x"
[paths]
include = ["../outside/**"]
"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains(".."));
        let err = BranchConfig::parse(
            r#"
[branch]
name = "x"
[paths]
include = ["/etc/**"]
"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("relative"));
    }

    #[test]
    fn empty_include_rejected_for_managed() {
        let res = BranchConfig::parse(
            r#"
[branch]
name = "x"
policy = "managed"
[paths]
include = []
"#,
        );
        assert!(res.is_err());
    }

    #[test]
    fn unmanaged_without_include_ok() {
        let cfg = BranchConfig::parse(
            r#"
[branch]
name = "x"
policy = "unmanaged"
[paths]
include = []
"#,
        )
        .unwrap();
        assert!(cfg.compile().is_ok());
    }

    #[test]
    fn toml_roundtrip() {
        let cfg = sample();
        let text = cfg.to_toml().unwrap();
        let back = BranchConfig::parse(&text).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn directory_pattern_matches_entry_itself() {
        let cfg = BranchConfig::parse(
            r#"
[branch]
name = "x"
[paths]
include = ["docs/**", "src/**"]
exclude = []
"#,
        )
        .unwrap();
        let m = cfg.compile().unwrap();
        assert!(m.admits("docs"));
        assert!(m.admits("docs/a.md"));
    }

    #[test]
    fn policy_conflicts_detected() {
        let src = BranchConfig::parse(
            r#"
[branch]
name = "dev"
[paths]
include = ["src/**"]
exclude = ["README.md"]
"#,
        )
        .unwrap();
        let tgt = BranchConfig::parse(
            r#"
[branch]
name = "main"
[paths]
include = ["README.md", "src/**"]
exclude = ["README.md"]
"#,
        )
        .unwrap();
        let conflicts = detect_policy_conflicts(&src, &tgt).unwrap();
        assert!(conflicts.iter().any(|c| c.kind == "target-contradiction"));
        assert!(conflicts
            .iter()
            .any(|c| c.kind == "source-excludes-target-include"));
    }

    #[test]
    fn validation_reports_disallowed_files() {
        let cfg = sample();
        let files: BTreeSet<String> = [
            "src/a.rs",
            "Cargo.toml",
            "docs/x.md",
            ".rtools/branch.toml",
            "examples/demo.dc",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let v = validate_config_against_files(&cfg, &files).unwrap();
        assert!(v.valid);
        assert_eq!(v.allowed_files, 4);
        assert_eq!(v.disallowed_files, vec!["examples/demo.dc".to_string()]);
    }

    #[test]
    fn validate_with_custom_config_path() {
        let cfg = BranchConfig::parse(
            "[branch]\nname = \"main\"\npolicy = \"managed\"\n[paths]\ninclude = [\"src/**\", \".github/branch.toml\"]\n",
        )
        .unwrap();
        let files: BTreeSet<String> = ["src/a.rs", ".github/branch.toml"]
            .into_iter()
            .map(String::from)
            .collect();
        let v = validate_config_against_files_with(&cfg, &files, ".github/branch.toml").unwrap();
        assert!(v.valid, "{:?}", v.errors);
        assert_eq!(v.allowed_files, 2);
        let v = validate_config_against_files(&cfg, &files).unwrap();
        assert!(!v.valid);
        assert!(v.errors[0].contains(BRANCH_CONFIG_PATH));
    }
}
