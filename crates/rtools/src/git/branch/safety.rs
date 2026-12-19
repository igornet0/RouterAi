//! `BranchSafety` — guards for synchronization: path confinement, working
//! tree cleanliness, backups and restoration.

use std::path::{Component, Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;

use super::config::is_safe_repo_path;

/// Directory inside the git common dir where removed files are backed up.
pub const BACKUP_DIR_NAME: &str = "rtools-branch-backups";

/// Snapshot of the working tree state that could conflict with a sync.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DirtyState {
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
    pub conflicts: Vec<String>,
}

impl DirtyState {
    pub(crate) fn is_clean(&self) -> bool {
        self.staged.is_empty()
            && self.unstaged.is_empty()
            && self.untracked.is_empty()
            && self.conflicts.is_empty()
    }

    #[allow(dead_code)]
    pub(crate) fn is_clean_ignoring(&self, ignore_untracked: bool) -> bool {
        self.staged.is_empty()
            && self.unstaged.is_empty()
            && self.conflicts.is_empty()
            && (ignore_untracked || self.untracked.is_empty())
    }
}

/// Backup record written to `<git-common-dir>/rtools-branch-backups/<id>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRecord {
    pub id: String,
    pub source: String,
    pub target: String,
    pub created_at: String,
    /// Branch the backup was taken on (restoration target).
    pub branch: String,
    /// Whether the file was restored already.
    pub restored: bool,
    pub files: Vec<BackupFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    pub path: String,
    pub oid: String,
    pub mode: String,
    pub size: u64,
}

/// Restore summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreReport {
    pub backup_id: String,
    pub branch: String,
    pub restored: Vec<String>,
    pub skipped: Vec<String>,
    pub dry_run: bool,
}

pub struct BranchSafety;

impl BranchSafety {
    /// Validate that `path` is a safe repository-relative path and resolve it
    /// inside `root`, rejecting symlink escapes.
    pub(crate) fn resolve_in_repo(root: &Path, path: &str) -> Result<PathBuf, GitError> {
        if !is_safe_repo_path(path) {
            return Err(GitError::InvalidArgument(format!(
                "unsafe path outside repository: {path:?}"
            )));
        }
        let root_canon = std::fs::canonicalize(root)?;
        let mut current = root_canon.clone();
        for comp in Path::new(path).components() {
            match comp {
                Component::Normal(part) => {
                    current.push(part);
                    if let Ok(meta) = std::fs::symlink_metadata(&current) {
                        if meta.file_type().is_symlink() {
                            // A symlink inside the repository must not lead
                            // outside it.
                            let target = std::fs::canonicalize(&current).map_err(|_| {
                                GitError::InvalidArgument(format!(
                                    "symlink {path:?} does not resolve inside the repository"
                                ))
                            })?;
                            if !target.starts_with(&root_canon) {
                                return Err(GitError::OutsideWorkspace(path.to_string()));
                            }
                            current = target;
                        }
                    }
                }
                _ => {
                    return Err(GitError::InvalidArgument(format!(
                        "unsafe path outside repository: {path:?}"
                    )));
                }
            }
        }
        if !current.starts_with(&root_canon) {
            return Err(GitError::OutsideWorkspace(path.to_string()));
        }
        Ok(current)
    }

    /// Check whether `root/path` is a symlink pointing outside `root`.
    pub(crate) fn is_escaping_symlink(root: &Path, path: &str) -> bool {
        let root_canon = match std::fs::canonicalize(root) {
            Ok(p) => p,
            Err(_) => return false,
        };
        let full = root_canon.join(path);
        match std::fs::symlink_metadata(&full) {
            Ok(meta) if meta.file_type().is_symlink() => match std::fs::canonicalize(&full) {
                Ok(t) => !t.starts_with(&root_canon),
                Err(_) => true,
            },
            _ => false,
        }
    }

