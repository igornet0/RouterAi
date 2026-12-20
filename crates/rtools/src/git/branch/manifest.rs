//! `BranchManifest` — the actual file composition of a branch (from its Git
//! tree) plus its parsed policy.
//!
//! Tree listing works on both backends: libgit2 for SHA-1 repositories and
//! the system `git` CLI for SHA-256 repositories. No working-tree scanning is
//! used for the "what does this branch contain" question, so a dirty working
//! tree can never influence the plan.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

use super::config::{BranchConfig, BranchPolicy, BRANCH_CONFIG_PATH};

/// A single blob entry of a branch tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestFile {
    /// Repository-relative path with forward slashes.
    pub path: String,
    /// Blob object id (hex).
    pub oid: String,
    /// File mode as recorded in the tree (`100644`, `100755`, `120000`, ...).
    pub mode: String,
    /// Blob size in bytes.
    pub size: u64,
}

/// Actual composition of one branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchManifest {
    pub branch: String,
    pub commit: Option<String>,
    pub files: Vec<ManifestFile>,
    /// Parsed `.rtools/branch.toml`, if present and valid.
    pub config: Option<BranchConfig>,
    /// Raw policy parse error, if the file exists but is invalid.
    pub config_error: Option<String>,
}

impl BranchManifest {
    /// Sorted set of file paths in the branch.
    pub(crate) fn paths(&self) -> BTreeSet<String> {
        self.files.iter().map(|f| f.path.clone()).collect()
    }

    /// File map for lookups.
    pub(crate) fn file_map(&self) -> std::collections::BTreeMap<String, &ManifestFile> {
        self.files.iter().map(|f| (f.path.clone(), f)).collect()
    }

    pub(crate) fn policy(&self) -> Option<BranchPolicy> {
        self.config.as_ref().map(|c| c.branch.policy)
    }
}

/// A blob read out of a branch tree (or the working tree).
#[derive(Debug, Clone)]
pub struct BlobContent {
    pub bytes: Vec<u8>,
    pub mode: String,
}

/// Resolve a branch (or any rev) to a commit + tree and list its blobs.
pub(crate) fn load_manifest(backend: &Backend, branch: &str) -> Result<BranchManifest, GitError> {
    if !is_safe_branch_name(branch) {
        return Err(GitError::InvalidArgument(format!(
            "invalid branch name: {branch:?}"
        )));
    }
    let (commit, files) = match backend {
        Backend::Libgit2(repo) => list_tree_libgit2(repo, branch)?,
        Backend::Cli { toplevel } => list_tree_cli(toplevel, branch)?,
    };

    // Read `.rtools/branch.toml` from the branch tree (not the working tree).
    let raw = read_blob(backend, branch, BRANCH_CONFIG_PATH)?;
    let (config, config_error) = match raw {
        None => (None, None),
        Some(blob) => match String::from_utf8(blob.bytes) {
            Ok(text) => match BranchConfig::parse(&text) {
                Ok(cfg) => (Some(cfg), None),
                Err(e) => (None, Some(e.to_string())),
            },
            Err(e) => (
                None,
                Some(format!("{BRANCH_CONFIG_PATH} is not valid UTF-8: {e}")),
            ),
        },
    };

    Ok(BranchManifest {
        branch: branch.to_string(),
        commit,
        files,
        config,
        config_error,
    })
}

/// Effective manifest of `branch` for the current repository state: the
/// committed Git tree of the branch, overlaid with the index (staged changes
/// and a staged `.rtools/branch.toml`) when the branch is currently
/// checked out. Untracked working-tree files never participate, so a dirty
/// working tree cannot influence validation, listing or plans; a freshly
/// staged policy edit does take effect.
pub(crate) fn load_effective_manifest(
    backend: &Backend,
    toplevel: &std::path::Path,
    branch: &str,
) -> Result<BranchManifest, GitError> {
    let committed = load_manifest(backend, branch)?;
    if !is_checked_out(backend, toplevel, branch) {
        return Ok(committed);
    }
    let (raw, config_blob) = match read_index_overlay(backend, toplevel) {
        Ok(v) => v,
        Err(_) => return Ok(committed),
    };
    let mut manifest = committed.clone();
    let overlay = index_overlay_diff(&committed, &raw);
    let mut by_path: std::collections::BTreeMap<String, ManifestFile> = committed
        .files
        .iter()
        .cloned()
        .map(|f| (f.path.clone(), f))
        .collect();
    for (path, entry) in overlay {
        match entry {
            Some(f) => {
                by_path.insert(path, f);
            }
            None => {
                by_path.remove(&path);
            }
        }
    }
    manifest.files = by_path.into_values().collect();
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(blob) = config_blob {
        let (config, config_error) = parse_config_blob(blob);
        if committed.config != config || committed.config_error != config_error {
            manifest.config = config;
            manifest.config_error = config_error;
        }
    }
    Ok(manifest)
}

