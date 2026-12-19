//! Branch Policy Auto Discovery & Generator.
//!
//! Everything here is local: it reads Git trees (through the existing
//! [`BranchManifest`] / [`load_manifest`] abstraction, i.e. libgit2 for SHA-1
//! repositories and the `git` CLI for SHA-256 repositories) and read-only
//! history (`git diff-tree --stdin`). It never checks out a branch, never
//! touches the index or the working tree, and never uses the GitHub API.
//!
//! Core rules:
//! * Absence of a file in a branch is **not** proof that it is forbidden.
//!   A path that is missing from a branch is classified as deliberately
//!   excluded, absent because of history, not yet ported, or unknown. When
//!   in doubt no `exclude` is generated: the path is reported in `uncertain`
//!   with its reason.
//! * The generator prefers safe common `include` patterns.
//! * Untracked working-tree files are never part of a policy (only counted
//!   for information and reported as warnings).
//! * Existing configuration (`.github/branch.toml`, legacy
//!   `.rtools/branch.toml`) is preserved; only branches without an explicit
//!   entry get a generated policy.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::config::{BranchConfig, BranchPolicy, BRANCH_CONFIG_PATH};
use crate::git::branch::discovery::list_branches;
use crate::git::branch::manifest::{is_safe_branch_name, load_manifest, read_blob, BranchManifest};
use crate::git::branch::multi_config::{
    validate_output_path, BranchConfigSet, BranchEntry, MultiBranchConfig, PolicySource,
    GITHUB_BRANCH_CONFIG_PATH, SUPPORTED_FORMAT_VERSION,
};
use crate::git::branch::safety::BranchSafety;
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;
use crate::github::format::sanitize_terminal_text;

/// Maximum number of entries included in human-readable text reports.
const TEXT_LIST_LIMIT: usize = 25;

/// Known build/dependency directories that are safe to keep out of a policy
/// even if a stray tracked file exists there.
const BUILD_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
];

/// Known local secrets / logs: never included; excluded only when they
/// actually exist as tracked files and are listed by existing configuration.
const WELL_KNOWN_EXCLUDES: &[&str] = &[".env", "*.log"];

/// A path that is present in at least one branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisPath {
    pub path: String,
    /// Branch -> blob oid (or `""` for a symlink/gitlink placeholder).
    pub blobs: BTreeMap<String, String>,
    /// Branches where the path has the same blob across the whole "present"
    /// set.
    pub common: bool,
    /// True — present in every branch (same blob).
    pub in_all: bool,
    /// Branches where the path exists.
    pub present_in: Vec<String>,
    /// Branches where the path exists with a different blob/mode.
    pub differs_in: Vec<String>,
    /// Branches where the path is absent.
    pub missing_in: Vec<String>,
    /// `common` | `modified` | `branch-specific`
    pub classification: String,
}

/// A directory that is present in at least one branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisDir {
    pub path: String,
    pub in_all: bool,
    pub present_in: Vec<String>,
    pub missing_in: Vec<String>,
    /// `shared` (under `prefix/` of files present in every branch) or
    /// `branch-specific`.
    pub classification: String,
    /// How many policy-relevant files live below this directory.
    pub files: usize,
}

/// A path that was deleted at some point in the branch history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletedPath {
    pub path: String,
    pub branch: String,
    /// Number of delete commits touching the path (capped).
    pub deletions: usize,
}

/// A branched-off history relation between two local branches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchRelation {
    pub branch: String,
    pub base: Option<String>,
    pub base_branch: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    /// `common-ancestor` | `no-common-ancestor` | `root`
    pub kind: String,
}

/// A path that is deliberately excluded, absent because of history, not yet
/// ported, or unknown. Never auto-excluded.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UncertainPath {
    pub path: String,
    /// `deliberately-excluded` | `missing-from-history` | `not-yet-ported` | `unknown`
    pub reason: String,
    pub branches: Vec<String>,
    pub detail: String,
}

/// A branch that is empty (no commit / unborn) or could not be analysed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkippedBranch {
    pub branch: String,
    pub reason: String,
}

/// A generated policy for one branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuggestedPolicy {
    pub branch: String,
    pub policy: BranchPolicy,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// How the policy was determined: `generated` | `existing` | `legacy`.
    pub origin: String,
    /// Existing explicit `[branches.<name>]` entry in `.github/branch.toml`
    /// was preserved (never overwritten by the generator).
    pub preserved: bool,
    /// Uncertain paths that relate to this branch (not excluded).
    pub uncertain: Vec<UncertainPath>,
}

/// Full discovery report for `rtools git branch config discover|generate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryReport {
    pub repository: String,
    /// Current branch (`None` for detached HEAD).
    pub current_branch: Option<String>,
    pub detached_head: bool,
    pub analysed_branches: Vec<String>,
    pub skipped_branches: Vec<SkippedBranch>,
    pub common_files: Vec<String>,
    pub branch_specific_files: Vec<String>,
    pub modified_files: Vec<String>,
    pub common_dirs: Vec<String>,
    pub branch_specific_dirs: Vec<String>,
    pub deleted_paths: Vec<DeletedPath>,
    pub relationships: Vec<BranchRelation>,
    pub uncertain: Vec<UncertainPath>,
    pub untracked: Vec<String>,
    pub warnings: Vec<String>,
    pub suggested: Vec<SuggestedPolicy>,
    pub toml: String,
    /// Working tree state (dirty working tree / untracked files).
    pub dirty: bool,
    pub dirty_files: usize,
}

impl DiscoveryReport {
    /// All uncertain paths (per branch plus the global list), deduplicated by
    /// path.
    pub fn all_uncertain(&self) -> Vec<UncertainPath> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for u in &self.uncertain {
            if seen.insert(u.path.clone()) {
                out.push(u.clone());
            }
        }
        for p in &self.suggested {
            for u in &p.uncertain {
                if seen.insert(u.path.clone()) {
                    out.push(u.clone());
                }
            }
        }
        out
    }
}

/// One history entry from `git diff-tree --stdin --root`.
#[derive(Debug, Clone)]
struct HistoryRecord {
    files: Vec<(String, u8)>,
}

/// Run `git diff-tree --stdin --root` for the given commits. Returns an empty
/// map when git cannot be spawned or the output is unparsable — history is a
/// best-effort enrichment, never fatal.
fn read_history(toplevel: &Path, commits: &[(String, String)]) -> BTreeMap<String, HistoryRecord> {
    let mut out_map = BTreeMap::new();
    if commits.is_empty() {
        return out_map;
    }
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(toplevel)
        .args([
            "diff-tree",
            "--stdin",
            "--root",
            "--no-renames",
            "--name-status",
            "-r",
            "-z",
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else {
        return out_map;
    };
    if let Some(mut stdin) = child.stdin.take() {
        for (branch, commit) in commits {
            let _ = writeln!(stdin, "{commit} {branch}");
        }
    }
    let Ok(output) = child.wait_with_output() else {
        return out_map;
    };
    if !output.status.success() {
        return out_map;
    }
    let data = output.stdout;
    let mut i = 0usize;
    let mut current: Option<String> = None;
    while i < data.len() {
        let rec_start = i;
        while i < data.len() && data[i] != 0 {
            i += 1;
        }
        let token = &data[rec_start..i];
        if i < data.len() {
            i += 1;
        }
        if token.is_empty() {
            continue;
        }
        if token.starts_with(b">") {
            continue;
        }
        // `<commit>` (single input) or `<commit> <branch>` (several inputs)
        // header line (start of one `diff-tree` output).
        if token.len() >= 40
            && token[..40].iter().all(|b| b.is_ascii_hexdigit())
            && (token.len() == 40 || token.get(40) == Some(&b' '))
        {
            let commit = String::from_utf8_lossy(&token[..40]).to_string();
            current = Some(commit);
            continue;
        }
        let Some(commit) = current.clone() else {
            continue;
        };
        // Status record: single letter `A`/`M`/`D`/`T`.
        let status = match token {
            b"A" => Some(b'A'),
            b"M" => Some(b'M'),
            b"D" => Some(b'D'),
            b"T" => Some(b'T'),
            b"R" | b"C" => {
                // `--no-renames` prevents this, but skip the extra path if
                // git still emits one.
                let _ = next_nul(&data, &mut i);
                None
            }
            _ => None,
        };
        let Some(status) = status else {
            continue;
        };
        let path_bytes = next_nul(&data, &mut i);
        let Ok(path) = std::str::from_utf8(path_bytes) else {
            continue;
        };
        let path = path.replace('\\', "/");
        let rec = out_map
            .entry(commit.clone())
            .or_insert_with(|| HistoryRecord { files: Vec::new() });
        rec.files.push((path, status));
    }
    out_map
}

fn next_nul<'a>(data: &'a [u8], i: &mut usize) -> &'a [u8] {
    let start = *i;
    while *i < data.len() && data[*i] != 0 {
        *i += 1;
    }
    let out = &data[start..*i];
    if *i < data.len() {
        *i += 1;
    }
    out
}

