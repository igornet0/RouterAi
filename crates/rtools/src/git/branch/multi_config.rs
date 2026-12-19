//! `.github/branch.toml` — multi-branch policy configuration.
//!
//! One file describes policies for several branches:
//!
//! ```toml
//! [settings]
//! version = 1
//! default_policy = "managed"
//!
//! [branches.main]
//! policy = "managed"
//! include = ["src/**", "Cargo.toml"]
//! exclude = ["target/**"]
//!
//! [branches.dev]
//! policy = "managed"
//! include = ["src/**", "docs/**"]
//! ```
//!
//! The pattern semantics are identical to `.rtools/branch.toml` v1.2: the
//! document is compiled into the existing [`BranchConfig`] / [`BranchMatcher`]
//! for every entry, so validation, conflict detection and synchronization reuse
//! the same code path.
//!
//! Everything here is local (Git trees via the existing abstractions) and never
//! uses the GitHub API.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::error::GitError;

use super::config::{
    is_safe_repo_path, BranchConfig, BranchPolicy, BranchSection, PathsSection, BRANCH_CONFIG_PATH,
};
use super::config::{BranchMatcher, PolicyValidation};
use super::manifest::{is_safe_branch_name, read_blob};

/// Path of the multi-branch policy file relative to the repository root.
pub const GITHUB_BRANCH_CONFIG_PATH: &str = ".github/branch.toml";

/// Version of the `.github/branch.toml` format supported by this build.
pub const SUPPORTED_FORMAT_VERSION: i64 = 1;

/// Warnings raised while parsing `.github/branch.toml` that are not fatal.
pub const UNKNOWN_FIELD_WARNING_PREFIX: &str = "unknown field";

/// `[settings]` section of `.github/branch.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsSection {
    /// Format version. Mandatory; must equal [`SUPPORTED_FORMAT_VERSION`].
    pub version: i64,
    /// Policy used for branches that are not listed explicitly.
    #[serde(default = "default_branch_policy")]
    pub default_policy: BranchPolicy,
}

fn default_branch_policy() -> BranchPolicy {
    BranchPolicy::Managed
}

/// One `[branches.<name>]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchEntry {
    #[serde(default = "default_branch_policy")]
    pub policy: BranchPolicy,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl BranchEntry {
    /// Build an entry from an existing single-branch config.
    pub fn from_config(cfg: &BranchConfig) -> Self {
        Self {
            policy: cfg.branch.policy,
            include: cfg.paths.include.clone(),
            exclude: cfg.paths.exclude.clone(),
        }
    }

    /// Convert to the existing single-branch model (without compiling it).
    pub fn to_branch_config(&self, branch: &str) -> BranchConfig {
        BranchConfig {
            branch: BranchSection {
                name: branch.to_string(),
                policy: self.policy,
            },
            paths: PathsSection {
                include: self.include.clone(),
                exclude: self.exclude.clone(),
            },
        }
    }
}

/// Parsed `.github/branch.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MultiBranchConfig {
    pub settings: SettingsSection,
    #[serde(default)]
    pub branches: BTreeMap<String, BranchEntry>,
}

impl MultiBranchConfig {
    /// An empty configuration with default settings.
    pub fn empty() -> Self {
        Self {
            settings: SettingsSection {
                version: SUPPORTED_FORMAT_VERSION,
                default_policy: BranchPolicy::Managed,
            },
            branches: BTreeMap::new(),
        }
    }

    /// Configuration with a single explicit branch entry.
    pub fn single(branch: &str, entry: BranchEntry) -> Self {
        let mut cfg = Self::empty();
        cfg.branches.insert(branch.to_string(), entry);
        cfg
    }

    /// Parse `.github/branch.toml` strictly (errors only).
    pub fn parse(text: &str) -> Result<Self, GitError> {
        let (cfg, _warnings) = Self::parse_with_warnings(text)?;
        Ok(cfg)
    }

