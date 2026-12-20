//! `rtools git merge <source> <target>` — local merge with target policy
//! validation, pre-merge plan and post-merge reconciliation.
//!
//! The merge itself is a normal two-parent Git merge performed on the
//! checked-out `target` branch (never fast-forwarded: the policy must be
//! checked on the real merge result before the merge is finalized):
//!
//! 1. **Plan** (read-only, always computed first): resolve and validate the
//!    *target policy from the target's Git tree* (never from the working
//!    tree), validate it against the target tree, compute the merge base and
//!    the expected resulting tree (source files allowed by the target policy
//!    plus the target tree), and list the tracked target files that the
//!    policy forbids.
//! 2. **Apply** (only after explicit confirmation or `--yes`): merge
//!    `source` into the checked-out `target` without committing. Merge
//!    conflicts are never resolved automatically: the merge state is
//!    cleaned up and the command reports the conflict paths.
//! 3. **Reconciliation**: after a clean merge, the actual merge result (HEAD
//!    tree; the index and working tree while uncommitted) is checked against
//!    the target policy. Tracked files that the policy forbids are removed
//!    from the index and the working tree after a backup in
//!    `<git-common-dir>/rtools-branch-backups/`; user-modified (staged,
//!    unstaged) files and untracked files are never touched. If a forbidden
//!    file cannot be reconciled safely, the command reports it and keeps the
//!    safe (uncommitted) merge state.
//! 4. **Finish**: without `--commit` the merge is left staged (merge not
//!    completed until the user reviews the result). With `--commit` (and an
//!    explicit second confirmation / `--yes`) the merge commit is created
//!    only after the policy check succeeded. Nothing is ever pushed and no
//!    Git hooks are installed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::branch::comparison::collapse_directories;
use crate::git::branch::config::{
    detect_policy_conflicts, BranchConfig, BranchMatcher, BranchPolicy, BRANCH_CONFIG_PATH,
};
use crate::git::branch::management::CommitOid;
use crate::git::branch::manifest::{is_safe_branch_name, load_manifest, resolve_branch_commit};
use crate::git::branch::multi_config::{
    effective_policy_for, BranchConfigSet, PolicySource, ResolvedBranchPolicy,
    GITHUB_BRANCH_CONFIG_PATH,
};
use crate::git::branch::safety::{BackupFile, BranchSafety, DirtyState, BACKUP_DIR_NAME};
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;
use crate::github::format::sanitize_terminal_text;

/// A tracked file that the target policy forbids (removed by reconciliation).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeRemoval {
    pub path: String,
    pub oid: String,
    pub mode: String,
    pub size: u64,
    /// `target` (already tracked in target), `source` (brought in by the
    /// merge) or `both` (present on both sides with a forbidden path).
    pub origin: String,
}

/// Pre-merge plan and the outcome of the merge. `plan_merge` fills the
/// plan fields (`applied == false`); `apply_merge` additionally fills the
/// outcome fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeReport {
    pub repository: String,
    pub source: String,
    pub target: String,
    pub source_commit: Option<String>,
    pub target_commit: Option<String>,
    pub merge_base: Option<String>,
    /// Whether a non-fast-forward merge can be performed.
    pub mergeable: bool,
    /// `up-to-date` | `fast-forward` | `normal` | `unrelated-histories` |
    /// `missing-source` | `no-commits`
    pub analysis: String,
    /// Effective target policy (resolved from the target's Git tree):
    /// `.github/branch.toml` or `.rtools/branch.toml`; `None` when the target
    /// has no policy.
    pub policy_source: Option<String>,
    pub policy_path: Option<String>,
    pub policy_valid: bool,
    pub policy_errors: Vec<String>,
    pub policy_warnings: Vec<String>,
    /// Policy conflicts between the source and target policies (the target
    /// policy wins; informational).
    pub policy_conflicts: Vec<String>,
    /// Expected resulting tree relative to the target tree.
    pub expected_additions: Vec<String>,
    pub expected_modifications: Vec<String>,
    /// Tracked files forbidden by the target policy in the expected result.
    pub expected_removals: Vec<MergeRemoval>,
    pub dirty: bool,
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
    pub warnings: Vec<String>,
    // ---- outcome (filled in by `apply_merge`) ----
    pub applied: bool,
    pub merge_performed: bool,
    pub conflicted: bool,
    pub conflicts: Vec<String>,
    /// Forbidden tracked files found in the actual merge result.
    pub forbidden: Vec<MergeRemoval>,
    /// Tracked files of the target tree that the target policy already
    /// forbids (reconciled after the merge if still present).
    pub target_forbidden: Vec<String>,
    /// Files actually removed by reconciliation.
    pub removed: Vec<String>,
    /// Files that could not be reconciled safely (left untouched, with why).
    pub skipped: Vec<String>,
    pub reconciliation_complete: bool,
    pub backup_id: Option<String>,
    pub backup_path: Option<String>,
    pub committed: bool,
    pub commit_oid: Option<String>,
    pub merge_state_cleaned: bool,
    /// A previous `rtools git merge --apply` (without `--commit`) left a
    /// reconciled, uncommitted merge in progress; `--commit` finalizes it
    /// without re-running the merge.
    pub pending_merge: bool,
    // ---- optional local CI (`--ci`) ----
    /// Whether the local CI was requested for this merge.
    pub ci_requested: bool,
    /// `passed` | `failed` | `error` when CI ran; `None` otherwise.
    pub ci_status: Option<String>,
    /// Run id of the CI run in `.rtools/ci/runs/<run_id>/`.
    pub ci_run_id: Option<String>,
    /// Exit code of the CI run (0 — passed, 1 — failed).
    pub ci_exit_code: Option<i32>,
    /// Policy applied when CI failed: `keep` (leave the reconciled merge
    /// uncommitted for fixing) or `abort` (abort the merge and leave the
    /// branch unchanged).
    pub ci_on_fail: Option<String>,
    /// What actually happened to the merge after a failed CI:
    /// `kept-uncommitted` | `aborted` | `kept` (not committed, not aborted).
    pub ci_action: Option<String>,
    /// The CI run report (stages, logs, durations, errors).
    pub ci_report: Option<crate::git::ci::CiRunReport>,
}

impl MergeReport {
    fn new(repo: &RepoHandle, source: &str, target: &str) -> Self {
        Self {
            repository: repo.toplevel.to_string_lossy().into_owned(),
            source: source.to_string(),
            target: target.to_string(),
            source_commit: None,
            target_commit: None,
            merge_base: None,
            mergeable: false,
            analysis: String::new(),
            policy_source: None,
            policy_path: None,
            policy_valid: false,
            policy_errors: Vec::new(),
            policy_warnings: Vec::new(),
            policy_conflicts: Vec::new(),
            expected_additions: Vec::new(),
            expected_modifications: Vec::new(),
            expected_removals: Vec::new(),
            dirty: false,
            staged: Vec::new(),
            unstaged: Vec::new(),
            untracked: Vec::new(),
            warnings: Vec::new(),
            applied: false,
            merge_performed: false,
            conflicted: false,
            conflicts: Vec::new(),
            forbidden: Vec::new(),
            target_forbidden: Vec::new(),
            removed: Vec::new(),
            skipped: Vec::new(),
            reconciliation_complete: true,
            backup_id: None,
            backup_path: None,
            committed: false,
            commit_oid: None,
            merge_state_cleaned: false,
            pending_merge: false,
            ci_requested: false,
            ci_status: None,
            ci_run_id: None,
            ci_exit_code: None,
            ci_on_fail: None,
            ci_action: None,
            ci_report: None,
        }
    }
}

