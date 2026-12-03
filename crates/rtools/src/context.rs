use std::path::{Path, PathBuf};

use crate::registry::{Permissions, ToolError};

#[derive(Clone)]
pub struct ToolContext {
    workspace: PathBuf,
    /// `None` = trusted (backward compatible). `Some` = explicit permissions
    /// that `ToolRegistry::execute` will enforce against `AgentTool::required_permissions`.
    permissions: Option<Permissions>,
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

        Ok(Self {
            workspace,
            permissions: None,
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
}