    /// Parse a document and return the config plus non-fatal warnings
    /// (unknown fields, which are ignored). Errors are reserved for a missing
    /// or unsupported `[settings].version`, malformed TOML, invalid branch
    /// names, invalid policies, and invalid patterns.
    pub fn parse_with_warnings(text: &str) -> Result<(Self, Vec<String>), GitError> {
        let raw: toml::Value = toml::from_str(text).map_err(|e| {
            GitError::InvalidArgument(format!("invalid {GITHUB_BRANCH_CONFIG_PATH}: {e}"))
        })?;
        let mut warnings = Vec::new();
        let Some(root) = raw.as_table() else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_BRANCH_CONFIG_PATH}: document must be a table"
            )));
        };

        // `[settings]` — the version is mandatory.
        let Some(settings_val) = root.get("settings") else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_BRANCH_CONFIG_PATH}: missing [settings] section (version is required)"
            )));
        };
        let Some(settings_tbl) = settings_val.as_table() else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_BRANCH_CONFIG_PATH}: [settings] must be a table"
            )));
        };
        for key in settings_tbl.keys() {
            if key != "version" && key != "default_policy" {
                warnings.push(format!(
                    "{UNKNOWN_FIELD_WARNING_PREFIX} [settings].{key} ignored"
                ));
            }
        }
        let version = match settings_tbl.get("version") {
            Some(v) => v.as_integer().ok_or_else(|| {
                GitError::InvalidArgument(format!(
                    "invalid {GITHUB_BRANCH_CONFIG_PATH}: [settings].version must be an integer"
                ))
            })?,
            None => {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_BRANCH_CONFIG_PATH}: [settings].version is required"
                )));
            }
        };
        if version != SUPPORTED_FORMAT_VERSION {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_BRANCH_CONFIG_PATH}: unsupported [settings].version = {version} (supported: {SUPPORTED_FORMAT_VERSION})"
            )));
        }
        let default_policy = match settings_tbl.get("default_policy") {
            None => BranchPolicy::Managed,
            Some(v) => parse_policy(v, "[settings].default_policy")?,
        };

        // `[branches.<name>]` entries.
        let mut branches = BTreeMap::new();
        if let Some(branches_val) = root.get("branches") {
            let Some(branches_tbl) = branches_val.as_table() else {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_BRANCH_CONFIG_PATH}: [branches] must be a table"
                )));
            };
            for (name, entry_val) in branches_tbl {
                if !is_safe_branch_name(name) {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid {GITHUB_BRANCH_CONFIG_PATH}: invalid branch name {name:?}"
                    )));
                }
                let Some(entry_tbl) = entry_val.as_table() else {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid {GITHUB_BRANCH_CONFIG_PATH}: [branches.{name}] must be a table"
                    )));
                };
                for key in entry_tbl.keys() {
                    if !matches!(key.as_str(), "policy" | "include" | "exclude") {
                        warnings.push(format!(
                            "{UNKNOWN_FIELD_WARNING_PREFIX} [branches.{name}].{key} ignored"
                        ));
                    }
                }
                let policy = match entry_tbl.get("policy") {
                    None => default_policy,
                    Some(v) => parse_policy(v, &format!("[branches.{name}].policy"))?,
                };
                let include = parse_string_list(entry_tbl.get("include"), name, "include")?;
                let exclude = parse_string_list(entry_tbl.get("exclude"), name, "exclude")?;
                branches.insert(
                    name.clone(),
                    BranchEntry {
                        policy,
                        include,
                        exclude,
                    },
                );
            }
        }
        for key in root.keys() {
            if key != "settings" && key != "branches" {
                warnings.push(format!("{UNKNOWN_FIELD_WARNING_PREFIX} {key} ignored"));
            }
        }

        let cfg = Self {
            settings: SettingsSection {
                version,
                default_policy,
            },
            branches,
        };
        cfg.validate()?;
        Ok((cfg, warnings))
    }

    /// Validate settings, branch names and every entry's patterns.
    pub fn validate(&self) -> Result<(), GitError> {
        if self.settings.version != SUPPORTED_FORMAT_VERSION {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_BRANCH_CONFIG_PATH}: unsupported [settings].version = {} (supported: {SUPPORTED_FORMAT_VERSION})",
                self.settings.version
            )));
        }
        for (name, entry) in &self.branches {
            if !is_safe_branch_name(name) {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_BRANCH_CONFIG_PATH}: invalid branch name {name:?}"
                )));
            }
            entry
                .to_branch_config(name)
                .compile()
                .map_err(|e| map_entry_error(name, e))?;
        }
        Ok(())
    }

    /// Entry for `branch`: an explicit `[branches.<name>]` entry wins; branches
    /// that are not listed are `unmanaged` (the default policy is used for
    /// generation, never to silently enforce a policy on an unknown branch).
    pub fn policy_for(&self, branch: &str) -> Option<BranchEntry> {
        self.branches.get(branch).cloned()
    }

    /// Whether `branch` has an explicit entry in this configuration.
    pub fn contains(&self, branch: &str) -> bool {
        self.branches.contains_key(branch)
    }

    /// Compile one entry into the existing [`BranchConfig`] model.
    pub fn to_branch_config(&self, branch: &str) -> Result<Option<BranchConfig>, GitError> {
        let Some(entry) = self.branches.get(branch) else {
            return Ok(None);
        };
        let cfg = entry.to_branch_config(branch);
        cfg.compile().map_err(|e| map_entry_error(branch, e))?;
        Ok(Some(cfg))
    }

    /// Compile every entry. Returns `(branch, config, matcher)` triples.
    pub fn compile_all(&self) -> Result<Vec<(String, BranchConfig, BranchMatcher)>, GitError> {
        let mut out = Vec::with_capacity(self.branches.len());
        for (name, entry) in &self.branches {
            let cfg = entry.to_branch_config(name);
            let matcher = cfg.compile().map_err(|e| map_entry_error(name, e))?;
            out.push((name.clone(), cfg, matcher));
        }
        Ok(out)
    }

    /// Validate one branch entry against the actual files of the branch.
    pub fn validate_entry(
        &self,
        branch: &str,
        files: &BTreeSet<String>,
    ) -> Result<PolicyValidation, GitError> {
        let Some(cfg) = self.to_branch_config(branch)? else {
            return Ok(PolicyValidation {
                branch: branch.to_string(),
                policy: "none".into(),
                valid: true,
                errors: Vec::new(),
                warnings: vec![format!(
                    "branch {branch} is not configured in {GITHUB_BRANCH_CONFIG_PATH}"
                )],
                allowed_files: 0,
                disallowed_files: Vec::new(),
                missing_required: Vec::new(),
            });
        };
        super::config::validate_config_against_files_with(&cfg, files, GITHUB_BRANCH_CONFIG_PATH)
    }

    /// Canonical TOML rendering. Branch entries are sorted by name; patterns
    /// keep their user-specified order.
    pub fn to_toml(&self) -> Result<String, GitError> {
        let mut out = String::new();
        out.push_str("# Branch policies for multiple branches.\n");
        out.push_str(&format!("# Format version: {SUPPORTED_FORMAT_VERSION}. Policy patterns use the same semantics as {BRANCH_CONFIG_PATH}.\n\n"));
        out.push_str("[settings]\n");
        out.push_str(&format!("version = {}\n", self.settings.version));
        out.push_str(&format!(
            "default_policy = \"{}\"\n",
            self.settings.default_policy.as_str()
        ));
        for (name, entry) in &self.branches {
            out.push_str(&format!("\n[branches.{}]\n", toml_key(name)));
            out.push_str(&format!("policy = \"{}\"\n", entry.policy.as_str()));
            out.push_str(&format!(
                "include = {}\n",
                toml_string_array(&entry.include)
            ));
            out.push_str(&format!(
                "exclude = {}\n",
                toml_string_array(&entry.exclude)
            ));
        }
        // Round-trip through the parser so malformed output can never be
        // written to disk.
        let _ = Self::parse(&out)?;
        Ok(out)
    }
}