fn validate_branch_name(name: &str) -> Result<(), GitError> {
    if !is_safe_branch_name(name) {
        return Err(GitError::InvalidArgument(format!(
            "invalid branch name: {name:?}"
        )));
    }
    Ok(())
}

fn current_branch(repo: &RepoHandle) -> Result<Option<String>, GitError> {
    match &repo.backend {
        Backend::Libgit2(r) => Ok(r
            .head()
            .ok()
            .filter(|h| h.is_branch())
            .and_then(|h| h.shorthand().ok().map(|s| s.to_string()))),
        Backend::Cli { toplevel } => {
            let out = run_git(toplevel, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_default();
            let s = String::from_utf8_lossy(&out).trim().to_string();
            Ok(if s.is_empty() { None } else { Some(s) })
        }
    }
}

fn oid(text: &str) -> Option<CommitOid> {
    CommitOid::parse(text)
}

fn branch_oid(repo: &RepoHandle, branch: &str) -> Option<CommitOid> {
    let commit = resolve_branch_commit(&repo.backend, branch)
        .ok()
        .flatten()?;
    oid(&commit)
}

/// Merge base of two commits (`None` when histories are unrelated).
fn merge_base(repo: &RepoHandle, a: &CommitOid, b: &CommitOid) -> Option<CommitOid> {
    match &repo.backend {
        Backend::Libgit2(r) => r
            .merge_base(a.to_git2().ok()?, b.to_git2().ok()?)
            .ok()
            .map(CommitOid::from_git2),
        Backend::Cli { toplevel } => {
            let out = run_git(toplevel, &["merge-base", a.as_str(), b.as_str()]).ok()?;
            oid(&String::from_utf8_lossy(&out))
        }
    }
}

fn is_ancestor(repo: &RepoHandle, ancestor: &CommitOid, descendant: &CommitOid) -> bool {
    if ancestor == descendant {
        return true;
    }
    match &repo.backend {
        Backend::Libgit2(r) => match (descendant.to_git2(), ancestor.to_git2()) {
            (Ok(d), Ok(a)) => r.graph_descendant_of(d, a).unwrap_or(false),
            _ => false,
        },
        Backend::Cli { toplevel } => run_git(
            toplevel,
            &[
                "merge-base",
                "--is-ancestor",
                ancestor.as_str(),
                descendant.as_str(),
            ],
        )
        .is_ok(),
    }
}

fn dirty_state(repo: &RepoHandle) -> DirtyState {
    BranchSafety::dirty_state(&repo.backend, &repo.toplevel).unwrap_or_default()
}

/// Policy files are never removed by reconciliation: the target policy file
/// (and the legacy one) is the source of the composition itself.
fn is_policy_path(path: &str) -> bool {
    path == GITHUB_BRANCH_CONFIG_PATH || path == BRANCH_CONFIG_PATH
}

fn removal_origin(source_has: bool, target_has: bool) -> String {
    match (source_has, target_has) {
        (true, true) => "both".into(),
        (true, false) => "source".into(),
        _ => "target".into(),
    }
}

/// Read-only plan for `rtools git merge <source> <target>`.
pub(crate) fn plan_merge(
    repo: &RepoHandle,
    source: &str,
    target: &str,
) -> Result<MergeReport, GitError> {
    validate_branch_name(source)?;
    validate_branch_name(target)?;
    if source == target {
        return Err(GitError::InvalidArgument(format!(
            "source and target are the same branch: {source}"
        )));
    }
    let mut report = MergeReport::new(repo, source, target);
    let backend = &repo.backend;

    // Source must exist (the target is checked separately so a missing target
    // is reported before anything else).
    if branch_oid(repo, target).is_none() {
        // A branch with no commit is not merged into; an unknown name is an
        // error either way.
        return Err(GitError::NotFound(format!(
            "branch not found or has no commits: {target}"
        )));
    }
    let Some(source_oid) = branch_oid(repo, source) else {
        report.analysis = "missing-source".into();
        report.warnings.push(format!(
            "source branch {source} not found or has no commits"
        ));
        return Ok(report);
    };
    let target_oid = branch_oid(repo, target).expect("checked above");
    let source_manifest = load_manifest(backend, source)?;
    let target_manifest = load_manifest(backend, target)?;
    report.source_commit = Some(source_oid.to_string());
    report.target_commit = Some(target_oid.to_string());

    // Histories: merge base and merge analysis.
    if is_ancestor(repo, &source_oid, &target_oid) {
        report.analysis = "up-to-date".into();
        report.merge_base = Some(source_oid.to_string());
    } else if is_ancestor(repo, &target_oid, &source_oid) {
        report.analysis = "fast-forward".into();
        report.merge_base = Some(target_oid.to_string());
        report.mergeable = true;
        report.warnings.push(
            "source is ahead of target; the merge is still created with --no-ff so the target policy is checked before the merge is finalized"
                .into(),
        );
    } else if let Some(base) = merge_base(repo, &source_oid, &target_oid) {
        report.analysis = "normal".into();
        report.merge_base = Some(base.to_string());
        report.mergeable = true;
    } else {
        report.analysis = "unrelated-histories".into();
        report.mergeable = true;
        report.warnings.push(
            "source and target have no common ancestor; every file of both trees is part of the merge result"
                .into(),
        );
    }

    // Target policy from the target's Git tree (never from the working tree).
    let target_files = target_manifest.paths();
    match effective_policy_for(backend, target, &target_files) {
        Ok(Some(policy)) => {
            report.policy_source = Some(policy.path.to_string());
            report.policy_path = Some(policy.path.to_string());
            report.policy_valid = true;
            // `effective_policy_for` already validated the policy against the
            // target's Git tree (patterns compile; a managed branch carries
            // its policy file). Recompute the informational disallowed files.
            let mut validation_files = target_files.clone();
            // The policy file of the branch counts as present: the legacy
            // resolution model shares one `.rtools/branch.toml` across
            // branches, so a branch without its own copy is still valid.
            if policy.source == PolicySource::Github {
                validation_files.insert(GITHUB_BRANCH_CONFIG_PATH.to_string());
            } else {
                validation_files.insert(BRANCH_CONFIG_PATH.to_string());
            }
            match crate::git::branch::config::validate_config_against_files_with(
                &policy.config,
                &validation_files,
                if policy.source == PolicySource::Github {
                    GITHUB_BRANCH_CONFIG_PATH
                } else {
                    BRANCH_CONFIG_PATH
                },
            ) {
                Ok(validation) => {
                    let disallowed_count = validation.disallowed_files.len();
                    report.target_forbidden =
                        if policy.config.branch.policy == BranchPolicy::Managed {
                            validation
                                .disallowed_files
                                .iter()
                                .filter(|p| !is_policy_path(p))
                                .cloned()
                                .collect()
                        } else {
                            Vec::new()
                        };
                    let has_outside_warning = validation
                        .warnings
                        .iter()
                        .any(|w| w.contains("outside the policy"));
                    report.policy_warnings.extend(validation.warnings);
                    if validation.valid
                        && policy.config.branch.policy == BranchPolicy::Managed
                        && (disallowed_count > 0 || has_outside_warning)
                    {
                        // The policy file of the branch itself is not a
                        // reconciliation candidate.
                        let outside: Vec<&String> = validation
                            .disallowed_files
                            .iter()
                            .filter(|p| !is_policy_path(p))
                            .collect();
                        let outside_count =
                            outside.len().max(if has_outside_warning { 1 } else { 0 });
                        report.warnings.push(format!(
                            "target {target}: {outside_count} tracked file(s) are outside the target policy and will be reconciled (removed) after the merge{}",
                            if outside.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    ": {}",
                                    outside
                                        .iter()
                                        .map(|p| p.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                )
                            }
                        ));
                    }
                    if !validation.valid {
                        report.policy_valid = false;
                        report.policy_errors.extend(validation.errors);
                    }
                }
                Err(e) => {
                    report.policy_valid = false;
                    report.policy_errors.push(e.to_string());
                }
            }
            if policy.source == PolicySource::Github {
                if let Ok(set) = BranchConfigSet::load(backend, target) {
                    report
                        .policy_warnings
                        .extend(set.github_warnings.iter().cloned());
                    if set.legacy_present {
                        report.warnings.push(format!(
                            "target {target} has both {GITHUB_BRANCH_CONFIG_PATH} and legacy {BRANCH_CONFIG_PATH}; {GITHUB_BRANCH_CONFIG_PATH} decides"
                        ));
                    }
                }
            }
            if policy.config.branch.policy == BranchPolicy::Unmanaged {
                report.warnings.push(format!(
                    "target {target} has policy unmanaged: no reconciliation will be performed"
                ));
            } else {
                let src_map = source_manifest.file_map();
                let tgt_map = target_manifest.file_map();
                // Paths that exist in both trees with different content are
                // only "modifications" when the target policy admits them;
                // forbidden paths are reported through `expected_removals`.
                // A forbidden path of the target tree (already tracked in the
                // target) is also listed there even if the source lacks it.
                let mut all_paths: BTreeSet<&str> = BTreeSet::new();
                all_paths.extend(src_map.keys().map(String::as_str));
                all_paths.extend(tgt_map.keys().map(String::as_str));
                for p in &report.target_forbidden {
                    all_paths.insert(p.as_str());
                }
                for path in all_paths {
                    let sf = src_map.get(path).copied();
                    let tf = tgt_map.get(path).copied();
                    if policy.matcher.admits(path) || is_policy_path(path) {
                        match (sf, tf) {
                            (Some(_), None) => report.expected_additions.push(path.to_string()),
                            (Some(s), Some(t)) if s.oid != t.oid || s.mode != t.mode => {
                                report.expected_modifications.push(path.to_string());
                            }
                            _ => {}
                        }
                    } else {
                        // Forbidden by the target policy. The blob of the
                        // merged result is guessed from the target (or
                        // source) until the real merge runs.
                        let (blob, origin) = match (sf, tf) {
                            (Some(s), None) => (&s.oid, removal_origin(true, false)),
                            (None, Some(t)) => (&t.oid, removal_origin(false, true)),
                            (Some(_), Some(t)) => (&t.oid, removal_origin(true, true)),
                            (None, None) => continue,
                        };
                        report.expected_removals.push(MergeRemoval {
                            path: path.to_string(),
                            oid: blob.clone(),
                            mode: tf.or(sf).map(|f| f.mode.clone()).unwrap_or_default(),
                            size: tf.or(sf).map(|f| f.size).unwrap_or(0),
                            origin,
                        });
                    }
                }

                // Informational: source/target policy disagreement.
                if let Some(src_cfg) = &source_manifest.config {
                    match detect_policy_conflicts(src_cfg, &policy.config) {
                        Ok(conflicts) => {
                            report.policy_conflicts =
                                conflicts.into_iter().map(|c| c.message).collect()
                        }
                        Err(e) => report.policy_errors.push(e.to_string()),
                    }
                }
            }
        }
        Ok(None) => {
            report.policy_valid = true;
            report.warnings.push(format!(
                "target branch {target} has no policy: the merge is not reconciled"
            ));
        }
        Err(e) => {
            report.policy_valid = false;
            report.policy_errors.push(e.to_string());
        }
    }
    report.expected_additions.sort();
    report.expected_modifications.sort();
    report.expected_removals.sort_by(|a, b| a.path.cmp(&b.path));

    let dirty = dirty_state(repo);
    report.dirty = !dirty.is_clean();
    report.staged = dirty.staged;
    report.unstaged = dirty.unstaged;
    report.untracked = dirty.untracked;
    if pending_merge_for(repo, source, target) {
        report.pending_merge = true;
        report.warnings.push(format!(
            "an uncommitted merge of {source} into {target} is in progress; re-run with --apply --commit --yes to create the merge commit"
        ));
    } else if !report.staged.is_empty() || !report.unstaged.is_empty() {
        report.warnings.push(format!(
            "working tree has {} staged and {} unstaged path(s); the merge refuses to start on a dirty working tree",
            report.staged.len(),
            report.unstaged.len()
        ));
    }
    if !report.untracked.is_empty() {
        report.warnings.push(format!(
            "{} untracked file(s) in the working tree are never touched by the merge",
            report.untracked.len()
        ));
    }
    let current = current_branch(repo)?;
    if current.as_deref() != Some(target) && !report.pending_merge {
        report.warnings.push(format!(
            "target branch {target} is not checked out (current: {}); check it out before applying",
            current.as_deref().unwrap_or("detached HEAD")
        ));
    }
    Ok(report)
}

