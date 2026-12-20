//! `BranchSynchronizer` — applies a synchronization plan to the target branch
//! and provides rollback from backups.
//!
//! Mutations are Git-aware and confined to the repository:
//!  * removed files are deleted from the working tree and the index;
//!  * added/modified files are materialized from the source tree into the
//!    working tree (if the target branch is checked out) or into the target's
//!    tree (if it is not), and staged in the index;
//!  * the target's `.rtools/branch.toml` is never modified or removed;
//!  * a backup record is written before any file is touched;
//!  * a failed apply restores the backup automatically.
//!
//! Synchronization never creates a commit and never talks to the network.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::error::GitError;

use super::comparison::{PlannedOperation, SyncPlan};
use super::config::BRANCH_CONFIG_PATH;
use super::manifest::read_blob;
use super::safety::{BackupFile, BackupRecord, BranchSafety, DirtyState};

/// Outcome of applying a plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncResult {
    pub source: String,
    pub target: String,
    pub applied: bool,
    pub target_checked_out: bool,
    /// Whether the index/tree of a non-checked-out target branch was updated.
    pub updated_tree: bool,
    pub added: Vec<String>,
    pub modified: Vec<String>,
    pub removed: Vec<String>,
    pub skipped: Vec<String>,
    pub backup_id: Option<String>,
    pub backup_path: Option<String>,
    pub warnings: Vec<String>,
}

/// Options that influence how a plan is applied.
#[derive(Debug, Clone, Default)]
pub struct ApplyOptions {
    /// Force apply even if the working tree is dirty (never overwrites
    /// user-modified files; conflicting files are skipped and reported).
    pub force: bool,
}

pub struct BranchSynchronizer;

impl BranchSynchronizer {
    /// Check whether a plan can be applied without `--force`.
    pub(crate) fn safety_check(
        plan: &SyncPlan,
        dirty: &DirtyState,
        force: bool,
    ) -> Result<(), GitError> {
        if !plan.conflicts.is_empty() {
            let first = &plan.conflicts[0];
            return Err(GitError::InvalidArgument(format!(
                "policy conflict: {}",
                first.message
            )));
        }
        let _ = force;
        if !dirty.conflicts.is_empty() {
            return Err(GitError::InvalidArgument(format!(
                "working tree has unresolved merge conflicts: {}",
                dirty.conflicts.join(", ")
            )));
        }
        if !force && !dirty.is_clean() {
            let mut parts = Vec::new();
            if !dirty.staged.is_empty() {
                parts.push(format!("{} staged", dirty.staged.len()));
            }
            if !dirty.unstaged.is_empty() {
                parts.push(format!("{} unstaged", dirty.unstaged.len()));
            }
            if !dirty.untracked.is_empty() {
                parts.push(format!("{} untracked", dirty.untracked.len()));
            }
            return Err(GitError::InvalidArgument(format!(
                "working tree is not clean ({}); commit/stash changes or re-run with --force",
                parts.join(", ")
            )));
        }
        Ok(())
    }