impl BranchConfig {
    /// Compile a `.github/branch.toml` entry into the existing single-branch
    /// model. Returns `None` when the branch has no explicit entry.
    pub fn from_multi(multi: &MultiBranchConfig, branch: &str) -> Result<Option<Self>, GitError> {
        multi.to_branch_config(branch)
    }
}

/// How the branch policy was resolved for a branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PolicySource {
    /// Explicit `[branches.<name>]` entry in `.github/branch.toml`.
    Github,
    /// Legacy `.rtools/branch.toml` (no `.github/branch.toml`, or the branch is
    /// listed as `policy = "unmanaged"` there).
    Legacy,
    /// Neither file defines a policy for the branch.
    None,
}

impl PolicySource {
    pub fn as_str(self) -> &'static str {
        match self {
            PolicySource::Github => GITHUB_BRANCH_CONFIG_PATH,
            PolicySource::Legacy => BRANCH_CONFIG_PATH,
            PolicySource::None => "none",
        }
    }
}

/// Result of resolving the effective policy of one branch.
#[derive(Debug, Clone)]
pub struct EffectivePolicy {
    pub branch: String,
    pub source: PolicySource,
    pub config: Option<BranchConfig>,
    pub errors: Vec<String>,
}

impl EffectivePolicy {
    /// `managed`, `unmanaged`, or `none`.
    pub fn policy_str(&self) -> String {
        self.config
            .as_ref()
            .map(|c| c.branch.policy.as_str().to_string())
            .unwrap_or_else(|| "none".to_string())
    }