fn index_entries(
    backend: &Backend,
    toplevel: &Path,
) -> Result<Vec<(String, String, String, u64)>, GitError> {
    match backend {
        Backend::Libgit2(repo) => {
            let index = repo.index()?;
            let mut out = Vec::new();
            for entry in index.iter() {
                let path = String::from_utf8_lossy(&entry.path).to_string();
                let blob = repo.find_blob(entry.id).ok();
                let size = blob.map(|b| b.size() as u64).unwrap_or(0);
                out.push((
                    path,
                    entry.id.to_string(),
                    format!("{:o}", entry.mode),
                    size,
                ));
            }
            Ok(out)
        }
        Backend::Cli { .. } => {
            let data = run_git(toplevel, &["ls-files", "--stage", "-z"])?;
            let mut out = Vec::new();
            for rec in data.split(|b| *b == 0) {
                if rec.is_empty() {
                    continue;
                }
                let Some(tab) = rec.iter().position(|b| *b == b'\t') else {
                    continue;
                };
                let meta = String::from_utf8_lossy(&rec[..tab]);
                let path = String::from_utf8_lossy(&rec[tab + 1..]).to_string();
                let mut parts = meta.split_whitespace();
                let mode = parts.next().unwrap_or("100644").to_string();
                let oid = parts.next().unwrap_or("").to_string();
                let stage = parts.next().unwrap_or("0");
                if stage != "0" {
                    continue;
                }
                let size = run_git(toplevel, &["cat-file", "-s", &oid])
                    .ok()
                    .and_then(|b| String::from_utf8_lossy(&b).trim().parse::<u64>().ok())
                    .unwrap_or(0);
                out.push((path, oid, mode, size));
            }
            Ok(out)
        }
    }
}