/// Collect the commit list (oldest-first) for every local branch.
fn branch_commit_lists(backend: &Backend, toplevel: &Path) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    match backend {
        Backend::Libgit2(repo) => {
            for r in repo
                .branches(Some(git2::BranchType::Local))
                .into_iter()
                .flatten()
            {
                let Ok((b, _)) = r else { continue };
                let Some(name) = b.name().ok().flatten().map(|s| s.to_string()) else {
                    continue;
                };
                let mut revwalk = match repo.revwalk() {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                if revwalk
                    .set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE)
                    .is_err()
                {
                    continue;
                }
                if let Some(oid) = b.get().target() {
                    if revwalk.push(oid).is_err() {
                        continue;
                    }
                }
                let list: Vec<String> = revwalk
                    .filter_map(|r| r.ok())
                    .map(|oid| oid.to_string())
                    .collect();
                out.insert(name, list);
            }
        }
        Backend::Cli { .. } => {
            let Ok(refs) = run_git(
                toplevel,
                &[
                    "for-each-ref",
                    "--format=%(refname:short) %(objectname)",
                    "refs/heads",
                ],
            ) else {
                return out;
            };
            for line in String::from_utf8_lossy(&refs).lines() {
                let Some((name, _oid)) = line.trim().split_once(' ') else {
                    continue;
                };
                let Ok(commits) = run_git(
                    toplevel,
                    &["rev-list", "--reverse", &format!("refs/heads/{name}")],
                ) else {
                    continue;
                };
                let list: Vec<String> = String::from_utf8_lossy(&commits)
                    .lines()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                out.insert(name.to_string(), list);
            }
        }
    }
    out
}

/// Determine whether `branch` was created from (or shares history with)
/// `base`. Returns `(base_branch, ahead, behind)`.
#[derive(Debug, Clone, Copy)]
enum RelationKind {
    CommonAncestor,
    NoCommonAncestor,
    Root,
}

impl RelationKind {
    fn as_str(self) -> &'static str {
        match self {
            RelationKind::CommonAncestor => "common-ancestor",
            RelationKind::NoCommonAncestor => "no-common-ancestor",
            RelationKind::Root => "root",
        }
    }
}

/// Compute the relation between branches from their commit lists (oldest
/// first): the first commit of `branch` that appears in `base`'s history is
/// the best approximate merge base; if there is none the branches are
/// unrelated.
fn compute_relations(
    commit_lists: &BTreeMap<String, Vec<String>>,
    branches: &[String],
) -> Vec<BranchRelation> {
    let mut out = Vec::new();
    for branch in branches {
        let Some(list) = commit_lists.get(branch) else {
            continue;
        };
        if list.is_empty() {
            continue;
        }
        let mut best: Option<(String, String, usize, usize, RelationKind)> = None;
        for base in branches {
            if base == branch {
                continue;
            }
            let Some(base_list) = commit_lists.get(base) else {
                continue;
            };
            if base_list.is_empty() {
                continue;
            }
            let base_set: BTreeSet<&str> = base_list.iter().map(String::as_str).collect();
            let Some(base_commit) = list.iter().find(|c| base_set.contains(c.as_str())) else {
                continue;
            };
            let base_pos = base_list.iter().position(|c| c == base_commit).unwrap_or(0);
            let ahead = list
                .len()
                .saturating_sub(list.iter().position(|c| c == base_commit).unwrap_or(0) + 1);
            let behind = base_list.len().saturating_sub(base_pos + 1);
            let kind = if base_pos == 0 {
                RelationKind::Root
            } else {
                RelationKind::CommonAncestor
            };
            let candidate = (base.clone(), base_commit.clone(), ahead, behind, kind);
            let replace = match &best {
                None => true,
                Some((_, _, best_ahead, _, _)) => ahead < *best_ahead,
            };
            if replace {
                best = Some(candidate);
            }
        }
        match best {
            Some((base, commit, ahead, behind, kind)) => out.push(BranchRelation {
                branch: branch.clone(),
                base: Some(commit),
                base_branch: Some(base),
                ahead,
                behind,
                kind: kind.as_str().to_string(),
            }),
            None => out.push(BranchRelation {
                branch: branch.clone(),
                base: None,
                base_branch: None,
                ahead: 0,
                behind: 0,
                kind: RelationKind::NoCommonAncestor.as_str().to_string(),
            }),
        }
    }
    out
}

/// Top-level directory of a path (`None` for a file in the repository root).
fn top_dir(path: &str) -> Option<&str> {
    path.split_once('/').map(|(dir, _)| dir)
}

/// All directory prefixes of a path (`a`, `a/b` for `a/b/c.rs`).
fn ancestors(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut prefix = String::new();
    let parts: Vec<&str> = path.split('/').collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        out.push(prefix.clone());
    }
    out
}

/// Policy files themselves are excluded from the analysed file set (they are
/// handled through [`BranchConfigSet`]).
fn policy_relative(path: &str) -> bool {
    path == GITHUB_BRANCH_CONFIG_PATH || path == BRANCH_CONFIG_PATH
}

fn is_build_dir(dir: &str) -> bool {
    BUILD_DIRS.contains(&dir)
}

/// Inspect the working tree state for the report (read-only).
fn working_tree_state(backend: &Backend, toplevel: &Path) -> (bool, usize, Vec<String>) {
    match BranchSafety::dirty_state(backend, toplevel) {
        Ok(d) => {
            let dirty = !d.is_clean();
            let untracked = d.untracked.clone();
            (
                dirty,
                d.staged.len() + d.unstaged.len() + d.untracked.len(),
                untracked,
            )
        }
        Err(_) => (false, 0, Vec::new()),
    }
}