    /// The policy file path that applies (`None` when no config exists).
    pub fn config_path(&self) -> Option<&'static str> {
        match self.source {
            PolicySource::Github => Some(GITHUB_BRANCH_CONFIG_PATH),
            PolicySource::Legacy => Some(BRANCH_CONFIG_PATH),
            PolicySource::None => None,
        }
    }
}

/// The parsed configuration files available in a branch tree.
#[derive(Debug, Clone, Default)]
pub struct BranchConfigSet {
    pub github: Option<MultiBranchConfig>,
    pub github_error: Option<String>,
    pub github_warnings: Vec<String>,
    pub github_present: bool,
    pub legacy: Option<BranchConfig>,
    pub legacy_error: Option<String>,
    pub legacy_present: bool,
}

impl BranchConfigSet {
    /// Load both configuration files from a branch tree (never the working
    /// tree), so the policy is the one reachable from the branch itself.
    pub(crate) fn load(backend: &Backend, branch: &str) -> Result<Self, GitError> {
        let mut set = Self::default();
        if let Some(blob) = read_blob(backend, branch, GITHUB_BRANCH_CONFIG_PATH)? {
            set.github_present = true;
            match String::from_utf8(blob.bytes) {
                Ok(text) => match MultiBranchConfig::parse_with_warnings(&text) {
                    Ok((cfg, warnings)) => {
                        set.github = Some(cfg);
                        set.github_warnings = warnings;
                    }
                    Err(e) => set.github_error = Some(e.to_string()),
                },
                Err(e) => {
                    set.github_error = Some(format!(
                        "{GITHUB_BRANCH_CONFIG_PATH} is not valid UTF-8: {e}"
                    ))
                }
            }
        }
        if let Some(blob) = read_blob(backend, branch, BRANCH_CONFIG_PATH)? {
            set.legacy_present = true;
            let (cfg, err) = super::manifest::parse_config_blob(blob.bytes);
            set.legacy = cfg;
            set.legacy_error = err;
        }
        Ok(set)
    }

    /// Resolve the effective policy of `branch`.
    ///
    /// Priority (documented in `docs/Tools/git/branch-policy.md`):
    /// 1. A valid `[branches.<name>]` entry in `.github/branch.toml`.
    /// 2. Otherwise `.rtools/branch.toml` (if present) — unless
    ///    `.github/branch.toml` explicitly lists the branch as `unmanaged`.
    /// 3. Otherwise no policy.
    ///
    /// An invalid file is never silently skipped: its error is reported via
    /// [`EffectivePolicy::errors`] (callers that need a hard failure turn a
    /// non-empty `errors` into [`GitError::InvalidArgument`]).
    pub fn resolve(&self, branch: &str) -> EffectivePolicy {
        let mut errors = Vec::new();
        if self.github_error.is_some() || self.legacy_error.is_some() {
            errors.extend(config_conflict_messages(
                self.github_present,
                self.github_error.as_deref(),
                self.legacy_present,
                self.legacy_error.as_deref(),
            ));
            return EffectivePolicy {
                branch: branch.to_string(),
                source: PolicySource::None,
                config: None,
                errors,
            };
        }
        if let Some(multi) = &self.github {
            if multi.contains(branch) {
                match multi.to_branch_config(branch) {
                    Ok(Some(cfg)) => {
                        return EffectivePolicy {
                            branch: branch.to_string(),
                            source: PolicySource::Github,
                            config: Some(cfg),
                            errors,
                        };
                    }
                    Ok(None) => {}
                    Err(e) => errors.push(e.to_string()),
                }
            }
        }
        if let Some(legacy) = &self.legacy {
            return EffectivePolicy {
                branch: branch.to_string(),
                source: PolicySource::Legacy,
                config: Some(legacy.clone()),
                errors,
            };
        }
        EffectivePolicy {
            branch: branch.to_string(),
            source: PolicySource::None,
            config: None,
            errors,
        }
    }

    /// Resolve and fail loudly when either configuration file is invalid.
    pub fn resolve_strict(&self, branch: &str) -> Result<EffectivePolicy, GitError> {
        let eff = self.resolve(branch);
        if !eff.errors.is_empty() {
            return Err(GitError::InvalidArgument(eff.errors.join("; ")));
        }
        Ok(eff)
    }
}