fn index_has_conflicts(backend: &Backend, toplevel: &Path) -> Vec<String> {
    match backend {
        Backend::Libgit2(repo) => {
            let mut paths = BTreeSet::new();
            if let Ok(index) = repo.index() {
                if let Ok(conflicts) = index.conflicts() {
                    for conflict in conflicts.flatten() {
                        if let Some(e) = conflict.our.or(conflict.their).or(conflict.ancestor) {
                            paths.insert(String::from_utf8_lossy(&e.path).to_string());
                        }
                    }
                }
            }
            paths.into_iter().collect()
        }
        Backend::Cli { .. } => {
            let out = run_git(toplevel, &["diff", "--name-only", "--diff-filter=U", "-z"])
                .unwrap_or_default();
            let mut paths: Vec<String> = out
                .split(|b| *b == 0)
                .filter(|s| !s.is_empty())
                .map(|s| String::from_utf8_lossy(s).to_string())
                .collect();
            paths.sort();
            paths.dedup();
            paths
        }
    }
}

fn merge_in_progress(backend: &Backend, toplevel: &Path) -> bool {
    match backend {
        Backend::Libgit2(repo) => repo.state() != git2::RepositoryState::Clean,
        Backend::Cli { .. } => {
            let gitdir = run_git(toplevel, &["rev-parse", "--git-dir"])
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                .unwrap_or_default();
            if gitdir.is_empty() {
                return false;
            }
            let p = PathBuf::from(gitdir);
            let dir = if p.is_absolute() { p } else { toplevel.join(p) };
            dir.join("MERGE_HEAD").exists()
        }
    }
}

/// Marker written next to `MERGE_HEAD` once an `rtools git merge --apply`
/// (without `--commit`) finished reconciliation. It records which merge is
/// pending so `--commit` can finalize exactly that state and nothing else.
const PENDING_MERGE_FILE: &str = "rtools-merge-state";

fn git_dir(backend: &Backend, toplevel: &Path) -> Option<PathBuf> {
    match backend {
        Backend::Libgit2(r) => Some(r.path().to_path_buf()),
        Backend::Cli { .. } => {
            let gitdir = run_git(toplevel, &["rev-parse", "--git-dir"])
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                .unwrap_or_default();
            if gitdir.is_empty() {
                return None;
            }
            let p = PathBuf::from(gitdir);
            Some(if p.is_absolute() { p } else { toplevel.join(p) })
        }
    }
}

fn write_pending_marker(backend: &Backend, toplevel: &Path, source: &str, target: &str) {
    let Some(dir) = git_dir(backend, toplevel) else {
        return;
    };
    let marker = format!("{source}\n{target}\n");
    let _ = std::fs::write(dir.join(PENDING_MERGE_FILE), marker);
}

fn pending_marker(backend: &Backend, toplevel: &Path) -> Option<(String, String)> {
    let dir = git_dir(backend, toplevel)?;
    let text = std::fs::read_to_string(dir.join(PENDING_MERGE_FILE)).ok()?;
    let mut lines = text.lines();
    let source = lines.next()?.trim().to_string();
    let target = lines.next()?.trim().to_string();
    if source.is_empty() || target.is_empty() {
        return None;
    }
    Some((source, target))
}

fn clear_pending_marker(backend: &Backend, toplevel: &Path) {
    if let Some(dir) = git_dir(backend, toplevel) {
        let _ = std::fs::remove_file(dir.join(PENDING_MERGE_FILE));
    }
}

/// True when `HEAD` is on `target`, a merge is in progress and it is the
/// uncommitted, already reconciled merge of `source` into `target`.
pub(crate) fn pending_merge_for(repo: &RepoHandle, source: &str, target: &str) -> bool {
    if current_branch(repo).ok().flatten().as_deref() != Some(target) {
        return false;
    }
    if !merge_in_progress(&repo.backend, &repo.toplevel) {
        return false;
    }
    pending_marker(&repo.backend, &repo.toplevel) == Some((source.to_string(), target.to_string()))
}

fn cleanup_merge_state(backend: &Backend, toplevel: &Path) -> Result<(), GitError> {
    clear_pending_marker(backend, toplevel);
    match backend {
        Backend::Libgit2(repo) => {
            if repo.state() != git2::RepositoryState::Clean {
                repo.cleanup_state()?;
            }
            Ok(())
        }
        Backend::Cli { .. } => {
            if merge_in_progress(backend, toplevel) {
                let _ = run_git(toplevel, &["merge", "--abort"]);
            }
            Ok(())
        }
    }
}

/// Abort an in-progress merge and restore the index and the working tree to
/// `HEAD` (the pre-merge state of the checked-out branch).
///
/// `cleanup_merge_state` only drops the merge state (`MERGE_HEAD`,
/// `MERGE_MSG`, ...); libgit2 leaves the merged/conflicted index and the
/// working tree in place, so the branch would still carry the other branch's
/// files. A hard reset to `HEAD` restores the branch; untracked files are
/// not touched.
fn abort_merge_state(backend: &Backend, toplevel: &Path) -> Result<(), GitError> {
    let was_merging = merge_in_progress(backend, toplevel);
    cleanup_merge_state(backend, toplevel)?;
    match backend {
        Backend::Libgit2(repo) => {
            if was_merging || repo.state() != git2::RepositoryState::Clean {
                let head = repo.head()?.peel(git2::ObjectType::Commit)?;
                repo.reset(&head, git2::ResetType::Hard, None)?;
            }
            Ok(())
        }
        Backend::Cli { toplevel } => {
            // `git merge --abort` already restored the branch when a merge was
            // in progress; a leftover merge state is cleaned up here.
            if !was_merging && merge_in_progress(backend, toplevel) {
                let _ = run_git(toplevel, &["merge", "--abort"]);
            }
            Ok(())
        }
    }
}

/// Run the Git merge without committing. `Ok(Ok(()))` means a clean
/// uncommitted merge result; `Ok(Err(conflicts))` means the merge hit
/// conflicts (never auto-resolved): the merge state was cleaned up and the
/// branch is back at its pre-merge tree.
fn perform_merge(repo: &RepoHandle, source: &str) -> Result<Result<(), Vec<String>>, GitError> {
    match &repo.backend {
        Backend::Libgit2(r) => {
            let full = format!("refs/heads/{source}");
            let reference = r
                .find_reference(&full)
                .map_err(|_| GitError::NotFound(format!("branch not found: {source}")))?;
            let annotated = r.reference_to_annotated_commit(&reference)?;
            // libgit2's `Repository::merge` always records a real merge (it
            // never fast-forwards HEAD), which is exactly what we need: the
            // target policy is checked on the merge result before the merge
            // commit is created.
            let mut opts = git2::MergeOptions::new();
            let mut checkout = git2::build::CheckoutBuilder::new();
            checkout.force();
            let result = r.merge(&[&annotated], Some(&mut opts), Some(&mut checkout));
            let conflicts = index_has_conflicts(&repo.backend, &repo.toplevel);
            if !conflicts.is_empty() {
                // `cleanup_state` drops MERGE_HEAD/MERGE_MSG but keeps the
                // conflicted index and working tree: abort restores HEAD so
                // the branch is back at its pre-merge tree.
                abort_merge_state(&repo.backend, &repo.toplevel)?;
                return Ok(Err(conflicts));
            }
            match result {
                Ok(()) => Ok(Ok(())),
                Err(e) => {
                    abort_merge_state(&repo.backend, &repo.toplevel)?;
                    Err(GitError::Git(e))
                }
            }
        }
        Backend::Cli { toplevel } => {
            // `git merge --no-commit --no-ff` never completes the merge and
            // never resolves conflicts.
            let result = run_git(
                toplevel,
                &[
                    "merge",
                    "--no-commit",
                    "--no-ff",
                    "--no-edit",
                    &format!("refs/heads/{source}"),
                ],
            );
            let conflicts = index_has_conflicts(&repo.backend, toplevel);
            if !conflicts.is_empty() {
                cleanup_merge_state(&repo.backend, toplevel)?;
                return Ok(Err(conflicts));
            }
            match result {
                Ok(_) => Ok(Ok(())),
                Err(e) => {
                    cleanup_merge_state(&repo.backend, toplevel)?;
                    Err(e)
                }
            }
        }
    }
}

