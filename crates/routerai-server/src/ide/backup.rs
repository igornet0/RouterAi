//! SQLite backup, compaction and retention for the IDE backend (Phase 5).
//!
//! Every `backup_interval()` the server writes a consistent online copy of
//! `routerai.db` into `backup_dir` using `VACUUM INTO`, verifies the copy, and
//! then prunes older backups down to `backup_retention`. After a successful
//! backup it checkpoints the WAL (`PRAGMA wal_checkpoint(TRUNCATE)`) and runs
//! `VACUUM` when the database file has meaningful free space, so the live
//! database stays compact without blocking startup or requests for long.
//!
//! The first pass is delayed by one interval (unlike event cleanup, which
//! runs immediately): a backup of a freshly started server is rarely useful
//! and the first tick would compete with startup recovery.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use routerai::ide::IdeConfig;
use routerai::store::{BackupInfo, SqliteStore};
use routerai::RouterRuntime;
use tokio::sync::watch;

/// Prefix of automatic backup files (`routerai-<unix millis>.db`).
pub const BACKUP_FILE_PREFIX: &str = "routerai-";
/// Suffix of automatic backup files.
pub const BACKUP_FILE_SUFFIX: &str = ".db";

/// Outcome of one backup/compaction pass.
#[derive(Debug, Clone, Default)]
pub struct BackupReport {
    /// Information about the new backup, when it was written.
    pub backup: Option<BackupInfo>,
    /// Number of old backups deleted by retention.
    pub pruned: usize,
    /// Whether the WAL was checkpointed.
    pub checkpointed: bool,
    /// Whether `VACUUM` was executed.
    pub vacuumed: bool,
    /// Error text when a step failed (the task keeps running).
    pub error: Option<String>,
}

/// File name for the backup written at `now`: `routerai-<unix millis>.db`.
#[cfg(test)]
pub fn backup_file_name(now: chrono::DateTime<Utc>) -> String {
    format!(
        "{BACKUP_FILE_PREFIX}{}{BACKUP_FILE_SUFFIX}",
        now.timestamp_millis()
    )
}

/// Is `name` one of our automatic backup files?
fn is_backup_file(name: &str) -> bool {
    name.starts_with(BACKUP_FILE_PREFIX) && name.ends_with(BACKUP_FILE_SUFFIX)
}

/// List automatic backups in `dir`, newest first (by file name, which embeds
/// the millisecond timestamp).
pub async fn list_backups(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = Vec::new();
    let mut rd = match tokio::fs::read_dir(dir).await {
        Ok(rd) => rd,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(entries),
        Err(err) => return Err(err),
    };
    while let Some(entry) = rd.next_entry().await? {
        let name = entry.file_name().to_string_lossy().to_string();
        if is_backup_file(&name) {
            entries.push(entry.path());
        }
    }
    entries.sort();
    entries.reverse();
    Ok(entries)
}

/// Delete backups beyond `retention` (newest kept). Returns the number removed.
///
/// Only files matching `routerai-*.db` are considered, so unrelated files in
/// the backup directory are never touched.
pub async fn prune_backups(dir: &Path, retention: usize) -> std::io::Result<usize> {
    let backups = list_backups(dir).await?;
    let keep = retention.max(1);
    let mut removed = 0;
    for path in backups.into_iter().skip(keep) {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => removed += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "cannot remove old backup");
            }
        }
    }
    Ok(removed)
}