    /// Apply `plan` to the target branch.
    pub(crate) fn apply(
        backend: &Backend,
        toplevel: &Path,
        plan: &SyncPlan,
        options: &ApplyOptions,
    ) -> Result<SyncResult, GitError> {
        // Serialize mutating operations on the same repository: two concurrent
        // `sync --apply` runs would otherwise interleave working-tree writes
        // and `git add`, failing on the index lock or leaving a mixed stage.
        let _guard = repo_lock(toplevel)?;
        let dirty = BranchSafety::dirty_state(backend, toplevel)?;
        Self::safety_check(plan, &dirty, options.force)?;

        let (head, target_checked_out) = match backend {
            Backend::Libgit2(repo) => {
                let head = repo
                    .head()
                    .ok()
                    .filter(|h| h.is_branch())
                    .and_then(|h| h.shorthand().ok().map(|s| s.to_string()));
                let checked = head.as_deref() == Some(plan.target.as_str());
                (head, checked)
            }
            Backend::Cli { .. } => {
                let out = crate::git::cli_backend::run_git(
                    toplevel,
                    &["symbolic-ref", "--short", "HEAD"],
                )
                .unwrap_or_default();
                let s = String::from_utf8_lossy(&out).trim().to_string();
                let head = if s.is_empty() { None } else { Some(s) };
                let checked = head.as_deref() == Some(plan.target.as_str());
                (head, checked)
            }
        };

        if !target_checked_out {
            // A non-checked-out target cannot be materialized in the working
            // tree without touching the checked-out branch. Refuse rather than
            // silently modifying the wrong branch.
            return Err(GitError::InvalidArgument(format!(
                "target branch {} is not checked out (current branch: {}); check it out before applying",
                plan.target,
                head.as_deref().unwrap_or("detached HEAD")
            )));
        }

        // Never let the target policy file be removed or replaced by sync.
        let mut removals: Vec<&PlannedOperation> = plan
            .removals
            .iter()
            .filter(|r| r.path != BRANCH_CONFIG_PATH)
            .collect();
        removals.sort_by(|a, b| a.path.cmp(&b.path));

        let mut writes: Vec<&PlannedOperation> = plan
            .additions
            .iter()
            .chain(plan.modifications.iter())
            .filter(|w| w.path != BRANCH_CONFIG_PATH)
            .collect();
        writes.sort_by(|a, b| a.path.cmp(&b.path));

        // With `--force`, synchronize only the files that are safe to touch:
        // any planned path that the user has modified (staged or unstaged) or
        // that is untracked (and would therefore be overwritten) is skipped
        // and reported. Without `--force` the working tree is clean here, so
        // nothing is skipped.
        let mut skipped: Vec<String> = Vec::new();
        if options.force && !dirty.is_clean() {
            let dirty_paths: std::collections::BTreeSet<&str> = dirty
                .staged
                .iter()
                .chain(dirty.unstaged.iter())
                .chain(dirty.untracked.iter())
                .map(String::as_str)
                .collect();
            let is_dirty = |path: &str| dirty_paths.contains(path);
            for op in &plan.removals {
                if op.path != BRANCH_CONFIG_PATH && is_dirty(&op.path) {
                    skipped.push(op.path.clone());
                }
            }
            removals.retain(|op| !is_dirty(&op.path));
            let mut kept_writes = Vec::with_capacity(writes.len());
            for op in writes {
                if is_dirty(&op.path) {
                    skipped.push(op.path.clone());
                } else {
                    kept_writes.push(op);
                }
            }
            writes = kept_writes;
            skipped.sort();
            skipped.dedup();
        }

        // Pre-read all source blobs before mutating anything, so a missing
        // object cannot leave the tree half-updated.
        let mut blobs: BTreeMap<&str, (Vec<u8>, String)> = BTreeMap::new();
        for op in &writes {
            let blob = read_blob(backend, &plan.source, &op.path)?.ok_or_else(|| {
                GitError::InvalidArgument(format!(
                    "source blob missing during apply: {}:{}",
                    plan.source, op.path
                ))
            })?;
            blobs.insert(op.path.as_str(), (blob.bytes, blob.mode));
        }

        // Pre-validate every path that will be removed.
        for op in &removals {
            let abs = BranchSafety::resolve_in_repo(toplevel, &op.path)?;
            if BranchSafety::is_escaping_symlink(toplevel, &op.path) {
                return Err(GitError::OutsideWorkspace(op.path.clone()));
            }
            let _ = abs;
        }

        // Backup: store blob oids of everything that will be removed (and of
        // files that will be overwritten) in a record under the git dir.
        let mut backup_files: Vec<BackupFile> = removals
            .iter()
            .map(|op| BackupFile {
                path: op.path.clone(),
                oid: String::new(),
                mode: op.mode.clone().unwrap_or_else(|| "100644".into()),
                size: op.size.unwrap_or(0),
            })
            .collect();
        for op in &writes {
            if op.action == "modify" {
                backup_files.push(BackupFile {
                    path: op.path.clone(),
                    oid: String::new(),
                    mode: op.mode.clone().unwrap_or_else(|| "100644".into()),
                    size: op.size.unwrap_or(0),
                });
            }
        }
        // Fill in the actual target blob oids for the backup record.
        if let Ok(target_manifest) = super::manifest::load_manifest(backend, &plan.target) {
            let map = target_manifest.file_map();
            for f in &mut backup_files {
                if let Some(tf) = map.get(&f.path) {
                    f.oid = tf.oid.clone();
                    f.mode = tf.mode.clone();
                    f.size = tf.size;
                }
            }
        }
        backup_files.sort_by(|a, b| a.path.cmp(&b.path));
        let backup = if backup_files.is_empty() {
            None
        } else {
            Some(BranchSafety::create_backup(
                backend,
                toplevel,
                &plan.source,
                &plan.target,
                &plan.target,
                backup_files,
            )?)
        };

        let mut result = SyncResult {
            source: plan.source.clone(),
            target: plan.target.clone(),
            applied: true,
            target_checked_out,
            updated_tree: false,
            added: Vec::new(),
            modified: Vec::new(),
            removed: Vec::new(),
            skipped: skipped.clone(),
            backup_id: backup.as_ref().map(|b| b.id.clone()),
            backup_path: None,
            warnings: skipped
                .iter()
                .map(|p| {
                    format!("skipped {p}: user-modified or untracked file left untouched (--force)")
                })
                .collect(),
        };

        let apply_result = (|| -> Result<(), GitError> {
            // 1. Removals: unlink + remove from the index.
            for op in &removals {
                let abs = BranchSafety::resolve_in_repo(toplevel, &op.path)?;
                match std::fs::remove_file(&abs) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(GitError::Io(e)),
                }
                remove_from_index(backend, toplevel, &op.path)?;
                result.removed.push(op.path.clone());
            }
            prune_empty_dirs(toplevel, &removals);

            // 2. Writes: materialize source content and stage it.
            for op in &writes {
                let (bytes, mode) = blobs.get(op.path.as_str()).ok_or_else(|| {
                    GitError::InvalidArgument(format!("missing blob for {}", op.path))
                })?;
                let abs = BranchSafety::resolve_in_repo(toplevel, &op.path)?;
                if let Some(parent) = abs.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                // Respect the executable bit, but never create device/special
                // files from git modes (only regular files and symlinks).
                if mode == "120000" {
                    let target = String::from_utf8_lossy(bytes);
                    if Path::new(target.as_ref()).is_absolute() || target.contains("..") {
                        return Err(GitError::InvalidArgument(format!(
                            "refusing symlink outside repository: {} -> {target}",
                            op.path
                        )));
                    }
                    let _ = std::fs::remove_file(&abs);
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(target.as_ref(), &abs)?;
                    #[cfg(not(unix))]
                    std::fs::write(&abs, bytes)?;
                } else {
                    std::fs::write(&abs, bytes)?;
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let perm = if mode == "100755" { 0o755 } else { 0o644 };
                        let _ =
                            std::fs::set_permissions(&abs, std::fs::Permissions::from_mode(perm));
                    }
                }
                add_to_index(backend, toplevel, &op.path, mode)?;
                if op.action == "add" {
                    result.added.push(op.path.clone());
                } else {
                    result.modified.push(op.path.clone());
                }
            }
            Ok(())
        })();

        if let Err(e) = apply_result {
            // Automatic rollback from the backup record.
            if let Some(rec) = &backup {
                let _ = restore_from_record(backend, toplevel, rec, &mut Vec::new());
            }
            return Err(e);
        }

        if let Some(rec) = &backup {
            result.backup_path = BranchSafety::backup_root(backend, toplevel).ok().map(|d| {
                d.join(format!("{}.json", rec.id))
                    .to_string_lossy()
                    .into_owned()
            });
        }
        Ok(result)
    }

    /// Restore files from a backup record into the working tree and index.
    pub(crate) fn restore(
        backend: &Backend,
        toplevel: &Path,
        backup_id: &str,
        dry_run: bool,
    ) -> Result<super::safety::RestoreReport, GitError> {
        let mut record = BranchSafety::load_backup(backend, toplevel, backup_id)?;
        if record.restored && !dry_run {
            // Restoring twice is idempotent; just recompute what is missing.
        }
        let mut restored = Vec::new();
        let mut skipped = Vec::new();
        restore_from_record(backend, toplevel, &record, &mut restored)?;
        if !dry_run {
            record.restored = true;
            BranchSafety::mark_restored(backend, toplevel, &record)?;
        }
        let restored_set: std::collections::BTreeSet<String> = restored.iter().cloned().collect();
        for f in &record.files {
            if !restored_set.contains(&f.path) {
                skipped.push(f.path.clone());
            }
        }
        Ok(super::safety::RestoreReport {
            backup_id: backup_id.to_string(),
            branch: record.branch.clone(),
            restored,
            skipped,
            dry_run,
        })
    }
}

