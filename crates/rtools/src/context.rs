use std::path::{Path, PathBuf};

use crate::registry::ToolError;

#[derive(Clone)]
pub struct ToolContext {
    workspace: PathBuf,
}

impl ToolContext {
    pub fn new(path: impl AsRef<Path>) -> Result<Self, ToolError> {
        let workspace = std::fs::canonicalize(path)
            .map_err(|e| ToolError::Execution(e.to_string()))?;

        if !workspace.is_dir() {
            return Err(ToolError::InvalidArguments(
                "Workspace must be a directory".into()
            ));
        }

        Ok(Self { workspace })
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }
}