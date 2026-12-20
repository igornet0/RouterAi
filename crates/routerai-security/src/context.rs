//! Contextual execution types shared by tool hosts and tool implementations.
//!
//! [`ToolCallContext`] is the per-call context handed to every tool: the
//! canonical workspace root, the session and run the call belongs to, a
//! cooperative [`CancelSignal`] and a [`ProgressReporter`].

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::watch;

/// Cooperative cancellation signal for a running tool call.
///
/// Cloning is cheap (shared `watch` channel). Once cancelled the signal stays
/// cancelled; [`CancelSignal::cancelled`] resolves immediately for latecomers.
#[derive(Clone, Debug)]
pub struct CancelSignal {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for CancelSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelSignal {
    /// A fresh, uncancelled signal.
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        Self { tx: Arc::new(tx) }
    }

    /// Cancel the signal (idempotent).
    ///
    /// Uses `send_replace` so the cancelled state is stored even when no
    /// receivers are currently subscribed (`send` returns `Err` in that case
    /// and would silently drop the signal).
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }

    /// True once [`Self::cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }

    /// Resolves when the signal is cancelled. Returns immediately if already
    /// cancelled. Safe to call repeatedly and from concurrent tasks.
    pub async fn cancelled(&self) {
        if *self.tx.borrow() {
            return;
        }
        let mut rx = self.tx.subscribe();
        loop {
            if *rx.borrow_and_update() {
                return;
            }
            if rx.changed().await.is_err() {
                // Sender dropped without cancelling: never resolves as cancelled.
                std::future::pending::<()>().await;
            }
        }
    }
}

/// Boxed progress callback invoked by long-running tools.
type ProgressCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// Progress callback used by long-running tools.
#[derive(Clone, Default)]
pub struct ProgressReporter {
    callback: Option<ProgressCallback>,
}

impl fmt::Debug for ProgressReporter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProgressReporter")
            .field("enabled", &self.callback.is_some())
            .finish()
    }
}

impl ProgressReporter {
    /// A reporter that discards every message.
    pub fn none() -> Self {
        Self { callback: None }
    }

    /// A reporter backed by a callback.
    pub fn new(callback: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            callback: Some(Arc::new(callback)),
        }
    }

    /// Report a human-readable progress message.
    pub fn report(&self, message: &str) {
        if let Some(callback) = &self.callback {
            callback(message);
        }
    }

    /// True when a callback is attached.
    pub fn is_enabled(&self) -> bool {
        self.callback.is_some()
    }
}

/// Per-call context handed to tool handlers.
#[derive(Clone, Debug, Default)]
pub struct ToolCallContext {
    /// Canonical workspace root the call is scoped to, when known.
    pub workspace: Option<PathBuf>,
    /// Owning session id, when known.
    pub session_id: Option<String>,
    /// Owning run id, when known.
    pub run_id: Option<String>,
    /// Cooperative cancellation signal.
    pub cancel: CancelSignal,
    /// Progress reporter.
    pub progress: ProgressReporter,
}

impl ToolCallContext {
    /// Context with only a workspace root.
    pub fn new(workspace: impl Into<PathBuf>) -> Self {
        Self {
            workspace: Some(workspace.into()),
            ..Self::default()
        }
    }

    /// Empty context (no workspace, no ids).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Set the workspace root.
    pub fn with_workspace(mut self, workspace: impl Into<PathBuf>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    /// Set the session id.
    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Set the run id.
    pub fn with_run_id(mut self, run_id: impl Into<String>) -> Self {
        self.run_id = Some(run_id.into());
        self
    }

    /// Set the cancellation signal.
    pub fn with_cancel(mut self, cancel: CancelSignal) -> Self {
        self.cancel = cancel;
        self
    }

    /// Set the progress reporter.
    pub fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.progress = progress;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancel_signal_wakes_waiters_and_latecomers() {
        let signal = CancelSignal::new();
        assert!(!signal.is_cancelled());
        let waiter = signal.clone();
        let handle = tokio::spawn(async move { waiter.cancelled().await });
        tokio::task::yield_now().await;
        signal.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(1), handle)
            .await
            .expect("waiter should resolve")
            .unwrap();
        assert!(signal.is_cancelled());
        // Latecomer resolves immediately.
        tokio::time::timeout(std::time::Duration::from_millis(50), signal.cancelled())
            .await
            .expect("latecomer should resolve");
    }

    #[test]
    fn progress_reporter_reports_to_callback() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let reporter = ProgressReporter::new(move |msg| {
            sink.lock().unwrap().push(msg.to_string());
        });
        reporter.report("step 1");
        reporter.report("step 2");
        assert_eq!(*seen.lock().unwrap(), vec!["step 1", "step 2"]);
        assert!(!ProgressReporter::none().is_enabled());
        ProgressReporter::none().report("ignored");
    }

    #[test]
    fn context_builder() {
        let ctx = ToolCallContext::new("/tmp/ws")
            .with_session_id("ses_1")
            .with_run_id("run_1");
        assert_eq!(
            ctx.workspace.as_deref(),
            Some(std::path::Path::new("/tmp/ws"))
        );
        assert_eq!(ctx.session_id.as_deref(), Some("ses_1"));
        assert_eq!(ctx.run_id.as_deref(), Some("run_1"));
        assert!(!ctx.cancel.is_cancelled());
    }
}