/// Run one backup + compaction pass.
///
/// Steps:
/// 1. `VACUUM INTO <backup_dir>/routerai-<millis>.db` (if the target already
///    exists, e.g. two passes in the same millisecond, a `-1`, `-2` suffix is
///    appended).
/// 2. Prune old backups beyond `config.backup_retention()`.
/// 3. `PRAGMA wal_checkpoint(TRUNCATE)`.
/// 4. `VACUUM` when at least 20% of the pages are free.
///
/// Any error is reported in [`BackupReport::error`] and logged; the periodic
/// task keeps running and shutdown is never blocked.
pub async fn run_backup(runtime: &RouterRuntime, config: &IdeConfig) -> BackupReport {
    let mut report = BackupReport::default();
    let Some(backup_dir) = backup_dir_for(config) else {
        return report;
    };
    // `RouterRuntime::store()` yields `&Arc<dyn Store>`; go through the
    // `as_any` hook (overridden by `SqliteStore`) rather than a raw
    // unsizing cast.
    let store: &dyn std::any::Any = (*runtime.store()).as_any();
    let Some(sqlite) = store.downcast_ref::<SqliteStore>() else {
        return report;
    };
    if let Err(err) = tokio::fs::create_dir_all(&backup_dir).await {
        let message = format!("cannot create backup dir {}: {err}", backup_dir.display());
        tracing::warn!(error = %message, "SQLite backup skipped");
        report.error = Some(message);
        return report;
    }

    // 1. Consistent online backup.
    // Zero-padded to 13 digits so lexical and chronological order coincide
    // (important for retention pruning and `list_backups`).
    let stamp = Utc::now().timestamp_millis().max(0) as u64;
    let mut dest = backup_dir.join(format!(
        "{BACKUP_FILE_PREFIX}{stamp:013}{BACKUP_FILE_SUFFIX}"
    ));
    let mut suffix = 1u32;
    while dest.exists() && suffix < 1000 {
        dest = backup_dir.join(format!(
            "{BACKUP_FILE_PREFIX}{stamp:013}-{suffix:03}{BACKUP_FILE_SUFFIX}"
        ));
        suffix += 1;
    }
    match sqlite.backup_to(&dest).await {
        Ok(info) => {
            tracing::info!(
                path = %info.path.display(),
                size_bytes = info.size_bytes,
                schema_version = info.schema_version,
                "SQLite backup written"
            );
            report.backup = Some(info);
        }
        Err(err) => {
            tracing::warn!(error = %err, "SQLite backup failed");
            report.error = Some(err.to_string());
        }
    }

    // 2. Retention.
    match prune_backups(&backup_dir, config.backup_retention()).await {
        Ok(pruned) => report.pruned = pruned,
        Err(err) => tracing::warn!(error = %err, "backup retention cleanup failed"),
    }

    // 3. WAL checkpoint.
    match sqlite.checkpoint().await {
        Ok(()) => report.checkpointed = true,
        Err(err) => {
            tracing::warn!(error = %err, "SQLite WAL checkpoint failed");
            if report.error.is_none() {
                report.error = Some(err.to_string());
            }
        }
    }

    // 4. VACUUM when fragmentation is significant (free pages >= 20%).
    match sqlite.page_stats().await {
        Ok((free, total)) if total > 0 && free * 5 >= total => match sqlite.vacuum().await {
            Ok(()) => report.vacuumed = true,
            Err(err) => tracing::warn!(error = %err, "SQLite VACUUM failed"),
        },
        Ok(_) => {}
        Err(err) => tracing::warn!(error = %err, "SQLite page statistics unavailable"),
    }
    report
}

/// Resolve the configured backup directory, or `None` when backups are
/// disabled.
pub fn backup_dir_for(config: &IdeConfig) -> Option<PathBuf> {
    if !config.backup_enabled {
        return None;
    }
    config
        .backup_dir
        .clone()
        .or_else(|| Some(config.data_dir.join("backups")))
}

/// Spawn the periodic backup/compaction task.
///
/// The first pass runs after one `backup_interval()`, missed ticks are
/// skipped, and the task exits when `shutdown` becomes `true` or its sender is
/// dropped. Disabled configuration (`backup_enabled == false` or
/// `backup_dir == None`) exits immediately.
pub fn spawn_backup(
    runtime: Arc<RouterRuntime>,
    config: Arc<IdeConfig>,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if *shutdown.borrow() || backup_dir_for(&config).is_none() {
            return;
        }
        let mut ticker = tokio::time::interval(config.backup_interval());
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The interval's first tick fires immediately; consume it so the
        // first real backup happens after a full interval.
        ticker.tick().await;
        loop {
            tokio::select! {
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    let _ = run_backup(&runtime, &config).await;
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_file_names_sort_chronologically() {
        let a = Utc::now();
        let b = a + chrono::Duration::seconds(5);
        let na = backup_file_name(a);
        let nb = backup_file_name(b);
        assert!(na.starts_with("routerai-") && na.ends_with(".db"));
        assert!(na < nb);
        assert!(is_backup_file(&na));
        assert!(!is_backup_file("notes.db"));
        assert!(!is_backup_file("routerai.db"));
    }
}