/// Restore every file of a backup record from its git blob oid.
fn restore_from_record(
    backend: &Backend,
    toplevel: &Path,
    record: &BackupRecord,
    restored: &mut Vec<String>,
) -> Result<(), GitError> {
    for f in &record.files {
        if f.oid.is_empty() {
            continue;
        }
        let bytes = read_blob_by_oid(backend, toplevel, &f.oid)?;
        let abs = BranchSafety::resolve_in_repo(toplevel, &f.path)?;
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&abs, &bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perm = if f.mode == "100755" { 0o755 } else { 0o644 };
            let _ = std::fs::set_permissions(&abs, std::fs::Permissions::from_mode(perm));
        }
        add_to_index(backend, toplevel, &f.path, &f.mode)?;
        restored.push(f.path.clone());
    }
    Ok(())
}

fn read_blob_by_oid(backend: &Backend, toplevel: &Path, oid: &str) -> Result<Vec<u8>, GitError> {
    match backend {
        Backend::Libgit2(repo) => {
            let oid = git2::Oid::from_str(oid)?;
            let blob = repo.find_blob(oid)?;
            Ok(blob.content().to_vec())
        }
        Backend::Cli { .. } => {
            crate::git::cli_backend::run_git(toplevel, &["cat-file", "blob", oid])
        }
    }
}

