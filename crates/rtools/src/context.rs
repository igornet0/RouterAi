use std::path::{Path, PathBuf};

use crate::registry::{Permissions, ToolError};
pub use routerai_security::{CancelSignal, ProgressReporter};

#[derive(Clone)]
pub struct ToolContext {
    workspace: PathBuf,
    /// `None` = trusted (backward compatible). `Some` = explicit permissions
    /// that `ToolRegistry::execute` will enforce against `AgentTool::required_permissions`.
    permissions: Option<Permissions>,
    /// Cooperative cancellation signal for long-running tools.
    cancel: Option<CancelSignal>,
    /// Optional progress reporter.
    progress: Option<ProgressReporter>,
}

impl ToolContext {
    /// Trusted context: no permission gate.
    pub fn new(path: impl AsRef<Path>) -> Result<Self, ToolError> {
        let workspace =
            std::fs::canonicalize(path).map_err(|e| ToolError::Execution(e.to_string()))?;

        if !workspace.is_dir() {
            return Err(ToolError::InvalidArguments(
                "Workspace must be a directory".into(),
            ));
        }

        // Adopt the run cancellation signal bound for the current task (if
        // any) so tools can observe cancellation without threading it through
        // every call site. An explicit `with_cancel` overrides this.
        let cancel = crate::terminal::current_bound_cancel();
        Ok(Self {
            workspace,
            permissions: None,
            cancel,
            progress: None,
        })
    }

    /// Explicit-permissions context: `ToolRegistry::execute` will deny tools
    /// whose `required_permissions()` are not covered by `permissions`.
    pub fn new_with_permissions(
        path: impl AsRef<Path>,
        permissions: Permissions,
    ) -> Result<Self, ToolError> {
        let mut ctx = Self::new(path)?;
        ctx.permissions = Some(permissions);
        Ok(ctx)
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub fn permissions(&self) -> Option<&Permissions> {
        self.permissions.as_ref()
    }

    /// Attach a cancellation signal.
    pub fn with_cancel(mut self, cancel: CancelSignal) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Cancellation signal, when attached.
    pub fn cancel(&self) -> Option<&CancelSignal> {
        self.cancel.as_ref()
    }

    /// True once the attached cancellation signal is cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .map(|c| c.is_cancelled())
            .unwrap_or(false)
    }

    /// Attach a progress reporter.
    pub fn with_progress(mut self, progress: ProgressReporter) -> Self {
        self.progress = Some(progress);
        self
    }

    /// Progress reporter, when attached.
    pub fn progress(&self) -> Option<&ProgressReporter> {
        self.progress.as_ref()
    }
}