    /// Working tree state for the repository at `toplevel`.
    pub(crate) fn dirty_state(backend: &Backend, toplevel: &Path) -> Result<DirtyState, GitError> {
        match backend {
            Backend::Libgit2(repo) => {
                let mut opts = git2::StatusOptions::new();
                opts.include_untracked(true)
                    .recurse_untracked_dirs(true)
                    .include_ignored(false);
                let statuses = repo.statuses(Some(&mut opts))?;
                let mut state = DirtyState::default();
                for entry in statuses.iter() {
                    let Ok(path) = entry.path().map(|s| s.replace('\\', "/")) else {
                        continue;
                    };
                    let s = entry.status();
                    if s.is_conflicted() {
                        state.conflicts.push(path);
                    } else if s.intersects(
                        git2::Status::INDEX_NEW
                            | git2::Status::INDEX_MODIFIED
                            | git2::Status::INDEX_DELETED
                            | git2::Status::INDEX_RENAMED
                            | git2::Status::INDEX_TYPECHANGE,
                    ) {
                        state.staged.push(path);
                    } else if s.intersects(
                        git2::Status::WT_NEW
                            | git2::Status::WT_MODIFIED
                            | git2::Status::WT_DELETED
                            | git2::Status::WT_RENAMED
                            | git2::Status::WT_TYPECHANGE,
                    ) {
                        if s.contains(git2::Status::WT_NEW) {
                            state.untracked.push(path);
                        } else {
                            state.unstaged.push(path);
                        }
                    }
                }
                state.staged.sort();
                state.unstaged.sort();
                state.untracked.sort();
                state.conflicts.sort();
                Ok(state)
            }
            Backend::Cli { toplevel: _ } => {
                let out = run_git(
                    toplevel,
                    &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
                )?;
                let mut state = DirtyState::default();
                let mut records = out.split(|b| *b == 0).peekable();
                while let Some(record) = records.next() {
                    if record.len() < 3 {
                        continue;
                    }
                    let x = record[0];
                    let y = record[1];
                    let path = String::from_utf8_lossy(&record[3..]).replace('\\', "/");
                    // Renames/copies carry the original path as the next
                    // NUL-separated record.
                    if x == b'R' || x == b'C' || y == b'R' || y == b'C' {
                        let _ = records.next();
                    }
                    if x == b'U'
                        || y == b'U'
                        || (x == b'A' && y == b'A')
                        || (x == b'D' && y == b'D')
                    {
                        state.conflicts.push(path);
                        continue;
                    }
                    if x != b' ' && x != b'?' {
                        state.staged.push(path.clone());
                    }
                    if y == b'?' {
                        state.untracked.push(path);
                    } else if y != b' ' {
                        state.unstaged.push(path);
                    }
                }
                state.staged.sort();
                state.unstaged.sort();
                state.untracked.sort();
                state.conflicts.sort();
                Ok(state)
            }
        }
    }

    /// Backups directory inside the repository's git common dir.
    pub(crate) fn backup_root(backend: &Backend, toplevel: &Path) -> Result<PathBuf, GitError> {
        let gitdir = match backend {
            Backend::Libgit2(repo) => repo.commondir().to_path_buf(),
            Backend::Cli { .. } => {
                let out = run_git(toplevel, &["rev-parse", "--git-common-dir"])?;
                let s = String::from_utf8_lossy(&out).trim().to_string();
                let p = PathBuf::from(&s);
                if p.is_absolute() {
                    p
                } else {
                    toplevel.join(p)
                }
            }
        };
        Ok(gitdir.join(BACKUP_DIR_NAME))
    }

    /// Create a backup record for the given files of the target branch.
    pub(crate) fn create_backup(
        backend: &Backend,
        toplevel: &Path,
        source: &str,
        target: &str,
        branch: &str,
        files: Vec<BackupFile>,
    ) -> Result<BackupRecord, GitError> {
        let dir = Self::backup_root(backend, toplevel)?;
        std::fs::create_dir_all(&dir)?;
        let now = Utc::now();
        let id = format!("{}-{}", now.format("%Y%m%dT%H%M%SZ"), std::process::id());
        let record = BackupRecord {
            id: id.clone(),
            source: source.to_string(),
            target: target.to_string(),
            created_at: now.to_rfc3339(),
            branch: branch.to_string(),
            restored: false,
            files,
        };
        let path = dir.join(format!("{id}.json"));
        std::fs::write(&path, serde_json::to_vec_pretty(&record)?)?;
        Ok(record)
    }

    /// Load a backup record by id.
    pub(crate) fn load_backup(
        backend: &Backend,
        toplevel: &Path,
        id: &str,
    ) -> Result<BackupRecord, GitError> {
        if !is_safe_backup_id(id) {
            return Err(GitError::InvalidArgument(format!(
                "invalid backup id: {id:?}"
            )));
        }
        let path = Self::backup_root(backend, toplevel)?.join(format!("{id}.json"));
        let bytes = std::fs::read(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GitError::NotFound(format!("backup not found: {id}"))
            } else {
                GitError::Io(e)
            }
        })?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// List backup records newest-first.
    pub(crate) fn list_backups(
        backend: &Backend,
        toplevel: &Path,
    ) -> Result<Vec<BackupRecord>, GitError> {
        let dir = Self::backup_root(backend, toplevel)?;
        let mut records = Vec::new();
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(records),
            Err(e) => return Err(GitError::Io(e)),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(rec) = serde_json::from_slice::<BackupRecord>(&bytes) {
                    records.push(rec);
                }
            }
        }
        records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(records)
    }

    /// Mark a backup as restored.
    pub(crate) fn mark_restored(
        backend: &Backend,
        toplevel: &Path,
        record: &BackupRecord,
    ) -> Result<(), GitError> {
        let path = Self::backup_root(backend, toplevel)?.join(format!("{}.json", record.id));
        std::fs::write(&path, serde_json::to_vec_pretty(record)?)?;
        Ok(())
    }
}

fn is_safe_backup_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}