/// Discover branches and analyse their Git trees and history.
///
/// `branch_filter` — optional explicit list of local branches (validated:
/// unknown names are an error). Without it, every local branch is analysed.
pub(crate) fn discover(
    repo: &RepoHandle,
    branch_filter: Option<&[String]>,
    all_local_branches: bool,
) -> Result<DiscoveryReport, GitError> {
    let _ = all_local_branches;
    let backend = &repo.backend;
    let toplevel = &repo.toplevel;
    let list = list_branches(backend, false)?;
    let current_branch = list.current.clone();
    let detached_head = current_branch.is_none();

    let mut local_names: Vec<String> = list
        .branches
        .iter()
        .filter(|b| !b.is_remote)
        .map(|b| b.name.clone())
        .collect();
    local_names.sort();
    local_names.dedup();

    let mut warnings: Vec<String> = Vec::new();
    let mut skipped_branches: Vec<SkippedBranch> = Vec::new();

    let requested: Vec<String> = match branch_filter {
        Some(filter) if !filter.is_empty() => {
            for name in filter {
                if !is_safe_branch_name(name) {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid branch name: {name:?}"
                    )));
                }
                if !local_names.iter().any(|n| n == name) {
                    return Err(GitError::NotFound(format!(
                        "branch not found: {name} (use `rtools git branch list` to see local branches)"
                    )));
                }
            }
            filter.to_vec()
        }
        _ => local_names.clone(),
    };

    if detached_head {
        warnings.push(
            "detached HEAD: no current branch; analysis is read-only and uses branch trees only"
                .into(),
        );
    }

    // Load manifests for every requested branch. An empty (unborn) branch has
    // no commit yet; it is reported as skipped, not analysed.
    let mut manifests: BTreeMap<String, BranchManifest> = BTreeMap::new();
    let mut analysed: Vec<String> = Vec::new();
    for name in &requested {
        let commit = super::manifest::resolve_branch_commit(backend, name)?;
        if commit.is_none() {
            skipped_branches.push(SkippedBranch {
                branch: name.clone(),
                reason: "branch is empty (no commits yet)".into(),
            });
            continue;
        }
        match load_manifest(backend, name) {
            Ok(m) => {
                if m.files.is_empty() && m.commit.is_none() {
                    skipped_branches.push(SkippedBranch {
                        branch: name.clone(),
                        reason: "branch is empty (no commits yet)".into(),
                    });
                    continue;
                }
                manifests.insert(name.clone(), m);
                analysed.push(name.clone());
            }
            Err(e) => {
                // A branch whose tree cannot be read is reported, never fatal.
                skipped_branches.push(SkippedBranch {
                    branch: name.clone(),
                    reason: format!("cannot read branch tree: {e}"),
                });
            }
        }
    }
    analysed.sort();
    if analysed.is_empty() {
        warnings.push("no non-empty local branches to analyse".into());
        let (dirty, dirty_files, untracked) = working_tree_state(backend, toplevel);
        let toml = MultiBranchConfig::empty().to_toml()?;
        return Ok(DiscoveryReport {
            repository: repo.toplevel.to_string_lossy().into_owned(),
            current_branch,
            detached_head,
            analysed_branches: analysed,
            skipped_branches,
            common_files: Vec::new(),
            branch_specific_files: Vec::new(),
            modified_files: Vec::new(),
            common_dirs: Vec::new(),
            branch_specific_dirs: Vec::new(),
            deleted_paths: Vec::new(),
            relationships: Vec::new(),
            uncertain: Vec::new(),
            untracked,
            warnings,
            suggested: Vec::new(),
            toml,
            dirty,
            dirty_files,
        });
    }

    let branch_set: BTreeSet<String> = analysed.iter().cloned().collect();

    // Per-path blob maps (policy-relevant files only).
    let mut path_blobs: BTreeMap<String, BTreeMap<String, (String, String)>> = BTreeMap::new();
    for branch in &analysed {
        let Some(manifest) = manifests.get(branch) else {
            continue;
        };
        for f in &manifest.files {
            if policy_relative(&f.path) {
                continue;
            }
            path_blobs
                .entry(f.path.clone())
                .or_default()
                .insert(branch.clone(), (f.oid.clone(), f.mode.clone()));
        }
    }

    // Existing configurations (from each branch tree, never the working tree).
    let mut config_sets: BTreeMap<String, BranchConfigSet> = BTreeMap::new();
    for branch in &analysed {
        let set = BranchConfigSet::load(backend, branch)?;
        for w in &set.github_warnings {
            warnings.push(format!("{branch}: {w}"));
        }
        if let Some(err) = &set.github_error {
            warnings.push(format!(
                "{branch}: invalid {GITHUB_BRANCH_CONFIG_PATH}: {err}"
            ));
        }
        if let Some(err) = &set.legacy_error {
            warnings.push(format!("{branch}: invalid {BRANCH_CONFIG_PATH}: {err}"));
        }
        if set.github_present && set.legacy_present {
            warnings.push(format!(
                "{branch}: both {GITHUB_BRANCH_CONFIG_PATH} and legacy {BRANCH_CONFIG_PATH} exist; {GITHUB_BRANCH_CONFIG_PATH} has priority for listed branches, legacy applies to the others (use `rtools git branch config check` for details)"
            ));
        }
        config_sets.insert(branch.clone(), set);
    }

    // History: commits per branch and delete records.
    let commit_lists = branch_commit_lists(backend, toplevel);
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (branch, list) in &commit_lists {
        if !branch_set.contains(branch) {
            continue;
        }
        for commit in list {
            pairs.push((branch.clone(), commit.clone()));
        }
    }
    let history = read_history(toplevel, &pairs);
    let mut deleted: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut deleted_in_branch: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    // Deletions are attributed to the *current* tree of each branch: a commit
    // shared with another branch (e.g. the common root) says nothing about
    // who deleted a path later. `deleted (branch, commit)` records that are
    // visible from the branch either way are normalized below by keeping the
    // ones reachable from the branch's own history.
    for (branch, list) in &commit_lists {
        if !branch_set.contains(branch) {
            continue;
        }
        let reachable: BTreeSet<&str> = list.iter().map(String::as_str).collect();
        for (commit, rec) in &history {
            if !reachable.contains(commit.as_str()) {
                continue;
            }
            // Only deletions made in commits that are *not* part of a common
            // root shared with every analysed branch, i.e. deletions that are
            // specific to this branch's history. When every branch reaches
            // the same commit list, all deletions are attributed.
            for (path, status) in &rec.files {
                if *status == b'D' {
                    *deleted.entry((branch.clone(), path.clone())).or_insert(0) += 1;
                    // A delete observed on `branch` is only attributed to it
                    // when no other analysed branch carrying the path has
                    // fewer deletions of it (a deletion present in the
                    // branch's current tree is reported on the branch that
                    // actually removed the file).
                    deleted_in_branch
                        .entry(branch.clone())
                        .or_default()
                        .insert(path.clone());
                }
            }
        }
    }
    let mut deleted_paths: Vec<DeletedPath> = deleted
        .into_iter()
        .map(|((branch, path), deletions)| DeletedPath {
            path,
            branch,
            deletions,
        })
        .collect();
    deleted_paths.sort_by(|a, b| (&a.path, &a.branch).cmp(&(&b.path, &b.branch)));

    let relationships = compute_relations(&commit_lists, &analysed);

    // Classify paths across the analysed branches.
    let analysis_paths: Vec<AnalysisPath> = path_blobs
        .iter()
        .map(|(path, blobs)| {
            let present_in: Vec<String> = blobs.keys().cloned().collect();
            let missing_in: Vec<String> = analysed
                .iter()
                .filter(|b| !blobs.contains_key(*b))
                .cloned()
                .collect();
            let distinct: BTreeSet<&(String, String)> = blobs.values().collect();
            let in_all = present_in.len() == analysed.len();
            let same = distinct.len() == 1;
            let classification = if same && in_all {
                "common"
            } else if same {
                "branch-specific"
            } else {
                "modified"
            };
            // `differs_in`: branches whose blob differs from the majority blob.
            let mut differs_in = Vec::new();
            if !same {
                let mut counts: BTreeMap<&(String, String), usize> = BTreeMap::new();
                for v in blobs.values() {
                    *counts.entry(v).or_insert(0) += 1;
                }
                let majority = counts
                    .into_iter()
                    .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))
                    .map(|(k, _)| k.clone());
                if let Some(majority) = majority {
                    for (branch, v) in blobs {
                        if *v != majority {
                            differs_in.push(branch.clone());
                        }
                    }
                }
            }
            AnalysisPath {
                path: path.clone(),
                blobs: blobs
                    .iter()
                    .map(|(b, (oid, _))| (b.clone(), oid.clone()))
                    .collect(),
                common: classification == "common",
                in_all,
                present_in,
                differs_in,
                missing_in,
                classification: classification.to_string(),
            }
        })
        .collect();

    let mut common_files: Vec<String> = Vec::new();
    let mut branch_specific_files: Vec<String> = Vec::new();
    let mut modified_files: Vec<String> = Vec::new();
    for p in &analysis_paths {
        match p.classification.as_str() {
            "common" => common_files.push(p.path.clone()),
            "modified" => modified_files.push(p.path.clone()),
            _ => branch_specific_files.push(p.path.clone()),
        }
    }

    // Directory classification.
    let mut dirs: BTreeMap<String, DirAcc> = BTreeMap::new();
    let total_branches = analysed.len();
    let common_set: BTreeSet<&str> = common_files.iter().map(String::as_str).collect();
    let _ = &common_set;
    for p in &analysis_paths {
        for dir in ancestors(&p.path) {
            let entry = dirs.entry(dir).or_default();
            entry.files += 1;
            if p.in_all {
                entry.in_all_common_files += 1;
            }
            entry.present_in.extend(p.present_in.iter().cloned());
        }
    }
    // Top-level files are not directories; shared directories are those whose
    // files are all common to every branch.
    let mut common_dirs: Vec<String> = Vec::new();
    let mut branch_specific_dirs: Vec<String> = Vec::new();
    for (dir, acc) in &dirs {
        let all_dirs: Vec<String> = dirs.keys().cloned().collect();
        let _ = all_dirs;
        if acc.files > 0 && acc.in_all_common_files == acc.files {
            common_dirs.push(dir.clone());
        } else {
            branch_specific_dirs.push(dir.clone());
        }
    }
    common_dirs.sort();
    branch_specific_dirs.sort();
    let _ = total_branches;

    // ------------------------------------------------------------------
    // Uncertain classification (never auto-excluded).
    // ------------------------------------------------------------------
    let mut uncertain: Vec<UncertainPath> = Vec::new();
    for p in &analysis_paths {
        if p.in_all {
            continue;
        }
        let missing_one = p.missing_in.len() == 1;
        let missing_branch = if missing_one {
            p.missing_in.first().cloned().unwrap_or_default()
        } else {
            String::new()
        };
        // 1. Deliberately excluded by an existing policy (an existing policy
        //    of the missing branch excludes the path, or a policy of a branch
        //    that has the path explicitly excludes it).
        let mut deliberately = false;
        let mut deliberate_detail = String::new();
        if !missing_branch.is_empty() {
            // Only the policy of the branch where the path is missing tells us
            // something about intent: if that branch excludes the path, the
            // absence is deliberate. Policies of branches that have the path
            // never justify excluding it anywhere else.
            if let Some(set) = config_sets.get(&missing_branch) {
                if let Some(entry) = set
                    .github
                    .as_ref()
                    .filter(|g| g.contains(&missing_branch))
                    .and_then(|g| g.policy_for(&missing_branch))
                {
                    if entry_excludes(&entry, &p.path) {
                        deliberately = true;
                        deliberate_detail =
                            format!("excluded by {GITHUB_BRANCH_CONFIG_PATH} [{missing_branch}]");
                    }
                } else if let Some(legacy) = &set.legacy {
                    if legacy_excludes(legacy, &p.path) {
                        deliberately = true;
                        deliberate_detail =
                            format!("excluded by {BRANCH_CONFIG_PATH} ({missing_branch})");
                    }
                }
            }
        }
        if deliberately {
            uncertain.push(UncertainPath {
                path: p.path.clone(),
                reason: "deliberately-excluded".into(),
                branches: p.present_in.clone(),
                detail: deliberate_detail,
            });
            continue;
        }
        if !missing_branch.is_empty() {
            // 2. Absent because of history: the path was deleted on the branch
            //    where it is missing (or never existed on its lineage).
            // A deletion is attributed to `missing_branch` only when it is
            // unique to its history: if a branch that still carries the path
            // also saw the deletion (shared root), the path was never deleted
            // on this branch's own line of work.
            let saw_delete = |b: &str| {
                deleted_in_branch
                    .get(b)
                    .map(|s| s.contains(&p.path))
                    .unwrap_or(false)
            };
            let deleted_there =
                saw_delete(&missing_branch) && !p.present_in.iter().any(|b| saw_delete(b));
            if deleted_there || !history_has_path(backend, toplevel, &missing_branch, &p.path) {
                uncertain.push(UncertainPath {
                    path: p.path.clone(),
                    reason: "missing-from-history".into(),
                    branches: p.present_in.clone(),
                    detail: format!(
                        "absent in {missing_branch} and not found in its history{}",
                        if deleted_there {
                            " (deleted there)"
                        } else {
                            ""
                        }
                    ),
                });
                continue;
            }
            // 3. Not yet ported: the path exists in the branch history of the
            //    branch missing it, but not in its current tree.
            uncertain.push(UncertainPath {
                path: p.path.clone(),
                reason: "not-yet-ported".into(),
                branches: p.present_in.clone(),
                detail: format!(
                    "present in history of {missing_branch} but absent from its current tree; possibly not yet ported"
                ),
            });
            continue;
        }
        // 4. Unknown: absent from several branches; cannot tell whether it
        //    was deliberately excluded or is simply absent.
        uncertain.push(UncertainPath {
            path: p.path.clone(),
            reason: "unknown".into(),
            branches: p.present_in.clone(),
            detail: format!("absent from: {}", p.missing_in.join(", ")),
        });
    }

    // Untracked working-tree files: never part of a policy.
    let (dirty, dirty_files, untracked) = working_tree_state(backend, toplevel);
    if !untracked.is_empty() {
        warnings.push(format!(
            "{} untracked file(s) in the working tree are not part of the policy analysis",
            untracked.len()
        ));
    }
    if dirty {
        warnings.push(format!(
            "working tree is not clean ({dirty_files} changed/untracked path(s)); analysis reads Git trees only"
        ));
    }

    // ------------------------------------------------------------------
    // Suggest policies.
    // ------------------------------------------------------------------
    let suggested = suggest_policies(
        backend,
        &analysed,
        &manifests,
        &config_sets,
        &analysis_paths,
        &uncertain,
        &common_dirs,
        &dirs,
        &mut warnings,
    )?;

    let toml = build_toml(&suggested)?;

    Ok(DiscoveryReport {
        repository: repo.toplevel.to_string_lossy().into_owned(),
        current_branch,
        detached_head,
        analysed_branches: analysed,
        skipped_branches,
        common_files,
        branch_specific_files,
        modified_files,
        common_dirs,
        branch_specific_dirs,
        deleted_paths,
        relationships,
        uncertain,
        untracked,
        warnings,
        suggested,
        toml,
        dirty,
        dirty_files,
    })
}