/// Read one blob from a branch tree.
pub(crate) fn read_blob(
    backend: &Backend,
    branch: &str,
    path: &str,
) -> Result<Option<BlobContent>, GitError> {
    if !super::config::is_safe_repo_path(path) {
        return Err(GitError::InvalidArgument(format!("unsafe path: {path:?}")));
    }
    match backend {
        Backend::Libgit2(repo) => {
            let tree = rev_tree(repo, branch)?;
            let Ok(entry) = tree.get_path(std::path::Path::new(path)) else {
                return Ok(None);
            };
            let Some(obj) = entry.to_object(repo).ok() else {
                return Ok(None);
            };
            let Some(blob) = obj.as_blob() else {
                return Ok(None);
            };
            Ok(Some(BlobContent {
                bytes: blob.content().to_vec(),
                mode: mode_string(entry.filemode()),
            }))
        }
        Backend::Cli { toplevel } => {
            let spec = format!("{branch}:{path}");
            match run_git(toplevel, &["cat-file", "-t", &spec]) {
                Ok(kind) if String::from_utf8_lossy(&kind).trim() == "blob" => {}
                Ok(_) => return Ok(None),
                Err(GitError::Cli(msg)) if is_missing_object(&msg) => return Ok(None),
                Err(e) => return Err(e),
            }
            let bytes = run_git(toplevel, &["cat-file", "blob", &spec])?;
            let meta = run_git(toplevel, &["ls-tree", branch, "--", path])?;
            let mode = String::from_utf8_lossy(&meta)
                .split_whitespace()
                .next()
                .unwrap_or("100644")
                .to_string();
            Ok(Some(BlobContent { bytes, mode }))
        }
    }
}

/// Resolve a branch name to its commit id (or `None` if it does not exist).
pub(crate) fn resolve_branch_commit(
    backend: &Backend,
    branch: &str,
) -> Result<Option<String>, GitError> {
    match backend {
        Backend::Libgit2(repo) => match repo.find_branch(branch, git2::BranchType::Local) {
            Ok(b) => Ok(b.get().target().map(|oid| oid.to_string())),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        },
        Backend::Cli { toplevel } => {
            let full = format!("refs/heads/{branch}");
            match run_git(toplevel, &["rev-parse", "--verify", &full]) {
                Ok(out) => {
                    let s = String::from_utf8_lossy(&out).trim().to_string();
                    if s.is_empty() {
                        Ok(None)
                    } else {
                        Ok(Some(s))
                    }
                }
                Err(GitError::Cli(msg))
                    if msg.contains("Needed a single revision")
                        || msg.contains("not a valid object name")
                        || msg.contains("unknown revision") =>
                {
                    Ok(None)
                }
                Err(e) => Err(e),
            }
        }
    }
}

fn rev_tree<'a>(repo: &'a git2::Repository, branch: &str) -> Result<git2::Tree<'a>, GitError> {
    let obj = repo.revparse_single(&format!("refs/heads/{branch}^{{tree}}"))?;
    obj.peel_to_tree()
        .map_err(|_| GitError::InvalidArgument(format!("branch not found: {branch}")))
}