/// Human-readable conflict diagnostics when both configuration files exist in
/// a branch and at least one of them is invalid. A valid pair is never a
/// conflict: `.github/branch.toml` has the documented priority.
pub fn config_conflict_messages(
    github_present: bool,
    github_error: Option<&str>,
    legacy_present: bool,
    legacy_error: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(e) = github_error {
        out.push(format!(
            "invalid {GITHUB_BRANCH_CONFIG_PATH}: {e}{}",
            if legacy_present {
                format!(" (while legacy {BRANCH_CONFIG_PATH} also exists in the branch; fix or remove one of the files)")
            } else {
                String::new()
            }
        ));
    }
    if let Some(e) = legacy_error {
        out.push(format!(
            "invalid {BRANCH_CONFIG_PATH}: {e}{}",
            if github_present {
                format!(" (while {GITHUB_BRANCH_CONFIG_PATH} also exists in the branch; fix the legacy file before migrating)")
            } else {
                String::new()
            }
        ));
    }
    out
}

/// Compare a legacy config with its equivalent entry of a multi-branch config.
/// Returns one diagnostic per field that differs (`policy`, `include`, `exclude`).
pub fn diff_legacy_against_entry(legacy: &BranchConfig, entry: &BranchEntry) -> Vec<String> {
    let mut diffs = Vec::new();
    if legacy.branch.policy != entry.policy {
        diffs.push(format!(
            "policy differs: {BRANCH_CONFIG_PATH} has {:?}, {GITHUB_BRANCH_CONFIG_PATH} has {:?}",
            legacy.branch.policy.as_str(),
            entry.policy.as_str()
        ));
    }
    let legacy_inc: BTreeSet<&str> = legacy.paths.include.iter().map(String::as_str).collect();
    let entry_inc: BTreeSet<&str> = entry.include.iter().map(String::as_str).collect();
    if legacy_inc != entry_inc {
        let only_legacy: Vec<&str> = legacy_inc.difference(&entry_inc).copied().collect();
        let only_entry: Vec<&str> = entry_inc.difference(&legacy_inc).copied().collect();
        diffs.push(format!(
            "include differs: only in {BRANCH_CONFIG_PATH}: {:?}; only in {GITHUB_BRANCH_CONFIG_PATH}: {:?}",
            only_legacy, only_entry
        ));
    }
    let legacy_exc: BTreeSet<&str> = legacy.paths.exclude.iter().map(String::as_str).collect();
    let entry_exc: BTreeSet<&str> = entry.exclude.iter().map(String::as_str).collect();
    if legacy_exc != entry_exc {
        let only_legacy: Vec<&str> = legacy_exc.difference(&entry_exc).copied().collect();
        let only_entry: Vec<&str> = entry_exc.difference(&legacy_exc).copied().collect();
        diffs.push(format!(
            "exclude differs: only in {BRANCH_CONFIG_PATH}: {:?}; only in {GITHUB_BRANCH_CONFIG_PATH}: {:?}",
            only_legacy, only_entry
        ));
    }
    diffs
}

/// Compose the initial multi-branch config from legacy `.rtools/branch.toml`
/// documents keyed by branch name. Used by `config import-legacy`.
pub fn compose_from_legacy(
    current: Option<&MultiBranchConfig>,
    legacy_by_branch: &BTreeMap<String, BranchConfig>,
) -> (MultiBranchConfig, BTreeMap<String, Vec<String>>) {
    let mut out = current.cloned().unwrap_or_else(MultiBranchConfig::empty);
    out.settings.version = SUPPORTED_FORMAT_VERSION;
    let mut conflicts = BTreeMap::new();
    for (branch, legacy) in legacy_by_branch {
        let entry = BranchEntry::from_config(legacy);
        if let Some(existing) = out.branches.get(branch) {
            let diffs = diff_legacy_against_entry(legacy, existing);
            if !diffs.is_empty() {
                conflicts.insert(branch.clone(), diffs);
            }
        } else {
            out.branches.insert(branch.clone(), entry);
        }
    }
    (out, conflicts)
}

/// Read `.github/branch.toml` from the working tree (not a git tree).
pub fn read_worktree_multi_config(root: &Path) -> Result<Option<String>, GitError> {
    let path = root.join(GITHUB_BRANCH_CONFIG_PATH);
    match std::fs::read_to_string(&path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(GitError::Io(e)),
    }
}