/// Process-wide fallback mutex, used only when the advisory lock file in
/// `.git` cannot be created (read-only `.git`, exotic filesystem).
static FALLBACK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Advisory repository lock stored in `.git/rtools-branch.lock` (empty file,
/// next to Git's own `index.lock`).
///
/// Cross-process contention uses atomic `create_new` on the `.lock` file —
/// exactly the mechanism Git itself uses for `index.lock`. The guard removes
/// the lock file on drop; a crash leaves a stale file that the next caller
/// steals after [`REPO_LOCK_STALE_AFTER`]. An in-process mutex serializes
/// callers as well, so two threads in one process (and the fallback path when
/// `.git` is not writable) never race.
const REPO_LOCK_STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(120);

type RepoGuard = std::sync::MutexGuard<'static, ()>;

struct RepoLock {
    path: Option<std::path::PathBuf>,
    _guard: RepoGuard,
}

fn repo_lock(toplevel: &Path) -> Result<RepoLock, GitError> {
    let guard = FALLBACK_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let git_dir = crate::git::cli_backend::run_git(toplevel, &["rev-parse", "--git-dir"])
        .ok()
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .map(|p| if p.is_absolute() { p } else { toplevel.join(p) })
        .unwrap_or_else(|| toplevel.join(".git"));
    let lock_path = git_dir.join("rtools-branch.lock");
    let deadline = std::time::Instant::now() + REPO_LOCK_STALE_AFTER;
    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(_file) => {
                return Ok(RepoLock {
                    path: Some(lock_path),
                    _guard: guard,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Steal a stale lock left by a crashed process.
                if let Ok(meta) = std::fs::metadata(&lock_path) {
                    if meta
                        .modified()
                        .ok()
                        .and_then(|m| m.elapsed().ok())
                        .is_some_and(|age| age > REPO_LOCK_STALE_AFTER)
                    {
                        let _ = std::fs::remove_file(&lock_path);
                        continue;
                    }
                }
                if std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(_) => break,
        }
    }
    // The git directory is not writable (read-only `.git` or similar): the
    // in-process mutex still serializes callers.
    Ok(RepoLock {
        path: None,
        _guard: guard,
    })
}

fn add_to_index(
    backend: &Backend,
    toplevel: &Path,
    path: &str,
    _mode: &str,
) -> Result<(), GitError> {
    match backend {
        Backend::Libgit2(repo) => {
            let mut index = repo.index()?;
            index.add_path(Path::new(path))?;
            index.write()?;
            Ok(())
        }
        Backend::Cli { .. } => {
            let _ = crate::git::cli_backend::run_git(toplevel, &["add", "--", path])?;
            Ok(())
        }
    }
}

fn remove_from_index(backend: &Backend, toplevel: &Path, path: &str) -> Result<(), GitError> {
    match backend {
        Backend::Libgit2(repo) => {
            let mut index = repo.index()?;
            index.remove_path(Path::new(path))?;
            index.write()?;
            Ok(())
        }
        Backend::Cli { .. } => {
            let _ = crate::git::cli_backend::run_git(
                toplevel,
                &["rm", "--cached", "--quiet", "--", path],
            );
            Ok(())
        }
    }
}

/// Remove directories that became empty after removals, stopping at the
/// repository root. Never follows symlinks.
fn prune_empty_dirs(toplevel: &Path, removals: &[&PlannedOperation]) {
    let Ok(root) = std::fs::canonicalize(toplevel) else {
        return;
    };
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for op in removals {
        let mut cur = std::path::Path::new(&op.path).parent();
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() {
                break;
            }
            dirs.push(dir.to_path_buf());
            cur = dir.parent();
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    dirs.dedup();
    for dir in dirs {
        let abs = root.join(&dir);
        let Ok(meta) = std::fs::symlink_metadata(&abs) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        if std::fs::read_dir(&abs)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false)
        {
            let _ = std::fs::remove_dir(&abs);
        }
    }
}

impl Drop for RepoLock {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}
