//! `BranchComparator` — compares two branches' policies and compositions and
//! produces the synchronization plan.
//!
//! The plan is computed purely from Git trees (source and target manifests)
//! plus the target policy, so it is deterministic and safe to compute before
//! any mutation.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::error::GitError;

use super::config::{
    detect_policy_conflicts, BranchConfig, BranchPolicy, PolicyConflict, BRANCH_CONFIG_PATH,
};
use super::manifest::{
    index_overlay_diff, is_checked_out, load_manifest, parse_config_blob, read_index_overlay,
    BranchManifest,
};
use crate::git::backend::Backend;

/// One file operation in the synchronization plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedOperation {
    pub path: String,
    /// `add` | `modify` | `remove`
    pub action: String,
    /// Source blob mode (add/modify) or previous target mode (remove).
    pub mode: Option<String>,
    /// Source blob size (add/modify) or previous target size (remove).
    pub size: Option<u64>,
    pub reason: String,
}

/// Synchronization plan: what applying `source -> target` would do to the
/// target branch's files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncPlan {
    pub source: String,
    pub target: String,
    pub target_policy_path: String,
    pub source_policy_path: Option<String>,
    pub target_commit: Option<String>,
    pub source_commit: Option<String>,
    /// Target include patterns as configured.
    pub preserve_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub additions: Vec<PlannedOperation>,
    pub modifications: Vec<PlannedOperation>,
    pub removals: Vec<PlannedOperation>,
    /// Files present in both branches and admitted by the target policy.
    pub preserved: Vec<String>,
    /// Top-level directories/files to remove (the user-facing summary).
    pub removed_paths: Vec<String>,
    pub conflicts: Vec<PolicyConflict>,
    pub has_changes: bool,
}

/// Comparison of two branch compositions for `rtools git branch diff`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchDiffReport {
    pub source: String,
    pub target: String,
    pub source_commit: Option<String>,
    pub target_commit: Option<String>,
    pub source_policy: Option<String>,
    pub target_policy: Option<String>,
    pub only_in_source: Vec<String>,
    pub only_in_target: Vec<String>,
    pub modified: Vec<String>,
    pub same: usize,
    pub source_disallowed: Vec<String>,
    pub target_disallowed: Vec<String>,
    pub source_only_patterns: Vec<String>,
    pub target_only_patterns: Vec<String>,
}

pub struct BranchComparator;

/// True when `plan` has an actual synchronization change (a policy-file
/// difference alone is not one: synchronization never writes the target
/// policy file).
pub(crate) fn has_sync_changes(plan: &SyncPlan) -> bool {
    if !plan.additions.is_empty() || !plan.removals.is_empty() {
        return true;
    }
    for op in &plan.modifications {
        if op.path != BRANCH_CONFIG_PATH {
            return true;
        }
    }
    false
}

impl BranchComparator {
    /// Build the synchronization plan for `source -> target`.
    ///
    /// The target policy decides the resulting composition:
    ///  * every source file admitted by the target policy and missing or
    ///    different in the target is added/modified;
    ///  * every target file not admitted by the target policy is removed
    ///    (except `.rtools/branch.toml`, which is the policy source and is
    ///    never removed);
    ///  * target files that are admitted and equal to the source stay.
    ///
    /// If the source has no policy, only additions/modifications are planned
    /// (nothing in the target is removed). If the target has no policy (or is
    /// `unmanaged`), the plan is empty.
    #[allow(dead_code)]
    pub(crate) fn plan(
        backend: &Backend,
        source_name: &str,
        target_name: &str,
    ) -> Result<SyncPlan, GitError> {
        if source_name == target_name {
            return Err(GitError::InvalidArgument(format!(
                "source and target are the same branch: {source_name}"
            )));
        }
        let source = load_manifest(backend, source_name)?;
        let target = load_manifest(backend, target_name)?;
        Self::plan_from_manifests(&source, &target)
    }