/// Validate a repository-relative output path for `config generate --output`.
/// The path must be relative, safe, end with `.toml`, and not escape the
/// repository. Returns the normalized forward-slash path.
pub fn validate_output_path(raw: &str) -> Result<String, GitError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidArgument(
            "--output must not be empty".into(),
        ));
    }
    if trimmed.starts_with('-') {
        return Err(GitError::InvalidArgument(format!(
            "option-like --output path is not allowed: {trimmed:?}"
        )));
    }
    let replaced = trimmed.replace('\\', "/");
    if replaced.starts_with('/') {
        return Err(GitError::InvalidArgument(format!(
            "--output must be relative to the repository root: {raw:?}"
        )));
    }
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    if !is_safe_repo_path(s) {
        return Err(GitError::InvalidArgument(format!(
            "--output must not contain `..`, empty or `.` components: {raw:?}"
        )));
    }
    if !s.ends_with(".toml") {
        return Err(GitError::InvalidArgument(format!(
            "--output must point to a .toml file: {raw:?}"
        )));
    }
    Ok(s.to_string())
}

/// Validated target policy for a merge: the effective source (`Github` or
/// `Legacy`) plus the compiled policy text used for reconciliation.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedBranchPolicy {
    pub source: PolicySource,
    pub path: &'static str,
    pub config: BranchConfig,
    pub matcher: BranchMatcher,
}

/// Resolve and validate the effective policy of `branch` from its Git tree
/// (never the working tree) against `files` (the actual file list of the
/// branch tree). Returns `Ok(None)` when the branch has no policy.
pub(crate) fn effective_policy_for(
    backend: &Backend,
    branch: &str,
    files: &BTreeSet<String>,
) -> Result<Option<ResolvedBranchPolicy>, GitError> {
    let set = BranchConfigSet::load(backend, branch)?;
    let eff = set.resolve_strict(branch)?;
    let Some(ref config) = eff.config else {
        return Ok(None);
    };
    let path = eff.config_path().unwrap_or(BRANCH_CONFIG_PATH);
    // The policy is validated against the branch tree's actual files, with a
    // note (warning, not error) when `.rtools/branch.toml` is absent on a
    // `.github/branch.toml`-governed branch.
    let mut validation_files = files.clone();
    if eff.source == PolicySource::Github {
        validation_files.insert(GITHUB_BRANCH_CONFIG_PATH.to_string());
    }
    let validation = super::config::validate_config_against_files_with(
        config,
        &validation_files,
        if eff.source == PolicySource::Github {
            GITHUB_BRANCH_CONFIG_PATH
        } else {
            BRANCH_CONFIG_PATH
        },
    )?;
    if !validation.valid {
        return Err(GitError::InvalidArgument(format!(
            "invalid policy for branch {branch} ({path}): {}",
            validation.errors.join("; ")
        )));
    }
    let matcher = config.compile().map_err(|e| {
        GitError::InvalidArgument(format!("invalid policy for branch {branch} ({path}): {e}"))
    })?;
    Ok(Some(ResolvedBranchPolicy {
        source: eff.source,
        path,
        config: config.clone(),
        matcher,
    }))
}

/// Parse `--branches dev,main` (comma-separated, repeatable).
pub fn parse_branch_list(values: &[String]) -> Result<Vec<String>, GitError> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if value.starts_with('-') {
            return Err(GitError::InvalidArgument(format!(
                "invalid branch name: {value:?}"
            )));
        }
        for part in value.split(',') {
            let name = part.trim();
            if name.is_empty() {
                continue;
            }
            if !is_safe_branch_name(name) {
                return Err(GitError::InvalidArgument(format!(
                    "invalid branch name: {name:?}"
                )));
            }
            if !out.iter().any(|x| x == name) {
                out.push(name.to_string());
            }
        }
    }
    Ok(out)
}

fn parse_policy(value: &toml::Value, field: &str) -> Result<BranchPolicy, GitError> {
    match value.as_str() {
        Some("managed") => Ok(BranchPolicy::Managed),
        Some("unmanaged") => Ok(BranchPolicy::Unmanaged),
        Some(other) => Err(GitError::InvalidArgument(format!(
            "invalid {GITHUB_BRANCH_CONFIG_PATH}: {field} must be \"managed\" or \"unmanaged\", got {other:?}"
        ))),
        None => Err(GitError::InvalidArgument(format!(
            "invalid {GITHUB_BRANCH_CONFIG_PATH}: {field} must be a string"
        ))),
    }
}

fn parse_string_list(
    value: Option<&toml::Value>,
    branch: &str,
    field: &str,
) -> Result<Vec<String>, GitError> {
    let Some(v) = value else {
        return Ok(Vec::new());
    };
    let Some(arr) = v.as_array() else {
        return Err(GitError::InvalidArgument(format!(
            "invalid {GITHUB_BRANCH_CONFIG_PATH}: [branches.{branch}].{field} must be an array of strings"
        )));
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_BRANCH_CONFIG_PATH}: [branches.{branch}].{field} must contain only strings"
            )));
        };
        out.push(s.to_string());
    }
    Ok(out)
}

