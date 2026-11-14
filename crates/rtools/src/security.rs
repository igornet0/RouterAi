use std::path::{Path, PathBuf};

use crate::{
    context::ToolContext,
    registry::ToolError,
};

pub struct WorkspaceSecurity;

impl WorkspaceSecurity {
    pub fn resolve_existing(
        context: &ToolContext,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolError> {
        let path = path.as_ref();

        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            context.workspace().join(path)
        };

        let canonical = std::fs::canonicalize(&candidate)
            .map_err(|e| ToolError::Execution(e.to_string()))?;

        if !canonical.starts_with(context.workspace()) {
            return Err(ToolError::PermissionDenied(
                "Path is outside workspace".into()
            ));
        }

        Ok(canonical)
    }

    pub fn resolve_new(
        context: &ToolContext,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolError> {
        let path = path.as_ref();

        if path.is_absolute() {
            return Err(ToolError::PermissionDenied(
                "Absolute paths are not allowed".into()
            ));
        }

        let candidate = context.workspace().join(path);

        let parent = candidate.parent()
            .ok_or_else(|| ToolError::InvalidArguments(
                "Invalid destination path".into()
            ))?;

        let canonical_parent = std::fs::canonicalize(parent)
            .map_err(|e| ToolError::Execution(e.to_string()))?;

        if !canonical_parent.starts_with(context.workspace()) {
            return Err(ToolError::PermissionDenied(
                "Destination is outside workspace".into()
            ));
        }

        Ok(canonical_parent.join(
            candidate.file_name()
                .ok_or_else(|| ToolError::InvalidArguments(
                    "Invalid filename".into()
                ))?
        ))
    }
}