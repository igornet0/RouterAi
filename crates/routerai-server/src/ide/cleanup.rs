//! Retention cleanup for persisted IDE events (Phase 2).
//!
//! Every event is kept for `event_retention_days`. Ephemeral events
//! (`message.delta`, `tool_call.updated`, `plan.updated`) belonging to a
//! terminal run may be pruned earlier once older than
//! `ephemeral_event_grace_secs`; unknown/critical types are always kept until
//! the retention window elapses.

use std::sync::Arc;

use chrono::Utc;
use routerai::ide::IdeConfig;
use routerai::RouterRuntime;
use tokio::sync::watch;

/// Run one cleanup pass and return the number of pruned events.
///
/// Errors are logged and reported as `0` so a failing pass never stops the
/// periodic task or fails shutdown.
pub async fn run_cleanup(runtime: &RouterRuntime, config: &IdeConfig) -> u64 {
    let now = Utc::now();
    let older_than = now - config.event_retention();
    let ephemeral_older_than = now - config.ephemeral_grace();
    match runtime
        .store()
        .prune_ide_events(older_than, ephemeral_older_than)
        .await
    {
        Ok(pruned) => {
            if pruned > 0 {
                tracing::info!(pruned, "pruned old IDE events");
            }
            pruned
        }
        Err(err) => {
            tracing::warn!(error = %err, "IDE event retention cleanup failed");
            0
        }
    }
}

/// Spawn the periodic cleanup task.
///
/// The first pass runs immediately (the interval's first tick is immediate),
/// subsequent passes run every `cleanup_interval()`, missed ticks are skipped,
/// and the task exits when `shutdown` becomes `true` or its sender is dropped.
pub fn spawn_cleanup(
    runtime: Arc<RouterRuntime>,
    config: Arc<IdeConfig>,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if *shutdown.borrow() {
            return;
        }
        let mut ticker = tokio::time::interval(config.cleanup_interval());
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    run_cleanup(&runtime, &config).await;
                }
            }
        }
    })
}