fn map_entry_error(branch: &str, e: GitError) -> GitError {
    match e {
        GitError::InvalidArgument(msg) => GitError::InvalidArgument(format!(
            "invalid {GITHUB_BRANCH_CONFIG_PATH} near [branches.{branch}]: {msg}"
        )),
        other => other,
    }
}

/// TOML key formatting: bare keys when possible, quoted otherwise (branch
/// names may contain `/`, `.`, `+`).
fn toml_key(key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if bare {
        key.to_string()
    } else {
        let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }
}

fn toml_string_array(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let mut out = String::from("[\n");
    for item in items {
        out.push_str("    ");
        out.push_str(&toml_basic_string(item));
        out.push_str(",\n");
    }
    out.push(']');
    out
}

fn toml_basic_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[settings]
version = 1
default_policy = "managed"

[branches.main]
policy = "managed"
include = ["src/**", "Cargo.toml"]
exclude = ["target/**", ".env"]

[branches."feature/auth"]
policy = "unmanaged"
include = []
exclude = []
"#;

    #[test]
    fn parses_multi_branch_config() {
        let cfg = MultiBranchConfig::parse(SAMPLE).unwrap();
        assert_eq!(cfg.settings.version, 1);
        assert!(cfg.contains("main"));
        assert!(cfg.contains("feature/auth"));
        let main = cfg.to_branch_config("main").unwrap().unwrap();
        assert_eq!(main.branch.policy, BranchPolicy::Managed);
        assert!(main.admits("src/lib.rs").unwrap());
        assert!(!main.admits("target/x").unwrap());
        assert!(cfg.to_branch_config("feature/auth").unwrap().is_some());
        assert!(cfg.to_branch_config("dev").unwrap().is_none());
    }

    #[test]
    fn version_is_mandatory_and_checked() {
        let err =
            MultiBranchConfig::parse("[settings]\ndefault_policy = \"managed\"\n").unwrap_err();
        assert!(err.to_string().contains("version is required"), "{err}");
        let err = MultiBranchConfig::parse("[settings]\nversion = 2\n").unwrap_err();
        assert!(err.to_string().contains("unsupported"), "{err}");
        let err = MultiBranchConfig::parse("[branches.main]\npolicy = \"managed\"\n").unwrap_err();
        assert!(err.to_string().contains("missing [settings]"), "{err}");
    }

    #[test]
    fn unknown_fields_are_ignored_with_warnings() {
        let (cfg, warnings) = MultiBranchConfig::parse_with_warnings(
            r#"
[settings]
version = 1
future = true

[branches.main]
policy = "managed"
include = ["src/**"]
extra_field = 42

[branches.dev]
policy = "managed"
include = ["src/**", "docs/**"]
exclude = ["target/**"]
"#,
        )
        .unwrap();
        assert!(cfg.contains("main"));
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("future")));
        assert!(warnings.iter().any(|w| w.contains("extra_field")));
    }

    #[test]
    fn rejects_invalid_patterns_and_branch_names() {
        let err = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\ninclude = [\"../escape/**\"]\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains(".."), "{err}");
        let err = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\ninclude = [\"/abs/**\"]\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("relative"), "{err}");
        let err = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.\"-evil\"]\ninclude = [\"src/**\"]\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("invalid branch name"), "{err}");
        let err = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\npolicy = \"whatever\"\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("managed"), "{err}");
    }

    #[test]
    fn managed_entry_requires_include() {
        let err = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\npolicy = \"managed\"\ninclude = []\n",
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("include must not be empty"),
            "{err}"
        );
        MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\npolicy = \"unmanaged\"\n",
        )
        .unwrap();
    }

    #[test]
    fn toml_roundtrip_is_canonical_and_idempotent() {
        let cfg = MultiBranchConfig::parse(SAMPLE).unwrap();
        let text = cfg.to_toml().unwrap();
        let back = MultiBranchConfig::parse(&text).unwrap();
        assert_eq!(cfg, back);
        assert_eq!(text, back.to_toml().unwrap());
        // Quoted keys for names with `/`.
        assert!(text.contains("[branches.\"feature/auth\"]"));
        assert!(text.contains("[branches.main]"));
    }

    #[test]
    fn output_path_validation() {
        assert_eq!(
            validate_output_path(".github/branch.toml").unwrap(),
            ".github/branch.toml"
        );
        assert_eq!(
            validate_output_path("./.github/branch.toml").unwrap(),
            ".github/branch.toml"
        );
        for bad in [
            "",
            "/etc/x.toml",
            "../x.toml",
            "a/../../x.toml",
            "-x.toml",
            "x.yaml",
            "a//b.toml",
        ] {
            assert!(
                validate_output_path(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn branch_list_parsing() {
        let v = vec![
            "dev,main".to_string(),
            "main".to_string(),
            "release/2.5".to_string(),
        ];
        assert_eq!(
            parse_branch_list(&v).unwrap(),
            vec!["dev", "main", "release/2.5"]
        );
        assert!(parse_branch_list(&["-evil".to_string()]).is_err());
        assert!(parse_branch_list(&["a..b".to_string()]).is_err());
    }

    #[test]
    fn legacy_compose_and_conflicts() {
        let legacy = BranchConfig::parse(
            "[branch]\nname = \"main\"\npolicy = \"managed\"\n[paths]\ninclude = [\"src/**\"]\nexclude = [\"target/**\"]\n",
        )
        .unwrap();
        let mut map = BTreeMap::new();
        map.insert("main".to_string(), legacy.clone());
        let (cfg, conflicts) = compose_from_legacy(None, &map);
        assert!(conflicts.is_empty());
        assert_eq!(cfg.branches["main"], BranchEntry::from_config(&legacy));

        let existing = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\npolicy = \"managed\"\ninclude = [\"src/**\"]\nexclude = []\n",
        )
        .unwrap();
        let (_cfg, conflicts) = compose_from_legacy(Some(&existing), &map);
        assert!(conflicts["main"][0].contains("exclude differs"));
    }

    #[test]
    fn priority_resolution_and_unmanaged_override() {
        let github = MultiBranchConfig::parse(SAMPLE).unwrap();
        let legacy = BranchConfig::parse(
            "[branch]\nname = \"main\"\npolicy = \"managed\"\n[paths]\ninclude = [\"src/**\"]\n",
        )
        .unwrap();
        let set = BranchConfigSet {
            github: Some(github),
            github_present: true,
            legacy: Some(legacy),
            legacy_present: true,
            ..Default::default()
        };
        let main = set.resolve("main");
        assert_eq!(main.source, PolicySource::Github);
        assert!(main.config.unwrap().admits("Cargo.toml").unwrap());
        let dev = set.resolve("dev");
        assert_eq!(dev.source, PolicySource::Legacy);
        let auth = set.resolve("feature/auth");
        assert_eq!(auth.source, PolicySource::Github);
        assert_eq!(auth.policy_str(), "unmanaged");
    }

    #[test]
    fn full_config_roundtrip() {
        let cfg = MultiBranchConfig::parse(SAMPLE).unwrap();
        let json = serde_json::to_string(&cfg).unwrap();
        let back: MultiBranchConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn effective_policy_custom_config_path_resolution() {
        let cfg = MultiBranchConfig::parse(
            "[settings]\nversion = 1\n[branches.main]\npolicy = \"managed\"\ninclude = [\"src/**\"]\n",
        )
        .unwrap();
        let legacy = BranchConfig::parse(
            "[branch]\nname = \"main\"\npolicy = \"managed\"\n[paths]\ninclude = [\"src/**\"]\nexclude = [\"target/**\"]\n",
        )
        .unwrap();
        let set = BranchConfigSet {
            github: Some(cfg),
            github_present: true,
            legacy: Some(legacy),
            legacy_present: true,
            ..Default::default()
        };
        let eff = set.resolve("main");
        assert_eq!(eff.config_path(), Some(GITHUB_BRANCH_CONFIG_PATH));
        assert_eq!(eff.source, PolicySource::Github);
        let legacy = BranchConfig::parse(
            "[branch]\nname = \"dev\"\npolicy = \"managed\"\n[paths]\ninclude = [\"src/**\"]\nexclude = [\"target/**\"]\n",
        )
        .unwrap();
        let set2 = BranchConfigSet {
            github: Some(MultiBranchConfig::parse(
                "[settings]\nversion = 1\n[branches.main]\npolicy = \"managed\"\ninclude = [\"src/**\"]\n",
            )
            .unwrap()),
            github_present: true,
            legacy: Some(legacy),
            legacy_present: true,
            ..Default::default()
        };
        let eff = set2.resolve("dev");
        assert_eq!(eff.source, PolicySource::Legacy);
        assert_eq!(eff.config_path(), Some(BRANCH_CONFIG_PATH));
    }
}