    /// Build the plan for `source -> target` using the *effective* state of
    /// the checked-out target: its git tree overlaid with the index (staged
    /// changes). Synchronization stages its changes in the index without
    /// committing, so after an apply the index already reflects the target's
    /// desired composition and a re-run is a no-op (idempotent).
    ///
    /// If `target` is not the currently checked-out branch (or the index
    /// cannot be read), the committed tree of `target` is used.
    pub(crate) fn plan_with_effective_target(
        backend: &Backend,
        toplevel: &Path,
        source_name: &str,
        target_name: &str,
    ) -> Result<SyncPlan, GitError> {
        if source_name == target_name {
            return Err(GitError::InvalidArgument(format!(
                "source and target are the same branch: {source_name}"
            )));
        }
        let source = load_manifest(backend, source_name)?;
        let committed = load_manifest(backend, target_name)?;
        let mut target = committed.clone();
        let mut staged_paths: Vec<String> = Vec::new();
        let mut policy_staged = false;
        if is_checked_out(backend, toplevel, target_name) {
            let (index_files, config_blob) = read_index_overlay(backend, toplevel)?;
            let overlay = index_overlay_diff(&committed, &index_files);
            let mut by_path: BTreeMap<String, super::manifest::ManifestFile> = target
                .files
                .iter()
                .cloned()
                .map(|f| (f.path.clone(), f))
                .collect();
            for (path, entry) in overlay {
                staged_paths.push(path.clone());
                match entry {
                    Some(f) => {
                        by_path.insert(path, f);
                    }
                    None => {
                        by_path.remove(&path);
                    }
                }
            }
            target.files = by_path.into_values().collect();
            target.files.sort_by(|a, b| a.path.cmp(&b.path));
            // A staged policy file supersedes the committed one, so a freshly
            // edited `.rtools/branch.toml` takes effect immediately.
            if let Some(blob) = config_blob {
                let (config, config_error) = parse_config_blob(blob);
                if committed.config != config || committed.config_error != config_error {
                    policy_staged = true;
                    target.config = config;
                    target.config_error = config_error;
                }
            }
        }
        let mut plan = Self::plan_from_manifests(&source, &target)?;
        // Synchronization never writes the target policy file: a differing
        // policy is reported as a modification (so `--apply` can run), but it
        // is staged as a user change and never makes an otherwise empty plan
        // count as "has changes".
        let policy_mod = BRANCH_CONFIG_PATH.to_string();
        if !plan.modifications.iter().any(|op| op.path == policy_mod) {
            let src_pf = source.files.iter().find(|f| f.path == policy_mod);
            let tgt_pf = target.files.iter().find(|f| f.path == policy_mod);
            let differs = match (src_pf, tgt_pf) {
                (Some(a), Some(b)) => a.oid != b.oid || a.mode != b.mode,
                (Some(_), None) | (None, Some(_)) => true,
                (None, None) => false,
            };
            if differs {
                plan.modifications.push(PlannedOperation {
                    path: policy_mod.clone(),
                    action: "modify".into(),
                    mode: tgt_pf.map(|f| f.mode.clone()),
                    size: tgt_pf.map(|f| f.size),
                    reason: "policy file differs between branches; target policy is kept".into(),
                });
                plan.modifications.sort_by(|a, b| a.path.cmp(&b.path));
            }
        }
        let _ = (&staged_paths, policy_staged);
        plan.has_changes = !plan.additions.is_empty()
            || !plan.modifications.is_empty()
            || !plan.removals.is_empty();
        Ok(plan)
    }