fn list_tree_libgit2(
    repo: &git2::Repository,
    branch: &str,
) -> Result<(Option<String>, Vec<ManifestFile>), GitError> {
    let branch_ref = repo.find_branch(branch, git2::BranchType::Local)?;
    let commit = branch_ref.get().target().map(|oid| oid.to_string());
    let tree = branch_ref
        .get()
        .peel_to_tree()
        .map_err(|e| GitError::InvalidArgument(format!("branch {branch} has no tree: {e}")))?;
    let mut files = Vec::new();
    tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
        if entry.kind() != Some(git2::ObjectType::Blob) {
            return git2::TreeWalkResult::Ok;
        }
        let Ok(name) = entry.name() else {
            return git2::TreeWalkResult::Ok;
        };
        let path = if root.is_empty() {
            name.to_string()
        } else {
            format!("{root}{name}")
        };
        let path = path.replace('\\', "/");
        let oid = entry.id().to_string();
        let size = repo
            .find_blob(entry.id())
            .map(|b| b.size() as u64)
            .unwrap_or(0);
        files.push(ManifestFile {
            path,
            oid,
            mode: mode_string(entry.filemode()),
            size,
        });
        git2::TreeWalkResult::Ok
    })?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((commit, files))
}

fn list_tree_cli(
    toplevel: &std::path::Path,
    branch: &str,
) -> Result<(Option<String>, Vec<ManifestFile>), GitError> {
    let commit = resolve_branch_commit(
        &Backend::Cli {
            toplevel: toplevel.to_path_buf(),
        },
        branch,
    )?;
    if commit.is_none() {
        return Err(GitError::InvalidArgument(format!(
            "branch not found: {branch}"
        )));
    }
    // `-l` adds the blob size as the 4th field; `-z` avoids quoting.
    let out = run_git(
        toplevel,
        &["ls-tree", "-r", "-l", "-z", &format!("refs/heads/{branch}")],
    )?;
    let mut files = Vec::new();
    for record in out.split(|b| *b == 0) {
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        let Some((meta, path)) = text.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split_whitespace();
        let mode = parts.next().unwrap_or("100644").to_string();
        let _kind = parts.next();
        let oid = parts.next().unwrap_or("").to_string();
        let size = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if !mode.starts_with("100") && mode != "120000" {
            continue;
        }
        files.push(ManifestFile {
            path: path.replace('\\', "/"),
            oid,
            mode,
            size,
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((commit, files))
}

/// Whether the currently checked-out branch is `branch`.
pub(crate) fn is_checked_out(backend: &Backend, toplevel: &std::path::Path, branch: &str) -> bool {
    match backend {
        Backend::Libgit2(repo) => {
            repo.head()
                .ok()
                .filter(|h| h.is_branch())
                .and_then(|h| h.shorthand().ok().map(|s| s.to_string()))
                .as_deref()
                == Some(branch)
        }
        Backend::Cli { .. } => {
            let out = run_git(toplevel, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_default();
            String::from_utf8_lossy(&out).trim() == branch
        }
    }
}

/// Entries of the index overlay: `Some(file)` for a path present in the
/// staged tree, `None` for a path the committed tree has but the index no
/// longer does (staged removal).
pub(crate) type IndexOverlay = Vec<(String, Option<ManifestFile>)>;

/// Build the index overlay relative to the committed tree of `branch`.
///
/// `raw` is what [`read_index_overlay`] returned. A path is recorded only
/// when its staged state differs from the committed tree: staged additions
/// and modifications map to `Some(file)`, staged removals map to `None`, and
/// untouched paths are omitted so the overlay never resurrects a file that
/// only exists in the working tree as untracked.
pub(crate) fn index_overlay_diff(committed: &BranchManifest, raw: &IndexOverlay) -> IndexOverlay {
    let committed_map = committed.file_map();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = IndexOverlay::new();
    for (path, entry) in raw {
        seen.insert(path.clone());
        match (committed_map.get(path), entry) {
            (Some(c), Some(f)) if c.oid == f.oid && c.mode == f.mode => {}
            (_, Some(f)) => out.push((path.clone(), Some(f.clone()))),
            (Some(_), None) => out.push((path.clone(), None)),
            (None, None) => {}
        }
    }
    for path in committed_map.keys() {
        if !seen.contains(path) {
            out.push((path.clone(), None));
        }
    }
    out
}

/// Read the index (staging area): every entry maps to `Some(file)`; paths
/// that exist in the committed tree but were removed from the index map to
/// `None`. Also returns the staged blob of `.rtools/branch.toml` if present.
///
/// The tuple layout is compatible with the overlay consumed by
/// [`BranchComparator::plan_with_effective_target`]; entries that match the
/// committed tree simply leave the target state unchanged.
pub(crate) fn read_index_overlay(
    backend: &Backend,
    toplevel: &std::path::Path,
) -> Result<(IndexOverlay, Option<Vec<u8>>), GitError> {
    let mut entries: IndexOverlay = Vec::new();
    let mut config_blob: Option<Vec<u8>> = None;
    match backend {
        Backend::Libgit2(repo) => {
            let index = repo.index()?;
            for entry in index.iter() {
                let Ok(path) = std::str::from_utf8(&entry.path) else {
                    continue;
                };
                let path = path.replace('\\', "/");
                if entry.mode == 0o160000 {
                    continue;
                }
                let oid = entry.id;
                let file = ManifestFile {
                    path: path.clone(),
                    oid: oid.to_string(),
                    mode: mode_string(entry.mode as i32),
                    size: repo.find_blob(oid).map(|b| b.size() as u64).unwrap_or(0),
                };
                if path == BRANCH_CONFIG_PATH {
                    if let Ok(blob) = repo.find_blob(oid) {
                        config_blob = Some(blob.content().to_vec());
                    }
                }
                entries.push((path, Some(file)));
            }
        }
        Backend::Cli { .. } => {
            let out = run_git(toplevel, &["ls-files", "--stage", "-z"])?;
            for record in out.split(|b| *b == 0) {
                if record.is_empty() {
                    continue;
                }
                let text = String::from_utf8_lossy(record);
                let Some((meta, path)) = text.split_once('\t') else {
                    continue;
                };
                let mut parts = meta.split_whitespace();
                let mode = parts.next().unwrap_or("100644").to_string();
                let oid = parts.next().unwrap_or("").to_string();
                if mode == "160000" {
                    continue;
                }
                let path = path.replace('\\', "/");
                let bytes = run_git(toplevel, &["cat-file", "blob", &oid]).ok();
                let size = bytes.as_ref().map(|b| b.len() as u64).unwrap_or(0);
                if path == BRANCH_CONFIG_PATH {
                    config_blob = bytes;
                }
                entries.push((
                    path.clone(),
                    Some(ManifestFile {
                        path,
                        oid,
                        mode,
                        size,
                    }),
                ));
            }
        }
    }
    Ok((entries, config_blob))
}

/// Parse `.rtools/branch.toml` bytes into a config / error pair.
pub(crate) fn parse_config_blob(bytes: Vec<u8>) -> (Option<BranchConfig>, Option<String>) {
    match String::from_utf8(bytes) {
        Ok(text) => match BranchConfig::parse(&text) {
            Ok(cfg) => (Some(cfg), None),
            Err(e) => (None, Some(e.to_string())),
        },
        Err(e) => (
            None,
            Some(format!("{BRANCH_CONFIG_PATH} is not valid UTF-8: {e}")),
        ),
    }
}

fn mode_string(mode: i32) -> String {
    match mode {
        0o100644 => "100644".into(),
        0o100755 => "100755".into(),
        0o120000 => "120000".into(),
        0o040000 => "040000".into(),
        0o160000 => "160000".into(),
        other => format!("{other:o}"),
    }
}

fn is_missing_object(msg: &str) -> bool {
    let lower = msg.to_lowercase();
    // "fatal: path '.rtools/branch.toml' does not exist in 'main'" — the path
    // is absent from a branch that does exist; treat as "no config".
    lower.contains("does not exist in '")
        || lower.contains("not a valid object name")
        || lower.contains("unknown revision")
        || lower.contains("exists on disk, but not in")
}

/// Branch names are used as revspec inputs for `git` CLI; restrict them to
/// characters that cannot be interpreted as options or rev syntax.
pub(crate) fn is_safe_branch_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('-') || name.starts_with('.') {
        return false;
    }
    if name.contains("..") || name.contains("@{") || name.contains(' ') || name.contains('~') {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '+'))
}