fn remove_from_index(backend: &Backend, toplevel: &Path, path: &str) -> Result<(), GitError> {
    match backend {
        Backend::Libgit2(r) => {
            let mut index = r.index()?;
            // A path that is not in the index is already reconciled.
            if index.get_path(Path::new(path), 0).is_some() {
                index.remove_path(Path::new(path))?;
                index.write()?;
            }
            Ok(())
        }
        Backend::Cli { .. } => {
            // `-f` also removes paths that the merge staged as new additions;
            // only the index entry is dropped, the working-tree file is
            // handled (and validated) separately.
            run_git(
                toplevel,
                &[
                    "rm",
                    "--cached",
                    "--force",
                    "--quiet",
                    "--ignore-unmatch",
                    "--",
                    path,
                ],
            )?;
            Ok(())
        }
    }
}

fn prune_empty_dirs(toplevel: &Path, removed: &[String]) {
    let mut dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for p in removed {
        let mut cur = Path::new(p).parent().map(Path::to_path_buf);
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() {
                break;
            }
            dirs.insert(dir.clone());
            cur = dir.parent().map(Path::to_path_buf);
        }
    }
    let mut dirs: Vec<PathBuf> = dirs.into_iter().collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for dir in dirs {
        let abs = toplevel.join(&dir);
        if let Ok(mut rd) = std::fs::read_dir(&abs) {
            if rd.next().is_none() {
                let _ = std::fs::remove_dir(&abs);
            }
        }
    }
}

/// Apply the merge after explicit confirmation.
///
/// * `commit` — create the merge commit once policy reconciliation succeeded.
///   Without it the clean merge stays staged/uncommitted (`MERGE_HEAD`).
///
/// Refuses to start when the target is not checked out, the working tree has
/// staged/unstaged user changes, a merge is already in progress, the target
/// policy is invalid, or untracked files would be overwritten by the merge.
pub(crate) fn apply_merge(
    repo: &RepoHandle,
    source: &str,
    target: &str,
    commit: bool,
) -> Result<MergeReport, GitError> {
    apply_merge_with_ci(repo, source, target, commit, None)
}

/// What to do with the uncommitted merge when the optional local CI fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CiOnFail {
    /// Leave the reconciled merge uncommitted so the user can fix the
    /// failure and commit (or abort) it manually.
    Keep,
    /// Abort the merge (`git merge --abort`) and leave the branch unchanged.
    Abort,
}

impl CiOnFail {
    pub fn as_str(self) -> &'static str {
        match self {
            CiOnFail::Keep => "keep",
            CiOnFail::Abort => "abort",
        }
    }

    pub fn parse(s: &str) -> Result<Self, GitError> {
        match s {
            "keep" => Ok(CiOnFail::Keep),
            "abort" => Ok(CiOnFail::Abort),
            other => Err(GitError::InvalidArgument(format!(
                "invalid --ci-on-fail value {other:?}: expected keep or abort"
            ))),
        }
    }
}