    pub(crate) fn plan_from_manifests(
        source: &BranchManifest,
        target: &BranchManifest,
    ) -> Result<SyncPlan, GitError> {
        let source_policy_name = source
            .config
            .as_ref()
            .map(|c| c.branch.policy.as_str().to_string());
        let target_cfg: Option<&BranchConfig> = target.config.as_ref();

        let mut conflicts: Vec<PolicyConflict> = Vec::new();
        if let Some(err) = &target.config_error {
            conflicts.push(PolicyConflict {
                kind: "invalid-target-config".into(),
                path: BRANCH_CONFIG_PATH.into(),
                message: err.clone(),
            });
        }
        if let Some(err) = &source.config_error {
            conflicts.push(PolicyConflict {
                kind: "invalid-source-config".into(),
                path: BRANCH_CONFIG_PATH.into(),
                message: err.clone(),
            });
        }

        let mut plan = SyncPlan {
            source: source.branch.clone(),
            target: target.branch.clone(),
            target_policy_path: format!("{}/{}", target.branch, BRANCH_CONFIG_PATH),
            source_policy_path: source
                .config
                .as_ref()
                .map(|_| format!("{}/{}", source.branch, BRANCH_CONFIG_PATH)),
            target_commit: target.commit.clone(),
            source_commit: source.commit.clone(),
            preserve_patterns: Vec::new(),
            exclude_patterns: Vec::new(),
            additions: Vec::new(),
            modifications: Vec::new(),
            removals: Vec::new(),
            preserved: Vec::new(),
            removed_paths: Vec::new(),
            conflicts: Vec::new(),
            has_changes: false,
        };

        let Some(target_cfg) = target_cfg else {
            if !conflicts.is_empty() {
                plan.conflicts = conflicts;
            }
            return Ok(plan);
        };
        plan.preserve_patterns = target_cfg.paths.include.clone();
        plan.exclude_patterns = target_cfg.paths.exclude.clone();

        if target_cfg.branch.policy == BranchPolicy::Unmanaged {
            if !conflicts.is_empty() {
                plan.conflicts = conflicts;
            }
            return Ok(plan);
        }

        let matcher = match target_cfg.compile() {
            Ok(m) => m,
            Err(e) => {
                conflicts.push(PolicyConflict {
                    kind: "invalid-target-config".into(),
                    path: BRANCH_CONFIG_PATH.into(),
                    message: e.to_string(),
                });
                plan.conflicts = conflicts;
                return Ok(plan);
            }
        };

        if let Some(src_cfg) = &source.config {
            conflicts.extend(detect_policy_conflicts(src_cfg, target_cfg)?);
        }
        plan.conflicts = conflicts;

        let src_map = source.file_map();
        let tgt_map = target.file_map();

        // Additions / modifications: source files admitted by the target
        // policy, compared with the target tree.
        for (path, sf) in &src_map {
            if !matcher.admits(path) {
                continue;
            }
            match tgt_map.get(path) {
                Some(tf) if tf.oid == sf.oid && tf.mode == sf.mode => {
                    plan.preserved.push(path.clone());
                }
                Some(tf) => {
                    plan.modifications.push(PlannedOperation {
                        path: path.clone(),
                        action: "modify".into(),
                        mode: Some(sf.mode.clone()),
                        size: Some(sf.size),
                        reason: format!("changed in source (was {})", tf.mode),
                    });
                }
                None => {
                    plan.additions.push(PlannedOperation {
                        path: path.clone(),
                        action: "add".into(),
                        mode: Some(sf.mode.clone()),
                        size: Some(sf.size),
                        reason: "allowed by target policy and present in source".into(),
                    });
                }
            }
        }

        // Removals: target files disallowed by the target policy. The policy
        // file itself is never removed, and nothing is removed when the source
        // has no policy at all (there is no source intent to enforce).
        if source.config.is_some() {
            for (path, tf) in &tgt_map {
                if path == BRANCH_CONFIG_PATH {
                    continue;
                }
                if matcher.admits(path) {
                    continue;
                }
                plan.removals.push(PlannedOperation {
                    path: path.clone(),
                    action: "remove".into(),
                    mode: Some(tf.mode.clone()),
                    size: Some(tf.size),
                    reason: "not allowed by target policy".into(),
                });
            }
        }

        // Collapse disallowed directories into `dir/` entries for the
        // user-facing "Files to remove" summary while keeping the full file
        // list in `removals`.
        plan.removed_paths = collapse_directories(plan.removals.iter().map(|r| r.path.as_str()));
        plan.additions.sort_by(|a, b| a.path.cmp(&b.path));
        plan.modifications.sort_by(|a, b| a.path.cmp(&b.path));
        plan.removals.sort_by(|a, b| a.path.cmp(&b.path));
        plan.preserved.sort();
        plan.has_changes = !plan.additions.is_empty()
            || !plan.modifications.is_empty()
            || !plan.removals.is_empty();
        let _ = source_policy_name;
        Ok(plan)
    }