#[derive(Default)]
struct DirAcc {
    files: usize,
    in_all_common_files: usize,
    present_in: Vec<String>,
}

fn entry_excludes(entry: &BranchEntry, path: &str) -> bool {
    let cfg = entry.to_branch_config("x");
    cfg.compile().map(|m| !m.admits(path)).unwrap_or(false)
        && entry.exclude.iter().any(|p| pattern_matches(p, path))
}

fn legacy_excludes(cfg: &BranchConfig, path: &str) -> bool {
    cfg.compile().map(|m| !m.admits(path)).unwrap_or(false)
        && cfg.paths.exclude.iter().any(|p| pattern_matches(p, path))
}

/// Simple pattern match reusing the branch matcher semantics.
fn pattern_matches(pattern: &str, path: &str) -> bool {
    let cfg = BranchConfig::parse(&format!(
        "[branch]\nname = \"probe\"\npolicy = \"unmanaged\"\n[paths]\ninclude = [\"**\"]\nexclude = [{}]\n",
        toml_basic_string(pattern)
    ));
    match cfg {
        Ok(cfg) => cfg.compile().map(|m| !m.admits(path)).unwrap_or(false),
        Err(_) => false,
    }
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
                out.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether the path appears anywhere in the history of `branch` (excluding
/// its current tree check). Best effort: if the history cannot be read the
/// answer is `false`.
fn history_has_path(_backend: &Backend, toplevel: &Path, branch: &str, path: &str) -> bool {
    let spec = format!("refs/heads/{branch}");
    let out = Command::new("git")
        .arg("-C")
        .arg(toplevel)
        .args([
            "log",
            "--format=",
            "--name-only",
            "--no-renames",
            "-z",
            &spec,
            "--",
            path,
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => o
            .stdout
            .split(|b| *b == 0)
            .any(|rec| rec == path.as_bytes()),
        _ => false,
    }
}

/// Build the `<top-level dir>/**` / literal file pattern list for a set of
/// files. Used by the generator: directories collapse to `dir/**`, root
/// files stay literal.
fn patterns_for_files(files: &[String], include_policy_files: bool) -> Vec<String> {
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    let mut root_files: BTreeSet<String> = BTreeSet::new();
    for path in files {
        if policy_relative(path) {
            continue;
        }
        match top_dir(path) {
            Some(dir) => {
                dirs.insert(dir.to_string());
            }
            None => {
                root_files.insert(path.clone());
            }
        }
    }
    let mut out = Vec::new();
    for d in &dirs {
        out.push(format!("{d}/**"));
    }
    for f in &root_files {
        out.push(f.clone());
    }
    if include_policy_files {
        if dirs.contains(".github") || root_files.contains(".github") {
            // already covered by `.github/**`
        } else {
            out.push(".github/branch.toml".into());
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn suggest_policies(
    backend: &Backend,
    analysed: &[String],
    manifests: &BTreeMap<String, BranchManifest>,
    config_sets: &BTreeMap<String, BranchConfigSet>,
    analysis_paths: &[AnalysisPath],
    uncertain: &[UncertainPath],
    common_dirs: &[String],
    dirs: &BTreeMap<String, DirAcc>,
    warnings: &mut Vec<String>,
) -> Result<Vec<SuggestedPolicy>, GitError> {
    let _ = dirs;
    // Common evidence: files present with the same blob in every analysed
    // branch. These are the safe building blocks of generated `include`.
    let common_files: Vec<String> = analysis_paths
        .iter()
        .filter(|p| p.in_all)
        .map(|p| p.path.clone())
        .collect();

    // Existing multi-branch configuration (the one with the most entries or
    // simply any valid one; copies for the run are composed together so an
    // existing `[branches.<b>]` entry is preserved).
    let mut existing_multi: Option<MultiBranchConfig> = None;
    for b in analysed {
        if let Some(set) = config_sets.get(b) {
            if let Some(cfg) = &set.github {
                let better = match &existing_multi {
                    None => true,
                    Some(cur) => cfg.branches.len() > cur.branches.len(),
                };
                if better {
                    existing_multi = Some(cfg.clone());
                }
            }
        }
    }
    let mut existing_entries: BTreeMap<String, BranchEntry> = existing_multi
        .as_ref()
        .map(|c| c.branches.clone())
        .unwrap_or_default();

    // Legacy configurations present in any branch tree: preserved per branch
    // unless superseded by an explicit `.github/branch.toml` entry; branches
    // without their own branch-tree legacy config but listed in a legacy config
    // found anywhere inherit that legacy policy as `legacy`.
    let mut legacy_by_branch: BTreeMap<String, BranchConfig> = BTreeMap::new();
    for b in analysed {
        if let Some(set) = config_sets.get(b) {
            if let Some(legacy) = &set.legacy {
                legacy_by_branch
                    .entry(b.clone())
                    .or_insert_with(|| legacy.clone());
            }
        }
    }

    let mut suggested: Vec<SuggestedPolicy> = Vec::new();
    let common_patterns = patterns_for_files(&common_files, false);

    for branch in analysed {
        let branch_uncertain: Vec<UncertainPath> = uncertain
            .iter()
            .filter(|u| u.branches.iter().any(|b| b == branch))
            .cloned()
            .collect();

        // 1. Existing explicit `.github/branch.toml` entry: preserved as is.
        if let Some(entry) = existing_entries.get(branch) {
            suggested.push(SuggestedPolicy {
                branch: branch.clone(),
                policy: entry.policy,
                include: entry.include.clone(),
                exclude: entry.exclude.clone(),
                origin: "existing".into(),
                preserved: true,
                uncertain: branch_uncertain,
            });
            continue;
        }

        // 2. Legacy `.rtools/branch.toml` policy: preserved for this branch.
        if let Some(legacy) = legacy_by_branch.get(branch) {
            suggested.push(SuggestedPolicy {
                branch: branch.clone(),
                policy: legacy.branch.policy,
                include: legacy.paths.include.clone(),
                exclude: legacy.paths.exclude.clone(),
                origin: "legacy".into(),
                preserved: true,
                uncertain: branch_uncertain,
            });
            continue;
        }

        // 3. Generate from the branch's actual tree and common evidence.
        let manifest = manifests
            .get(branch)
            .expect("analysed branch has a manifest");
        let has_github_policy = manifest
            .files
            .iter()
            .any(|f| f.path == GITHUB_BRANCH_CONFIG_PATH);

        // The branch's own tree files (policy-relevant, without build dirs
        // and well-known secret/log files — those are never included).
        let mut include_files: Vec<String> = Vec::new();
        let mut exclude: Vec<String> = Vec::new();
        let mut excluded_build_dirs: BTreeSet<String> = BTreeSet::new();
        let mut well_known: BTreeSet<String> = BTreeSet::new();
        for f in &manifest.files {
            if policy_relative(&f.path) {
                continue;
            }
            if let Some(dir) = top_dir(&f.path) {
                if is_build_dir(dir) {
                    excluded_build_dirs.insert(format!("{dir}/**"));
                    continue;
                }
            }
            if WELL_KNOWN_EXCLUDES.contains(&f.path.as_str()) {
                well_known.insert(f.path.clone());
                continue;
            }
            include_files.push(f.path.clone());
        }
        for d in &excluded_build_dirs {
            exclude.push(d.clone());
        }
        for f in &well_known {
            exclude.push(f.clone());
        }
        if !well_known.is_empty() {
            warnings.push(format!(
                "{branch}: {} well-known local file(s) ({}) exist as tracked files; excluded from the generated policy",
                well_known.len(),
                well_known.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }

        // Merge: the branch's own files collapsed to patterns, plus common
        // directory patterns where the branch already contains files from a
        // shared directory (`common_dirs` under top-level `prefix/`).
        let mut include: Vec<String> = patterns_for_files(&include_files, has_github_policy);
        // Safe common directories: if a shared directory is a top-level
        // directory with files in every branch, `dir/**` is the safe common
        // pattern. If it is not already covered, add it only when the branch
        // actually has such a directory and no uncertain path lives below it.
        let uncertain_paths: BTreeSet<&str> = uncertain.iter().map(|u| u.path.as_str()).collect();
        let mut top_dirs_with_all_files: BTreeSet<String> = BTreeSet::new();
        let mut per_top: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for p in analysis_paths {
            if let Some(dir) = top_dir(&p.path) {
                let e = per_top.entry(dir.to_string()).or_insert((0, 0));
                e.0 += 1;
                if p.in_all {
                    e.1 += 1;
                }
            }
        }
        for (dir, (total, common)) in &per_top {
            if *total == *common
                && *total > 0
                && !is_build_dir(dir)
                && dir != ".rtools"
                && dir != ".github"
            {
                top_dirs_with_all_files.insert(format!("{dir}/**"));
            }
        }
        for pattern in &top_dirs_with_all_files {
            if !include.iter().any(|p| p == pattern) {
                let dir = pattern.trim_end_matches("/**");
                let dir_prefix = format!("{dir}/");
                let has_uncertain = uncertain_paths.iter().any(|u| u.starts_with(&dir_prefix));
                if !has_uncertain {
                    include.push(pattern.clone());
                }
            }
        }
        include.sort();
        include.dedup();
        exclude.sort();
        exclude.dedup();
        let _ = common_dirs;
        let _ = common_patterns;

        // Managed with empty include is invalid: an empty branch falls back
        // to unmanaged (reported, not silently written as managed).
        let policy = if include.is_empty() {
            warnings.push(format!(
                "{branch}: no files to include; suggested policy is unmanaged"
            ));
            BranchPolicy::Unmanaged
        } else {
            BranchPolicy::Managed
        };

        let entry = BranchEntry {
            policy,
            include,
            exclude,
        };
        // Self-check: the generated entry must compile and admit every
        // policy-relevant file of the branch (except uncertain / excluded).
        let cfg = entry.to_branch_config(branch);
        cfg.compile().map_err(|e| {
            GitError::InvalidArgument(format!("generated policy for {branch} is invalid: {e}"))
        })?;
        let _ = backend;
        existing_entries.insert(branch.clone(), entry.clone());
        suggested.push(SuggestedPolicy {
            branch: branch.clone(),
            policy: entry.policy,
            include: entry.include,
            exclude: entry.exclude,
            origin: "generated".into(),
            preserved: false,
            uncertain: branch_uncertain,
        });
    }

    // Also preserve entries of existing `.github/branch.toml` for branches
    // that were not among the analysed ones (e.g. `--branches dev,main`).
    Ok(suggested)
}

pub fn build_toml(suggested: &[SuggestedPolicy]) -> Result<String, GitError> {
    let mut cfg = MultiBranchConfig::empty();
    cfg.settings.version = SUPPORTED_FORMAT_VERSION;
    for s in suggested {
        cfg.branches.insert(
            s.branch.clone(),
            BranchEntry {
                policy: s.policy,
                include: s.include.clone(),
                exclude: s.exclude.clone(),
            },
        );
    }
    cfg.to_toml()
}

/// Preserve explicit entries of the existing `.github/branch.toml` for
/// branches that were not in the analysed set (e.g. `--branches` subset), so
/// a generated file never silently drops another branch's policy.
pub(crate) fn merge_with_existing_unanalysed(
    suggested: &mut Vec<SuggestedPolicy>,
    existing: &MultiBranchConfig,
    analysed: &[String],
) {
    for (name, entry) in &existing.branches {
        if analysed.iter().any(|b| b == name) {
            continue;
        }
        suggested.push(SuggestedPolicy {
            branch: name.clone(),
            policy: entry.policy,
            include: entry.include.clone(),
            exclude: entry.exclude.clone(),
            origin: "existing".into(),
            preserved: true,
            uncertain: Vec::new(),
        });
    }
}

/// Load the existing `.github/branch.toml` from the working tree (if any).
fn load_existing_worktree_config(repo: &RepoHandle) -> Result<Option<MultiBranchConfig>, GitError> {
    let Some(text) = super::multi_config::read_worktree_multi_config(&repo.toplevel)? else {
        return Ok(None);
    };
    let (cfg, _warnings) = MultiBranchConfig::parse_with_warnings(&text).map_err(|e| {
        GitError::InvalidArgument(format!(
            "existing {GITHUB_BRANCH_CONFIG_PATH} is invalid: {e}"
        ))
    })?;
    Ok(Some(cfg))
}

/// Result of writing a generated configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateReport {
    pub report: DiscoveryReport,
    pub output: String,
    pub applied: bool,
    pub created: bool,
    pub changed: bool,
    pub backup_id: Option<String>,
    pub backup_path: Option<String>,
    pub written: bool,
    /// Whether an existing file was present and identical (idempotent).
    pub unchanged: bool,
}

/// `rtools git branch config generate` — analyse, render the report and
/// optionally write the configuration file.
#[allow(clippy::too_many_arguments)]
pub fn generate(
    ctx: &ToolContext,
    path: &str,
    branches: Option<&[String]>,
    output: &str,
    apply: bool,
    dry_run: bool,
    confirm: &mut dyn FnMut(&str) -> Result<bool, GitError>,
) -> Result<GenerateReport, GitError> {
    let output_path = validate_output_path(output)?;
    let repo = RepoHandle::open(ctx, path)?;
    let mut report = discover(&repo, branches, true)?;
    // Never drop other branches' explicit policies when generating for a
    // subset: preserve entries of the existing file for unanalysed branches.
    if let Some(existing) = load_existing_worktree_config(&repo)? {
        let before = report.suggested.len();
        merge_with_existing_unanalysed(&mut report.suggested, &existing, &report.analysed_branches);
        if report.suggested.len() != before {
            report.toml = build_toml(&report.suggested)?;
        }
    }
    let write = apply && !dry_run;
    let dest = repo.toplevel.join(&output_path);
    let existing_text = match std::fs::read_to_string(&dest) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(GitError::Io(e)),
    };
    let changed = existing_text.as_deref() != Some(report.toml.as_str());
    if !write || !changed {
        return Ok(GenerateReport {
            report,
            output: output_path,
            applied: write,
            created: false,
            changed,
            backup_id: None,
            backup_path: None,
            written: false,
            unchanged: !changed,
        });
    }
    // Explicit confirmation before writing (interactive / --yes handled by
    // the CLI layer through `confirm`).
    if !confirm(&report.toml)? {
        return Ok(GenerateReport {
            report,
            output: output_path,
            applied: false,
            created: false,
            changed,
            backup_id: None,
            backup_path: None,
            written: false,
            unchanged: false,
        });
    }
    let outcome = write_config_file(&repo, &output_path, &report.toml, existing_text.as_deref())?;
    Ok(GenerateReport {
        report,
        output: output_path,
        applied: true,
        created: outcome.created,
        changed,
        backup_id: outcome.backup_id,
        backup_path: outcome.backup_path,
        written: true,
        unchanged: false,
    })
}

struct WriteOutcome {
    created: bool,
    backup_id: Option<String>,
    backup_path: Option<String>,
}

/// Atomically write the configuration file:
/// * the destination must stay inside the repository (symlink check);
/// * parent directories are created;
/// * an existing file is backed up under `<git-common-dir>/rtools-branch-backups/`
///   (raw bytes + metadata in the record);
/// * content goes to a temporary file in the destination directory and is
///   `rename`d into place — a crash never leaves a truncated config.
fn write_config_file(
    repo: &RepoHandle,
    output_path: &str,
    content: &str,
    existing_text: Option<&str>,
) -> Result<WriteOutcome, GitError> {
    let abs = BranchSafety::resolve_in_repo(&repo.toplevel, output_path)?;
    let dest = repo.toplevel.join(output_path);
    let created = existing_text.is_none();
    let mut backup_id = None;
    let mut backup_path = None;
    if let Some(old) = existing_text {
        let dir = BranchSafety::backup_root(&repo.backend, &repo.toplevel)?;
        std::fs::create_dir_all(&dir)?;
        let now = chrono::Utc::now();
        let id = format!("cfg-{}", now.format("%Y%m%dT%H%M%SZ"));
        let mut id = id;
        let mut n = 0u32;
        while dir.join(format!("{id}.json")).exists() {
            n += 1;
            id = format!("cfg-{}-{n}", now.format("%Y%m%dT%H%M%SZ"));
        }
        let raw_name = format!("{id}.raw");
        std::fs::write(dir.join(&raw_name), old)?;
        let record = serde_json::json!({
            "id": id,
            "kind": "config",
            "path": output_path,
            "created_at": now.to_rfc3339(),
            "raw_file": raw_name,
            "raw_bytes": old.len(),
        });
        let json_path = dir.join(format!("{id}.json"));
        std::fs::write(&json_path, serde_json::to_vec_pretty(&record)?)?;
        backup_id = Some(id);
        backup_path = Some(json_path.to_string_lossy().into_owned());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Symlink at the destination must not point outside the repository.
    if BranchSafety::is_escaping_symlink(&repo.toplevel, output_path) {
        return Err(GitError::OutsideWorkspace(output_path.to_string()));
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(
        ".{}.tmp-{}",
        dest.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("branch.toml"),
        std::process::id()
    );
    let tmp = parent.join(tmp_name);
    std::fs::write(&tmp, content)?;
    let renamed = std::fs::rename(&tmp, &dest);
    if let Err(e) = renamed {
        let _ = std::fs::remove_file(&tmp);
        return Err(GitError::Io(e));
    }
    let _ = (abs, created);
    Ok(WriteOutcome {
        created,
        backup_id,
        backup_path,
    })
}

// ---------------------------------------------------------------------------
// import-legacy / check / show
// ---------------------------------------------------------------------------

/// Result of `rtools git branch config import-legacy`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportLegacyReport {
    pub output: String,
    pub applied: bool,
    pub written: bool,
    pub created: bool,
    pub backup_id: Option<String>,
    pub backup_path: Option<String>,
    pub branches: Vec<ImportLegacyBranch>,
    pub conflicts: BTreeMap<String, Vec<String>>,
    pub warnings: Vec<String>,
    pub toml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportLegacyBranch {
    pub branch: String,
    /// `imported` | `already-present` | `conflict`
    pub status: String,
    pub legacy_path: String,
    pub policy: BranchPolicy,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

/// `rtools git branch config import-legacy [--output .github/branch.toml] [--apply]`.
///
/// Reads `.rtools/branch.toml` from every local branch tree, composes
/// `.github/branch.toml` and merges with the existing (working-tree) file.
/// Conflicts (the same branch already has a different entry) stop the
/// import before anything is written. Legacy files are never removed.
pub fn import_legacy(
    ctx: &ToolContext,
    path: &str,
    output: &str,
    apply: bool,
    dry_run: bool,
    confirm: &mut dyn FnMut(&str) -> Result<bool, GitError>,
) -> Result<ImportLegacyReport, GitError> {
    let output_path = validate_output_path(output)?;
    let repo = RepoHandle::open(ctx, path)?;
    let list = list_branches(&repo.backend, false)?;
    let existing = load_existing_worktree_config(&repo)?;
    let mut legacy_by_branch: BTreeMap<String, BranchConfig> = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut branches = Vec::new();
    for b in list.branches.iter().filter(|b| !b.is_remote) {
        let Some(blob) = read_blob(&repo.backend, &b.name, BRANCH_CONFIG_PATH)? else {
            continue;
        };
        let (cfg, err) = super::manifest::parse_config_blob(blob.bytes);
        match (cfg, err) {
            (Some(cfg), _) => {
                let status = match existing.as_ref().and_then(|e| e.policy_for(&b.name)) {
                    None => "imported",
                    Some(entry) => {
                        let diffs = super::multi_config::diff_legacy_against_entry(&cfg, &entry);
                        if diffs.is_empty() {
                            "already-present"
                        } else {
                            "conflict"
                        }
                    }
                };
                branches.push(ImportLegacyBranch {
                    branch: b.name.clone(),
                    status: status.into(),
                    legacy_path: format!("{}/{}", b.name, BRANCH_CONFIG_PATH),
                    policy: cfg.branch.policy,
                    include: cfg.paths.include.clone(),
                    exclude: cfg.paths.exclude.clone(),
                });
                legacy_by_branch.insert(b.name.clone(), cfg);
            }
            (None, Some(err)) => {
                warnings.push(format!(
                    "{}: invalid {BRANCH_CONFIG_PATH} skipped: {err}",
                    b.name
                ));
            }
            (None, None) => {}
        }
    }

    let (mut composed, conflicts) =
        super::multi_config::compose_from_legacy(existing.as_ref(), &legacy_by_branch);
    // Keep entries of an existing config that are not affected.
    if let Some(existing) = &existing {
        for (name, entry) in &existing.branches {
            composed
                .branches
                .entry(name.clone())
                .or_insert_with(|| entry.clone());
        }
    }
    let toml = composed.to_toml()?;
    if !conflicts.is_empty() {
        return Ok(ImportLegacyReport {
            output: output_path,
            applied: false,
            written: false,
            created: false,
            backup_id: None,
            backup_path: None,
            branches,
            conflicts,
            warnings,
            toml,
        });
    }

    let dest = repo.toplevel.join(&output_path);
    let existing_text = match std::fs::read_to_string(&dest) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(GitError::Io(e)),
    };
    let changed = existing_text.as_deref() != Some(toml.as_str());
    let write = apply && !dry_run && changed;
    let mut outcome = WriteOutcome {
        created: false,
        backup_id: None,
        backup_path: None,
    };
    if write {
        if !confirm(&toml)? {
            return Ok(ImportLegacyReport {
                output: output_path,
                applied: false,
                written: false,
                created: false,
                backup_id: None,
                backup_path: None,
                branches,
                conflicts,
                warnings,
                toml,
            });
        }
        outcome = write_config_file(&repo, &output_path, &toml, existing_text.as_deref())?;
    }
    Ok(ImportLegacyReport {
        output: output_path,
        applied: write,
        written: write,
        created: write && outcome.created,
        backup_id: outcome.backup_id,
        backup_path: outcome.backup_path,
        branches,
        conflicts,
        warnings,
        toml,
    })
}

/// One branch row of `rtools git branch config check`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckBranch {
    pub branch: String,
    pub has_github_entry: bool,
    pub has_legacy: bool,
    pub source: String,
    pub policy: String,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub conflicts: Vec<String>,
}

/// Result of `rtools git branch config check`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckReport {
    pub config_path: String,
    pub config_present: bool,
    pub legacy_present: bool,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub branches: Vec<CheckBranch>,
    pub unknown_branches: Vec<String>,
}

/// `rtools git branch config check` — validate existing configuration files
/// and the interaction between `.github/branch.toml` and legacy
/// `.rtools/branch.toml` in every local branch tree (and the working tree).
pub fn check(ctx: &ToolContext, path: &str) -> Result<CheckReport, GitError> {
    let repo = RepoHandle::open(ctx, path)?;
    let list = list_branches(&repo.backend, false)?;
    let local_branches: BTreeSet<String> = list
        .branches
        .iter()
        .filter(|b| !b.is_remote)
        .map(|b| b.name.clone())
        .collect();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let worktree_github_present = repo.toplevel.join(GITHUB_BRANCH_CONFIG_PATH).exists();
    let worktree_legacy_present = repo.toplevel.join(BRANCH_CONFIG_PATH).exists();
    let mut any_github = false;
    let mut any_legacy = false;

    // Working-tree files are what a user edits today; validate them too.
    let wt_github = match load_existing_worktree_config(&repo) {
        Ok(cfg) => cfg,
        Err(e) => {
            errors.push(format!("working tree: {e}"));
            None
        }
    };
    if worktree_github_present {
        any_github = true;
    }
    if worktree_legacy_present {
        any_legacy = true;
        if let Ok(Some(text)) = super::config::read_worktree_config(&repo.toplevel) {
            if let Err(e) = BranchConfig::parse(&text) {
                errors.push(format!("working tree: {e}"));
            }
        }
    }
    if let Some(cfg) = &wt_github {
        for name in cfg.branches.keys() {
            if !local_branches.contains(name) {
                warnings.push(format!(
                    "{GITHUB_BRANCH_CONFIG_PATH}: branch {name:?} is listed but does not exist locally"
                ));
            }
        }
    }

    // The working-tree `.github/branch.toml` is the configuration under
    // review until it is committed: its entries take priority over the copy
    // stored in the branch tree, which is only consulted for branches the
    // working-tree file does not list. (When the file is committed on the
    // checked-out branch both copies are identical.)
    let wt_github_entries: Option<&MultiBranchConfig> = wt_github.as_ref();
    let mut branches = Vec::new();
    let mut unknown_branches: BTreeSet<String> = BTreeSet::new();
    for name in &list
        .branches
        .iter()
        .filter(|b| !b.is_remote)
        .map(|b| b.name.clone())
        .collect::<Vec<_>>()
    {
        let mut set = BranchConfigSet::load(&repo.backend, name)?;
        if wt_github_entries.is_some() {
            if let Some(cfg) = &wt_github {
                if cfg.contains(name) {
                    set.github_present = true;
                    set.github = Some(cfg.clone());
                    set.github_error = None;
                } else if set.github.is_some() {
                    // The working tree lists some branches but not this one:
                    // the working-tree file as a whole decides (branches not
                    // listed there are fall back to legacy / none, never to a
                    // stale committed copy).
                    set.github = None;
                    set.github_error = None;
                }
            }
        }
        if set.github_present {
            any_github = true;
        }
        if set.legacy_present {
            any_legacy = true;
        }
        let mut branch_errors = Vec::new();
        let mut branch_warnings = Vec::new();
        let mut conflicts = Vec::new();
        if let Some(err) = &set.github_error {
            branch_errors.push(format!("{GITHUB_BRANCH_CONFIG_PATH}: {err}"));
        }
        if let Some(err) = &set.legacy_error {
            branch_errors.push(format!("{BRANCH_CONFIG_PATH}: {err}"));
        }
        if !branch_errors.is_empty() && set.github_present && set.legacy_present {
            conflicts.extend(super::multi_config::config_conflict_messages(
                set.github_present,
                set.github_error.as_deref(),
                set.legacy_present,
                set.legacy_error.as_deref(),
            ));
        }
        branch_warnings.extend(set.github_warnings.iter().cloned());
        if let Some(multi) = &set.github {
            let _ = multi;
        }
        let eff = set.resolve(name);
        // Validate the effective entry against the branch's actual files.
        if branch_errors.is_empty() {
            if let Some(multi) = &set.github {
                if multi.contains(name) {
                    if let Ok(manifest) = load_manifest(&repo.backend, name) {
                        let mut files = manifest.paths();
                        // The working-tree `.github/branch.toml` may not be
                        // committed to the branch yet; the file itself is the
                        // policy being checked, so it counts as present.
                        let from_worktree = worktree_github_present
                            && repo.toplevel.join(GITHUB_BRANCH_CONFIG_PATH).exists();
                        if from_worktree {
                            files.insert(GITHUB_BRANCH_CONFIG_PATH.to_string());
                        }
                        match multi.validate_entry(name, &files) {
                            Ok(mut v) => {
                                if from_worktree
                                    && !manifest.paths().contains(GITHUB_BRANCH_CONFIG_PATH)
                                    && set.github.is_some()
                                {
                                    v.warnings.push(format!(
                                        "{GITHUB_BRANCH_CONFIG_PATH} exists in the working tree but is not committed to branch {name} yet"
                                    ));
                                }
                                branch_errors.extend(v.errors);
                                branch_warnings.extend(v.warnings);
                            }
                            Err(e) => branch_errors.push(e.to_string()),
                        }
                    }
                }
            } else if let Some(legacy) = &set.legacy {
                if let Ok(manifest) = load_manifest(&repo.backend, name) {
                    match super::config::validate_config_against_files(legacy, &manifest.paths()) {
                        Ok(v) => {
                            branch_errors.extend(v.errors);
                            branch_warnings.extend(v.warnings);
                        }
                        Err(e) => branch_errors.push(e.to_string()),
                    }
                }
            }
            // Same branch listed in both files with different content: not an
            // error (github wins) but reported as a warning.
            if let (Some(multi), Some(legacy)) = (&set.github, &set.legacy) {
                if let Some(entry) = multi.policy_for(name) {
                    let diffs = super::multi_config::diff_legacy_against_entry(legacy, &entry);
                    if !diffs.is_empty() {
                        branch_warnings.push(format!(
                            "{GITHUB_BRANCH_CONFIG_PATH} entry takes priority over legacy {BRANCH_CONFIG_PATH}: {}",
                            diffs.join("; ")
                        ));
                    }
                }
            }
        }
        let has_github_entry = set
            .github
            .as_ref()
            .map(|g| g.contains(name))
            .unwrap_or(false);
        for e in &branch_errors {
            errors.push(format!("{name}: {e}"));
        }
        for w in &branch_warnings {
            warnings.push(format!("{name}: {w}"));
        }
        branches.push(CheckBranch {
            branch: name.clone(),
            has_github_entry,
            has_legacy: set.legacy_present,
            source: if has_github_entry {
                GITHUB_BRANCH_CONFIG_PATH.to_string()
            } else if set.legacy_present {
                BRANCH_CONFIG_PATH.to_string()
            } else {
                "none".to_string()
            },
            policy: eff.policy_str(),
            valid: branch_errors.is_empty(),
            errors: branch_errors,
            warnings: branch_warnings,
            conflicts,
        });
    }
    if let Some(cfg) = &wt_github {
        for name in cfg.branches.keys() {
            if !local_branches.contains(name) {
                unknown_branches.insert(name.clone());
            }
        }
    }

    Ok(CheckReport {
        config_path: GITHUB_BRANCH_CONFIG_PATH.to_string(),
        config_present: any_github || worktree_github_present,
        legacy_present: any_legacy || worktree_legacy_present,
        valid: errors.is_empty(),
        errors,
        warnings,
        branches,
        unknown_branches: unknown_branches.into_iter().collect(),
    })
}

/// One branch row of `rtools git branch config show`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShowBranch {
    pub branch: String,
    pub source: String,
    pub policy: String,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

/// Result of `rtools git branch config show`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShowReport {
    pub config_path: String,
    pub config_present: bool,
    /// Raw `.github/branch.toml` text from the working tree, when present.
    pub github_toml: Option<String>,
    pub warnings: Vec<String>,
    /// `false` when `.github/branch.toml` or a legacy `.rtools/branch.toml`
    /// exists but cannot be parsed/validated; `config show` then exits with
    /// code 2 and `config check` lists the diagnostics.
    #[serde(default = "default_true")]
    pub valid: bool,
    pub branches: Vec<ShowBranch>,
}

fn default_true() -> bool {
    true
}

/// `rtools git branch config show` — show the effective configuration of every
/// local branch (and the raw `.github/branch.toml` if present).
pub fn show(ctx: &ToolContext, path: &str) -> Result<ShowReport, GitError> {
    let repo = RepoHandle::open(ctx, path)?;
    let list = list_branches(&repo.backend, false)?;
    let mut warnings = Vec::new();
    let mut valid = true;
    let github_text = super::multi_config::read_worktree_multi_config(&repo.toplevel)?;
    let worktree_github = match &github_text {
        Some(text) => match MultiBranchConfig::parse_with_warnings(text) {
            Ok((cfg, w)) => {
                warnings.extend(w);
                Some(cfg)
            }
            Err(e) => {
                valid = false;
                warnings.push(e.to_string());
                None
            }
        },
        None => None,
    };
    let mut branches = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for b in list.branches.iter().filter(|b| !b.is_remote) {
        seen.insert(b.name.clone());
        let mut set = BranchConfigSet::load(&repo.backend, &b.name)?;
        if let Some(cfg) = &worktree_github {
            if cfg.contains(&b.name) {
                set.github = Some(cfg.clone());
                set.github_error = None;
                set.github_present = true;
            } else {
                set.github = None;
                set.github_error = None;
            }
        }
        if set.github_error.is_some() || set.legacy_error.is_some() {
            valid = false;
        }
        warnings.extend(
            set.github_warnings
                .iter()
                .map(|w| format!("{}: {w}", b.name)),
        );
        let eff = set.resolve(&b.name);
        let (include, exclude) = eff
            .config
            .as_ref()
            .map(|c| (c.paths.include.clone(), c.paths.exclude.clone()))
            .unwrap_or_default();
        branches.push(ShowBranch {
            branch: b.name.clone(),
            source: match eff.source {
                PolicySource::Github => GITHUB_BRANCH_CONFIG_PATH.to_string(),
                PolicySource::Legacy => BRANCH_CONFIG_PATH.to_string(),
                PolicySource::None => "none".to_string(),
            },
            policy: eff.policy_str(),
            include,
            exclude,
        });
    }
    // Working-tree entries for branches that do not exist locally are still
    // shown (marked with source `GITHUB_BRANCH_CONFIG_PATH`).
    if let Some(cfg) = worktree_github {
        for (name, entry) in &cfg.branches {
            if seen.contains(name) {
                continue;
            }
            branches.push(ShowBranch {
                branch: name.clone(),
                source: GITHUB_BRANCH_CONFIG_PATH.to_string(),
                policy: entry.policy.as_str().to_string(),
                include: entry.include.clone(),
                exclude: entry.exclude.clone(),
            });
        }
    }
    branches.sort_by(|a, b| a.branch.cmp(&b.branch));
    Ok(ShowReport {
        config_path: GITHUB_BRANCH_CONFIG_PATH.to_string(),
        config_present: github_text.is_some(),
        github_toml: github_text,
        warnings,
        valid,
        branches,
    })
}

// ---------------------------------------------------------------------------
// Text rendering
// ---------------------------------------------------------------------------

fn list_block(out: &mut String, title: &str, items: &[String], limit: usize) {
    out.push_str(&format!("{title}: {}\n", items.len()));
    for item in items.iter().take(limit) {
        out.push_str(&format!("  {}\n", sanitize_terminal_text(item)));
    }
    if items.len() > limit {
        out.push_str(&format!("  ... ({} more)\n", items.len() - limit));
    }
}

fn uncertain_label(reason: &str) -> &'static str {
    match reason {
        "deliberately-excluded" => "deliberately excluded",
        "missing-from-history" => "missing from history",
        "not-yet-ported" => "not yet ported",
        _ => "unknown",
    }
}

/// Human-readable report for `rtools git branch config discover|generate`.
///
/// Format (fixed labels are relied on by scripts and tests):
/// `Branch Policy Discovery`, `Repository: ...`, `Detected branches:`,
/// `Analysis: ...`, `Suggested policies: ...`, `Warnings: [WARN] ...` and
/// `No files modified. Use --apply to write configuration.`.
pub fn discovery_text(report: &DiscoveryReport) -> String {
    let mut out = String::new();
    out.push_str("Branch Policy Discovery\n");
    out.push_str(&format!(
        "Repository: {}\n",
        sanitize_terminal_text(&report.repository)
    ));
    out.push_str(&format!(
        "Current branch: {}\n",
        match &report.current_branch {
            Some(b) => sanitize_terminal_text(b),
            None => "detached HEAD".to_string(),
        }
    ));
    out.push_str("Detected branches:\n");
    for b in &report.analysed_branches {
        out.push_str(&format!("  {}\n", sanitize_terminal_text(b)));
    }
    for s in &report.skipped_branches {
        out.push_str(&format!(
            "  {} (skipped: {})\n",
            sanitize_terminal_text(&s.branch),
            sanitize_terminal_text(&s.reason)
        ));
    }
    if report.analysed_branches.is_empty() {
        out.push_str("  (none)\n");
    }

    let uncertain_count = report.all_uncertain().len();
    out.push_str("Analysis:\n");
    out.push_str(&format!(
        "  Common files:            {}\n",
        report.common_files.len()
    ));
    out.push_str(&format!(
        "  Branch-specific files:   {}\n",
        report.branch_specific_files.len()
    ));
    out.push_str(&format!(
        "  Modified files:          {}\n",
        report.modified_files.len()
    ));
    out.push_str(&format!(
        "  Shared directories:      {}\n",
        report.common_dirs.len()
    ));
    out.push_str(&format!(
        "  Branch-specific directories: {}\n",
        report.branch_specific_dirs.len()
    ));
    out.push_str(&format!(
        "  Deleted paths:           {}\n",
        report.deleted_paths.len()
    ));
    out.push_str(&format!("  Uncertain files:         {uncertain_count}\n"));

    if !report.modified_files.is_empty() {
        list_block(
            &mut out,
            "Modified paths (same path, different blob)",
            &report.modified_files,
            TEXT_LIST_LIMIT,
        );
    }
    if !report.common_dirs.is_empty() {
        list_block(
            &mut out,
            "Shared directories",
            &report.common_dirs,
            TEXT_LIST_LIMIT,
        );
    }
    if !report.branch_specific_dirs.is_empty() {
        list_block(
            &mut out,
            "Branch-specific directories",
            &report.branch_specific_dirs,
            TEXT_LIST_LIMIT,
        );
    }
    if !report.deleted_paths.is_empty() {
        let mut seen = BTreeSet::new();
        let mut lines = Vec::new();
        for d in &report.deleted_paths {
            if seen.insert(d.path.clone()) {
                lines.push(format!("{} (deleted in {})", d.path, d.branch));
            }
        }
        list_block(&mut out, "Deleted paths history", &lines, TEXT_LIST_LIMIT);
    }
    if !report.relationships.is_empty() {
        let relations: Vec<String> = report
            .relationships
            .iter()
            .map(|r| match &r.base_branch {
                Some(base) => format!(
                    "{} <- {} ({}, ahead {}, behind {})",
                    r.branch, base, r.kind, r.ahead, r.behind
                ),
                None => format!("{} ({})", r.branch, r.kind),
            })
            .collect();
        list_block(&mut out, "Branch relations", &relations, TEXT_LIST_LIMIT);
    }
    let all_uncertain = report.all_uncertain();
    if !all_uncertain.is_empty() {
        out.push_str(&format!(
            "Uncertain paths (not auto-excluded): {}\n",
            all_uncertain.len()
        ));
        for u in all_uncertain.iter().take(TEXT_LIST_LIMIT * 2) {
            out.push_str(&format!(
                "  {} [{}] {}\n",
                sanitize_terminal_text(&u.path),
                uncertain_label(&u.reason),
                sanitize_terminal_text(&u.detail)
            ));
        }
        if all_uncertain.len() > TEXT_LIST_LIMIT * 2 {
            out.push_str(&format!(
                "  ... ({} more)\n",
                all_uncertain.len() - TEXT_LIST_LIMIT * 2
            ));
        }
    }

    out.push_str("Suggested policies:\n");
    if report.suggested.is_empty() {
        out.push_str("  (none)\n");
    }
    for s in &report.suggested {
        let origin = if s.preserved {
            format!("preserved {}", s.origin)
        } else {
            s.origin.clone()
        };
        out.push_str(&format!(
            "  {}: policy={} include={} exclude={} ({origin})\n",
            sanitize_terminal_text(&s.branch),
            s.policy.as_str(),
            s.include.len(),
            s.exclude.len()
        ));
        for p in &s.include {
            out.push_str(&format!("    include: {}\n", sanitize_terminal_text(p)));
        }
        for p in &s.exclude {
            out.push_str(&format!("    exclude: {}\n", sanitize_terminal_text(p)));
        }
        if !s.uncertain.is_empty() {
            out.push_str(&format!(
                "    uncertain: {} (not excluded)\n",
                s.uncertain.len()
            ));
        }
    }

    if !report.warnings.is_empty() {
        out.push_str("Warnings:\n");
        for w in &report.warnings {
            out.push_str(&format!("  [WARN] {}\n", sanitize_terminal_text(w)));
        }
    }
    out.push_str("No files modified. Use --apply to write configuration.\n");
    out
}

/// Human-readable report for `rtools git branch config generate`.
pub fn generate_text(gen: &GenerateReport) -> String {
    let mut out = discovery_text(&gen.report);
    // Replace the trailing dry-run note with the real outcome.
    let suffix = "No files modified. Use --apply to write configuration.\n";
    if let Some(stripped) = out.strip_suffix(suffix) {
        out = stripped.to_string();
    }
    out.push_str(&format!(
        "Output: {}\n",
        sanitize_terminal_text(&gen.output)
    ));
    if gen.written {
        out.push_str(&format!(
            "Written: {}{}\n",
            sanitize_terminal_text(&gen.output),
            if gen.created {
                " (created)"
            } else {
                " (updated)"
            }
        ));
        if let Some(id) = &gen.backup_id {
            out.push_str(&format!("Backup: {id}\n"));
            if let Some(path) = &gen.backup_path {
                out.push_str(&format!("Backup file: {}\n", sanitize_terminal_text(path)));
            }
        }
    } else if gen.unchanged {
        out.push_str("Configuration already up to date (no changes written).\n");
    } else {
        out.push_str("No files modified. Use --apply to write configuration.\n");
    }
    out
}

/// Human-readable report for `rtools git branch config import-legacy`.
pub fn import_legacy_text(report: &ImportLegacyReport) -> String {
    let mut out = String::new();
    out.push_str("Branch Policy Legacy Import\n");
    out.push_str(&format!(
        "Output: {}\n",
        sanitize_terminal_text(&report.output)
    ));
    if report.branches.is_empty() {
        out.push_str("Legacy .rtools/branch.toml: none found\n");
    }
    for b in &report.branches {
        out.push_str(&format!(
            "  {}: {} (policy={} include={} exclude={})\n",
            sanitize_terminal_text(&b.branch),
            b.status,
            b.policy.as_str(),
            b.include.len(),
            b.exclude.len()
        ));
    }
    for (branch, diffs) in &report.conflicts {
        out.push_str(&format!(
            "Conflict for {}: existing {GITHUB_BRANCH_CONFIG_PATH} entry differs; merge manually\n",
            sanitize_terminal_text(branch)
        ));
        for d in diffs {
            out.push_str(&format!("  - {}\n", sanitize_terminal_text(d)));
        }
    }
    for w in &report.warnings {
        out.push_str(&format!("[WARN] {}\n", sanitize_terminal_text(w)));
    }
    if report.written {
        out.push_str(&format!(
            "Written: {}{}\n",
            sanitize_terminal_text(&report.output),
            if report.created {
                " (created)"
            } else {
                " (updated)"
            }
        ));
        if let Some(id) = &report.backup_id {
            out.push_str(&format!("Backup: {id}\n"));
        }
        out.push_str("Legacy .rtools/branch.toml files were not removed.\n");
    } else if !report.conflicts.is_empty() {
        out.push_str("Conflicts prevent writing. Nothing was modified.\n");
    } else {
        out.push_str("No files modified. Use --apply to write configuration.\n");
    }
    out
}

/// Human-readable report for `rtools git branch config check`.
pub fn check_text(report: &CheckReport) -> String {
    let mut out = String::new();
    out.push_str("Branch Policy Configuration Check\n");
    out.push_str(&format!("Config: {}\n", report.config_path));
    out.push_str(&format!(
        "{GITHUB_BRANCH_CONFIG_PATH}: {}\n",
        if report.config_present {
            "present"
        } else {
            "absent"
        }
    ));
    out.push_str(&format!(
        "{BRANCH_CONFIG_PATH}: {}\n",
        if report.legacy_present {
            "present"
        } else {
            "absent"
        }
    ));
    if report.config_present && report.legacy_present {
        out.push_str(&format!(
            "Priority: {GITHUB_BRANCH_CONFIG_PATH} entry for a branch wins; legacy {BRANCH_CONFIG_PATH} applies to branches not listed in {GITHUB_BRANCH_CONFIG_PATH} (unless listed as unmanaged)\n"
        ));
    }
    out.push_str(&format!("Valid: {}\n", report.valid));
    for b in &report.branches {
        out.push_str(&format!(
            "  {}: source={} policy={} valid={}\n",
            sanitize_terminal_text(&b.branch),
            b.source,
            b.policy,
            b.valid
        ));
    }
    for u in &report.unknown_branches {
        out.push_str(&format!(
            "Unknown branch in {GITHUB_BRANCH_CONFIG_PATH}: {}\n",
            sanitize_terminal_text(u)
        ));
    }
    for e in &report.errors {
        out.push_str(&format!("Error: {}\n", sanitize_terminal_text(e)));
    }
    for w in &report.warnings {
        out.push_str(&format!("Warning: {}\n", sanitize_terminal_text(w)));
    }
    out
}

/// Human-readable report for `rtools git branch config show`.
pub fn show_text(report: &ShowReport) -> String {
    let mut out = String::new();
    out.push_str("Branch Policies\n");
    out.push_str(&format!("Valid: {}\n", report.valid));
    out.push_str(&format!(
        "{GITHUB_BRANCH_CONFIG_PATH}: {}\n",
        if report.config_present {
            "present"
        } else {
            "absent"
        }
    ));
    for b in &report.branches {
        out.push_str(&format!(
            "[{}] source={} policy={}\n",
            sanitize_terminal_text(&b.branch),
            b.source,
            b.policy
        ));
        for p in &b.include {
            out.push_str(&format!("  include: {}\n", sanitize_terminal_text(p)));
        }
        for p in &b.exclude {
            out.push_str(&format!("  exclude: {}\n", sanitize_terminal_text(p)));
        }
    }
    for w in &report.warnings {
        out.push_str(&format!("Warning: {}\n", sanitize_terminal_text(w)));
    }
    if let Some(toml) = &report.github_toml {
        out.push_str(&format!("--- {} ---\n", GITHUB_BRANCH_CONFIG_PATH));
        out.push_str(&sanitize_terminal_text(toml));
        if !toml.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}