/// `rtools git merge --apply --ci`: perform the merge, reconcile the result
/// against the target policy, run the local CI on the reconciled result and
/// only then decide about the merge commit.
///
/// * `ci_on_fail = None` — no CI (the previous behaviour).
/// * `Some(policy)` — CI runs after reconciliation, before any commit.
///   - CI passed → the merge is finalized as requested (`commit` → merge
///     commit; otherwise the uncommitted, reconciled merge is left for
///     review).
///   - CI failed → the merge is **not** committed. With [`CiOnFail::Keep`]
///     the reconciled merge stays uncommitted (and is marked as pending) so
///     the user can fix the failure and commit it manually or re-run
///     `--commit --yes`; with [`CiOnFail::Abort`] the merge is aborted and
///     the branch is left unchanged. The failure is reported in the
///     `ci_*` fields and is never treated as a reason to silently discard
///     or keep the merge: the caller decides via `--ci-on-fail`.
pub(crate) fn apply_merge_with_ci(
    repo: &RepoHandle,
    source: &str,
    target: &str,
    commit: bool,
    ci_on_fail: Option<CiOnFail>,
) -> Result<MergeReport, GitError> {
    validate_branch_name(source)?;
    validate_branch_name(target)?;
    if source == target {
        return Err(GitError::InvalidArgument(format!(
            "source and target are the same branch: {source}"
        )));
    }
    let mut report = plan_merge(repo, source, target)?;
    let backend = &repo.backend;
    let toplevel = &repo.toplevel;

    // The target policy is the one committed in the target's Git tree. A
    // `.github/branch.toml` that exists only in the working tree has not
    // been committed to the target yet: the merge must not silently use it
    // (it could even be reconciled away as an unadmitted tracked file).
    if report.policy_source.is_none() && toplevel.join(GITHUB_BRANCH_CONFIG_PATH).exists() {
        report.warnings.push(format!(
            "{GITHUB_BRANCH_CONFIG_PATH} exists in the working tree but is not committed to target {target}; commit it to the target branch first for the merge to apply its policy"
        ));
    }

    if report.analysis == "missing-source" {
        return Err(GitError::NotFound(format!("branch not found: {source}")));
    }
    if !report.policy_valid || !report.policy_errors.is_empty() {
        let detail = if report.policy_errors.is_empty() {
            "policy could not be validated".to_string()
        } else {
            report.policy_errors.join("; ")
        };
        return Err(GitError::InvalidArgument(format!(
            "target policy is invalid: {detail}"
        )));
    }
    // When the target has no policy at all, the merge is performed without
    // reconciliation (the plan carries a warning about it).
    let current = current_branch(repo)?;
    if current.as_deref() != Some(target) {
        return Err(GitError::InvalidArgument(format!(
            "target branch {target} is not checked out (current branch: {}); check it out before merging",
            current.as_deref().unwrap_or("detached HEAD")
        )));
    }
    if merge_in_progress(backend, toplevel) {
        if pending_merge_for(repo, source, target) {
            if !commit {
                return Err(GitError::InvalidArgument(format!(
                    "merge {source} into {target} is already in progress and uncommitted; re-run with --commit --yes to create the merge commit or finish/abort it manually"
                )));
            }
            let mut report = finalize_pending_merge(repo, source, target, ci_on_fail)?;
            report.applied = true;
            report.merge_performed = report.ci_action.as_deref() != Some("aborted");
            return Ok(report);
        }
        return Err(GitError::InvalidArgument(
            "a merge is already in progress; finish or abort it first".into(),
        ));
    }
    if !report.staged.is_empty() || !report.unstaged.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "working tree is not clean ({} staged, {} unstaged); commit or stash your changes before merging",
            report.staged.len(),
            report.unstaged.len()
        )));
    }
    if !report.target_forbidden.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "target {target} already tracks {} file(s) outside its own policy ({}); reconcile the target branch first (rtools git branch sync) before merging",
            report.target_forbidden.len(),
            report.target_forbidden.join(", ")
        )));
    }

    let source_manifest = load_manifest(backend, source)?;
    let target_manifest = load_manifest(backend, target)?;
    if report.analysis == "up-to-date" {
        report.reconciliation_complete = true;
        return Ok(report);
    }

    // Untracked files that the merge itself would overwrite: refuse up front
    // so the working tree is never left half-merged.
    let source_paths = source_manifest.paths();
    let target_paths = target_manifest.paths();
    let untracked_set: BTreeSet<&str> = report.untracked.iter().map(String::as_str).collect();
    let clashes: Vec<String> = source_paths
        .difference(&target_paths)
        .filter(|p| untracked_set.contains(p.as_str()))
        .cloned()
        .collect();
    if !clashes.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "untracked file(s) would be overwritten by the merge: {}; move or remove them first",
            clashes.join(", ")
        )));
    }

    let target_policy: Option<ResolvedBranchPolicy> =
        effective_policy_for(backend, target, &target_paths)?;

    // 1. Perform the merge (never auto-committed).
    clear_pending_marker(backend, toplevel);
    let outcome = perform_merge(repo, source)?;
    report.applied = true;
    report.merge_performed = true;
    if let Err(conflicts) = outcome {
        report.conflicted = true;
        report.conflicts = conflicts;
        report.merge_state_cleaned = true;
        report.reconciliation_complete = false;
        return Ok(report);
    }

    // 2. Reconciliation against the actual merge result (index + working
    //    tree while the merge is uncommitted).
    let source_files: BTreeMap<String, ()> = source_manifest
        .files
        .iter()
        .map(|f| (f.path.clone(), ()))
        .collect();
    let managed = target_policy
        .as_ref()
        .map(|p| p.config.branch.policy == BranchPolicy::Managed)
        .unwrap_or(false);
    if managed {
        let policy = target_policy.as_ref().expect("checked above");
        let dirty = dirty_state(repo);
        let mut planned: Vec<MergeRemoval> = Vec::new();
        for (path, blob, mode, size) in index_entries(backend, toplevel)? {
            if is_policy_path(&path) || path == policy.path || policy.matcher.admits(&path) {
                continue;
            }
            planned.push(MergeRemoval {
                origin: removal_origin(source_files.contains_key(&path), false),
                path,
                oid: blob,
                mode,
                size,
            });
        }
        planned.sort_by(|a, b| a.path.cmp(&b.path));
        report.forbidden = planned.clone();

        let mut to_remove: Vec<MergeRemoval> = Vec::new();
        for item in planned {
            // User-modified working-tree files are never touched.
            if dirty.unstaged.iter().any(|p| p == &item.path) {
                report.skipped.push(format!(
                    "{}: modified in the working tree; left untouched",
                    item.path
                ));
                report.reconciliation_complete = false;
                continue;
            }
            if BranchSafety::is_escaping_symlink(toplevel, &item.path)
                || BranchSafety::resolve_in_repo(toplevel, &item.path).is_err()
            {
                report.skipped.push(format!(
                    "{}: path escapes the repository; left untouched",
                    item.path
                ));
                report.reconciliation_complete = false;
                continue;
            }
            to_remove.push(item);
        }

        if !to_remove.is_empty() {
            let files: Vec<BackupFile> = to_remove
                .iter()
                .map(|r| BackupFile {
                    path: r.path.clone(),
                    oid: r.oid.clone(),
                    mode: r.mode.clone(),
                    size: r.size,
                })
                .collect();
            let record =
                BranchSafety::create_backup(backend, toplevel, source, target, target, files)?;
            let dir = BranchSafety::backup_root(backend, toplevel)?;
            report.backup_id = Some(record.id.clone());
            report.backup_path = Some(
                dir.join(format!("{}.json", record.id))
                    .to_string_lossy()
                    .into_owned(),
            );
            let _ = BACKUP_DIR_NAME;

            for item in &to_remove {
                let abs = match BranchSafety::resolve_in_repo(toplevel, &item.path) {
                    Ok(p) => p,
                    Err(_) => {
                        report
                            .skipped
                            .push(format!("{}: unsafe path; left untouched", item.path));
                        report.reconciliation_complete = false;
                        continue;
                    }
                };
                // Never recurse into a directory that took the place of a
                // tracked file.
                match std::fs::symlink_metadata(&abs) {
                    Ok(meta) if meta.file_type().is_dir() => {
                        report.skipped.push(format!(
                            "{}: a directory exists at this path; left untouched",
                            item.path
                        ));
                        report.reconciliation_complete = false;
                        continue;
                    }
                    Ok(_) => {
                        if let Err(e) = std::fs::remove_file(&abs) {
                            if e.kind() != std::io::ErrorKind::NotFound {
                                report.skipped.push(format!(
                                    "{}: could not be removed ({e}); left untouched",
                                    item.path
                                ));
                                report.reconciliation_complete = false;
                                continue;
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        report.skipped.push(format!(
                            "{}: could not be inspected ({e}); left untouched",
                            item.path
                        ));
                        report.reconciliation_complete = false;
                        continue;
                    }
                }
                if let Err(e) = remove_from_index(backend, toplevel, &item.path) {
                    report.skipped.push(format!(
                        "{}: could not be removed from the index ({e}); left untouched",
                        item.path
                    ));
                    report.reconciliation_complete = false;
                    continue;
                }
                report.removed.push(item.path.clone());
            }
            prune_empty_dirs(toplevel, &report.removed);
        }
    }

    // 3. Merge commit only after the policy check and reconciliation
    //    succeeded. Otherwise keep the safe uncommitted state.
    if !report.reconciliation_complete {
        report.warnings.push(
            "merge left uncommitted: policy reconciliation could not finish safely; resolve the listed files and complete the merge manually"
                .into(),
        );
        return Ok(report);
    }

    // 4. Optional local CI on the reconciled (uncommitted) merge result,
    //    before anything is committed.
    if let Some(on_fail) = ci_on_fail {
        report.ci_requested = true;
        report.ci_on_fail = Some(on_fail.as_str().to_string());
        let ci = run_merge_ci(repo, source, target)?;
        let ci_failed = ci.status != crate::git::ci::RUN_PASSED;
        report.ci_status = Some(ci.status.clone());
        report.ci_run_id = Some(ci.run_id.clone());
        report.ci_exit_code = Some(ci.exit_code);
        report.ci_report = Some(ci);
        if ci_failed {
            // A failed CI never commits and never silently discards the
            // merge: the policy decides what happens to the merge state.
            report.warnings.push(format!(
                "local CI failed (run {}): the merge was not committed",
                report.ci_run_id.as_deref().unwrap_or("?")
            ));
            match on_fail {
                CiOnFail::Keep => {
                    write_pending_marker(backend, toplevel, source, target);
                    report.ci_action = Some("kept-uncommitted".into());
                    report.warnings.push(
                        "the reconciled merge was left uncommitted (--ci-on-fail=keep): fix the failure and commit it manually, or abort with `rtools git merge --abort`"
                            .into(),
                    );
                }
                CiOnFail::Abort => {
                    abort_merge_state(backend, toplevel)?;
                    report.ci_action = Some("aborted".into());
                    report.merge_state_cleaned = true;
                    report.merge_performed = false;
                    report.applied = false;
                    report.committed = false;
                    report.warnings.push(
                        "the merge was aborted (--ci-on-fail=abort): the branch was left unchanged"
                            .into(),
                    );
                }
            }
            return Ok(report);
        }
    }

    if commit {
        commit_merge(repo, source, target, &mut report)?;
    } else {
        write_pending_marker(backend, toplevel, source, target);
        report.warnings.push(
            "merge is not committed: review the result and commit it manually (or re-run with `--commit --yes`)"
                .into(),
        );
    }
    Ok(report)
}

/// Run the local CI (`.github/ci.toml`, built-in defaults when absent) on the
/// working tree of `repo` (the uncommitted, reconciled merge result).
///
/// The merge does not require interactive consent for the merged config: the
/// merge itself was already confirmed (`--yes` or the TTY prompt), and
/// `--ci-on-fail` defines the failure policy. The CI run is labelled with the
/// merge (`merge <source>-><target>`) and recorded in `.rtools/ci/runs/`.
fn run_merge_ci(
    repo: &RepoHandle,
    source: &str,
    target: &str,
) -> Result<crate::git::ci::CiRunReport, GitError> {
    use crate::git::ci::{engine, RunOptions};
    let loaded = engine::load_config(repo);
    if !loaded.valid {
        return Err(GitError::InvalidArgument(format!(
            "invalid {}: {}",
            crate::git::ci::GITHUB_CI_CONFIG_PATH,
            loaded.errors.join("; ")
        )));
    }
    let options = RunOptions {
        label: Some(format!("merge {source}->{target}")),
        ..RunOptions::default()
    };
    engine::run_ci(repo, &loaded, &options)
}

/// Build the report for a merge that `--apply` already performed and
/// reconciled (uncommitted, `MERGE_HEAD` present), then create its commit.
fn finalize_pending_merge(
    repo: &RepoHandle,
    source: &str,
    target: &str,
    ci_on_fail: Option<CiOnFail>,
) -> Result<MergeReport, GitError> {
    let backend = &repo.backend;
    let toplevel = &repo.toplevel;
    let mut report = plan_merge(repo, source, target)?;
    if !report.policy_valid || !report.policy_errors.is_empty() {
        let detail = if report.policy_errors.is_empty() {
            "policy could not be validated".to_string()
        } else {
            report.policy_errors.join("; ")
        };
        return Err(GitError::InvalidArgument(format!(
            "target policy is invalid: {detail}"
        )));
    }
    let target_policy =
        effective_policy_for(backend, target, &load_manifest(backend, target)?.paths())?;
    report.pending_merge = true;
    report.merge_performed = true;

    // A working-tree modification of a file that reconciliation removed is
    // never committed over: it must be handled by the user first.
    let dirty = dirty_state(repo);
    let mut unsafe_paths: Vec<String> = Vec::new();
    if let Some(policy) = target_policy
        .as_ref()
        .filter(|p| p.config.branch.policy == BranchPolicy::Managed)
    {
        for path in &dirty.unstaged {
            if !is_policy_path(path) && path != policy.path && !policy.matcher.admits(path) {
                unsafe_paths.push(path.clone());
            }
        }
    }
    if !unsafe_paths.is_empty() {
        report.skipped = unsafe_paths
            .iter()
            .map(|p| format!("{p}: modified in the working tree; left untouched"))
            .collect();
        report.reconciliation_complete = false;
        report.warnings.push(
            "merge left uncommitted: a forbidden file was modified after reconciliation; review it and commit the merge manually"
                .into(),
        );
        return Ok(report);
    }

    // Record the reconciliation that was already applied so the report is
    // complete (the files are no longer in the index, so the diff against
    // the target tree is what the pending merge removed).
    let source_manifest = load_manifest(backend, source)?;
    let target_manifest = load_manifest(backend, target)?;
    let src_map = source_manifest.file_map();
    let tgt_map = target_manifest.file_map();
    let mut all_paths: BTreeSet<&str> = BTreeSet::new();
    all_paths.extend(src_map.keys().map(String::as_str));
    all_paths.extend(tgt_map.keys().map(String::as_str));
    for path in all_paths {
        if is_policy_path(path) {
            continue;
        }
        if let Some(tf) = tgt_map.get(path) {
            if !policy_allows(&target_policy, path) && !src_map.contains_key(path) {
                // already absent from the pending result (removed before)
                continue;
            }
            if !policy_allows(&target_policy, path) {
                report.forbidden.push(MergeRemoval {
                    path: path.to_string(),
                    oid: tf.oid.clone(),
                    mode: tf.mode.clone(),
                    size: tf.size,
                    origin: removal_origin(src_map.contains_key(path), true),
                });
                report.removed.push(path.to_string());
            }
        }
    }
    report.forbidden.sort_by(|a, b| a.path.cmp(&b.path));
    report.removed.sort();
    if let Ok(dir) = BranchSafety::backup_root(backend, toplevel) {
        // Latest backup for this merge, if reconciliation created one.
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut best: Option<(std::time::SystemTime, String)> = None;
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.ends_with(".json") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(e.path()) else {
                    continue;
                };
                if !text.contains(&format!("\"source\": \"{source}\""))
                    || !text.contains(&format!("\"target\": \"{target}\""))
                {
                    continue;
                }
                let mtime = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                    best = Some((mtime, name.trim_end_matches(".json").to_string()));
                }
            }
            if let Some((_, id)) = best {
                report.backup_path = Some(
                    dir.join(format!("{id}.json"))
                        .to_string_lossy()
                        .into_owned(),
                );
                report.backup_id = Some(id);
            }
        }
    }
    // Optional local CI on the pending (reconciled, uncommitted) merge
    // result before the merge commit is created.
    if let Some(on_fail) = ci_on_fail {
        report.ci_requested = true;
        report.ci_on_fail = Some(on_fail.as_str().to_string());
        let ci = run_merge_ci(repo, source, target)?;
        let ci_failed = ci.status != crate::git::ci::RUN_PASSED;
        report.ci_status = Some(ci.status.clone());
        report.ci_run_id = Some(ci.run_id.clone());
        report.ci_exit_code = Some(ci.exit_code);
        report.ci_report = Some(ci);
        if ci_failed {
            report.warnings.push(format!(
                "local CI failed (run {}): the merge was not committed",
                report.ci_run_id.as_deref().unwrap_or("?")
            ));
            match on_fail {
                CiOnFail::Keep => {
                    report.ci_action = Some("kept-uncommitted".into());
                    report.warnings.push(
                        "the reconciled merge was left uncommitted (--ci-on-fail=keep): fix the failure and commit it manually, or abort with `rtools git merge --abort`"
                            .into(),
                    );
                }
                CiOnFail::Abort => {
                    abort_merge_state(&repo.backend, &repo.toplevel)?;
                    report.ci_action = Some("aborted".into());
                    report.merge_state_cleaned = true;
                    report.merge_performed = false;
                    report.applied = false;
                    report.committed = false;
                    report.warnings.push(
                        "the merge was aborted (--ci-on-fail=abort): the branch was left unchanged"
                            .into(),
                    );
                }
            }
            return Ok(report);
        }
    }

    commit_merge(repo, source, target, &mut report)?;
    Ok(report)
}