    /// Compare two branches for `rtools git branch diff`.
    pub(crate) fn diff(
        backend: &Backend,
        source_name: &str,
        target_name: &str,
    ) -> Result<BranchDiffReport, GitError> {
        let source = load_manifest(backend, source_name)?;
        let target = load_manifest(backend, target_name)?;
        let src_map = source.file_map();
        let tgt_map = target.file_map();

        let mut only_in_source = Vec::new();
        let mut modified = Vec::new();
        let mut same = 0usize;
        for (path, sf) in &src_map {
            match tgt_map.get(path) {
                None => only_in_source.push(path.clone()),
                Some(tf) if tf.oid != sf.oid || tf.mode != sf.mode => modified.push(path.clone()),
                Some(_) => same += 1,
            }
        }
        let mut only_in_target: Vec<String> = tgt_map
            .keys()
            .filter(|p| !src_map.contains_key(*p))
            .cloned()
            .collect();
        only_in_source.sort();
        only_in_target.sort();
        modified.sort();

        let classify = |manifest: &BranchManifest| -> Vec<String> {
            let Some(cfg) = &manifest.config else {
                return Vec::new();
            };
            let Ok(m) = cfg.compile() else {
                return Vec::new();
            };
            manifest
                .files
                .iter()
                .map(|f| f.path.clone())
                .filter(|p| !m.admits(p) && p != BRANCH_CONFIG_PATH)
                .collect()
        };
        let source_disallowed = classify(&source);
        let target_disallowed = classify(&target);

        let (source_only_patterns, target_only_patterns) = match (&source.config, &target.config) {
            (Some(s), Some(t)) => (
                s.paths
                    .include
                    .iter()
                    .filter(|p| !t.paths.include.contains(p))
                    .cloned()
                    .collect(),
                t.paths
                    .include
                    .iter()
                    .filter(|p| !s.paths.include.contains(p))
                    .cloned()
                    .collect(),
            ),
            _ => (Vec::new(), Vec::new()),
        };

        Ok(BranchDiffReport {
            source: source.branch.clone(),
            target: target.branch.clone(),
            source_commit: source.commit.clone(),
            target_commit: target.commit.clone(),
            source_policy: source
                .config
                .as_ref()
                .map(|c| c.branch.policy.as_str().to_string()),
            target_policy: target
                .config
                .as_ref()
                .map(|c| c.branch.policy.as_str().to_string()),
            only_in_source,
            only_in_target,
            modified,
            same,
            source_disallowed,
            target_disallowed,
            source_only_patterns,
            target_only_patterns,
        })
    }
}

/// Collapse `docs/a.md`, `docs/sub/b.md` into `docs/` while keeping
/// single-file entries as-is.
pub(crate) fn collapse_directories<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let all: Vec<&str> = paths.collect();
    let mut out: Vec<String> = Vec::new();
    let mut seen_dirs: BTreeMap<String, bool> = BTreeMap::new();
    for p in &all {
        if let Some((dir, _)) = p.split_once('/') {
            let dir_slash = format!("{dir}/");
            if !seen_dirs.contains_key(&dir_slash) {
                seen_dirs.insert(dir_slash.clone(), true);
                out.push(dir_slash);
            }
        } else {
            out.push((*p).to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}