fn policy_allows(policy: &Option<ResolvedBranchPolicy>, path: &str) -> bool {
    match policy {
        Some(p) if p.config.branch.policy == BranchPolicy::Managed => {
            is_policy_path(path) || path == p.path || p.matcher.admits(path)
        }
        _ => true,
    }
}

fn commit_merge(
    repo: &RepoHandle,
    source: &str,
    target: &str,
    report: &mut MergeReport,
) -> Result<(), GitError> {
    let message = format!(
        "Merge branch '{source}' into {target}\n\nPolicy reconciliation applied for target '{target}'.\n"
    );
    match &repo.backend {
        Backend::Libgit2(r) => {
            let mut index = r.index()?;
            if index.has_conflicts() {
                return Err(GitError::InvalidArgument(
                    "cannot commit: the index still has conflicts".into(),
                ));
            }
            let tree_oid = index.write_tree()?;
            let tree = r.find_tree(tree_oid)?;
            let head_commit = r.head()?.peel_to_commit()?;
            let their_commit = r.find_reference("MERGE_HEAD")?.peel_to_commit()?;
            let sig = r.signature()?;
            let oid = r.commit(
                Some("HEAD"),
                &sig,
                &sig,
                &message,
                &tree,
                &[&head_commit, &their_commit],
            )?;
            r.cleanup_state()?;
            clear_pending_marker(&repo.backend, &repo.toplevel);
            report.committed = true;
            report.commit_oid = Some(oid.to_string());
            report.merge_state_cleaned = true;
            Ok(())
        }
        Backend::Cli { toplevel } => {
            run_git(
                toplevel,
                &["commit", "--no-verify", "--quiet", "-m", &message],
            )?;
            let out = run_git(toplevel, &["rev-parse", "HEAD"])?;
            clear_pending_marker(&repo.backend, &repo.toplevel);
            report.committed = true;
            report.commit_oid = Some(String::from_utf8_lossy(&out).trim().to_string());
            report.merge_state_cleaned = true;
            Ok(())
        }
    }
}

/// Human-readable report for `rtools git merge`.
pub fn merge_text(report: &MergeReport) -> String {
    let mut out = String::new();
    out.push_str("Branch Merge\n");
    out.push_str(&format!(
        "Repository: {}\n",
        sanitize_terminal_text(&report.repository)
    ));
    out.push_str(&format!(
        "Source: {}\n",
        sanitize_terminal_text(&report.source)
    ));
    out.push_str(&format!(
        "Target: {}\n",
        sanitize_terminal_text(&report.target)
    ));
    out.push_str(&format!("Analysis: {}\n", report.analysis));
    if let Some(base) = &report.merge_base {
        out.push_str(&format!("Merge base: {base}\n"));
    }
    match (&report.policy_source, &report.policy_path) {
        (Some(src), Some(path)) => out.push_str(&format!(
            "Target policy: {path} (source: {src}, valid: {})\n",
            report.policy_valid
        )),
        _ => out.push_str(&format!(
            "Target policy: none (valid: {})\n",
            report.policy_errors.is_empty()
        )),
    }
    for e in &report.policy_errors {
        out.push_str(&format!("Policy error: {}\n", sanitize_terminal_text(e)));
    }
    for c in &report.policy_conflicts {
        out.push_str(&format!("Policy conflict: {}\n", sanitize_terminal_text(c)));
    }
    out.push_str("Expected result:\n");
    out.push_str(&format!(
        "  Additions: {}\n",
        report.expected_additions.len()
    ));
    for p in report.expected_additions.iter().take(50) {
        out.push_str(&format!("    + {}\n", sanitize_terminal_text(p)));
    }
    out.push_str(&format!(
        "  Modifications: {}\n",
        report.expected_modifications.len()
    ));
    for p in report.expected_modifications.iter().take(50) {
        out.push_str(&format!("    ~ {}\n", sanitize_terminal_text(p)));
    }
    out.push_str(&format!(
        "  Policy-forbidden removals: {}\n",
        report.expected_removals.len()
    ));
    for r in report.expected_removals.iter().take(50) {
        out.push_str(&format!(
            "    - {} ({})\n",
            sanitize_terminal_text(&r.path),
            r.origin
        ));
    }
    let collapsed = collapse_directories(report.expected_removals.iter().map(|r| r.path.as_str()));
    if collapsed.len() < report.expected_removals.len() {
        out.push_str(&format!(
            "  Removal paths: {}\n",
            sanitize_terminal_text(&collapsed.join(", "))
        ));
    }
    if report.dirty {
        out.push_str(&format!(
            "Working tree: not clean ({} staged, {} unstaged, {} untracked)\n",
            report.staged.len(),
            report.unstaged.len(),
            report.untracked.len()
        ));
    }
    if !report.applied {
        out.push_str("No files modified. Use --apply to perform the merge.\n");
    } else if report.conflicted {
        out.push_str("Merge conflicts: the merge was aborted and left the branch unchanged.\n");
        for c in &report.conflicts {
            out.push_str(&format!("  conflict: {}\n", sanitize_terminal_text(c)));
        }
    } else {
        out.push_str("Merge applied.\n");
        if report.forbidden.is_empty() {
            out.push_str("Policy reconciliation: nothing to remove.\n");
        } else {
            out.push_str(&format!(
                "Policy reconciliation: removed {} forbidden tracked file(s)\n",
                report.removed.len()
            ));
            for p in &report.removed {
                out.push_str(&format!("  removed: {}\n", sanitize_terminal_text(p)));
            }
            for s in &report.skipped {
                out.push_str(&format!("  skipped: {}\n", sanitize_terminal_text(s)));
            }
        }
        if let Some(id) = &report.backup_id {
            out.push_str(&format!("Backup: {id}\n"));
        }
        if report.committed {
            out.push_str(&format!(
                "Committed: {}\n",
                report.commit_oid.as_deref().unwrap_or("yes")
            ));
        } else {
            out.push_str(
                "Merge is not committed: review the result and commit it manually (or re-run with `--commit --yes`).\n",
            );
        }
    }
    if report.ci_requested {
        out.push_str(&format!(
            "Local CI: {}\n",
            report.ci_status.as_deref().unwrap_or("not run")
        ));
        if let Some(run_id) = &report.ci_run_id {
            out.push_str(&format!(
                "  run: {} (exit {})\n",
                sanitize_terminal_text(run_id),
                report.ci_exit_code.unwrap_or(1)
            ));
        }
        if let Some(rep) = &report.ci_report {
            for st in &rep.stages {
                out.push_str(&format!(
                    "  stage {:<10} {:<8} {} ms\n",
                    sanitize_terminal_text(&st.name),
                    st.status,
                    st.duration_ms
                ));
            }
        }
        if let Some(action) = &report.ci_action {
            match action.as_str() {
                "kept-uncommitted" => {
                    out.push_str(
                        "CI failed (--ci-on-fail=keep): the reconciled merge was left uncommitted for fixing; commit it manually or abort it.\n",
                    )
                }
                "aborted" => out.push_str(
                    "CI failed (--ci-on-fail=abort): the merge was aborted and the branch was left unchanged.\n",
                ),
                other => out.push_str(&format!("CI action: {other}\n")),
            }
        }
    }
    for w in &report.warnings {
        out.push_str(&format!("[WARN] {}\n", sanitize_terminal_text(w)));
    }
    out
}

/// Abort an in-progress, uncommitted merge (used by `rtools git merge --abort`
/// and after a failed CI with `--ci-on-fail=abort`). The branch is restored to
/// its pre-merge commit and the pending-merge marker is removed.
pub(crate) fn abort_merge(repo: &RepoHandle) -> Result<bool, GitError> {
    if !merge_in_progress(&repo.backend, &repo.toplevel) {
        clear_pending_marker(&repo.backend, &repo.toplevel);
        return Ok(false);
    }
    abort_merge_state(&repo.backend, &repo.toplevel)?;
    Ok(true)
}

// Keep `BranchConfig`/`BranchMatcher` referenced for type-level docs.
#[allow(dead_code)]
fn _types(_: &BranchConfig, _: &BranchMatcher) {}
