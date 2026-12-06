use std::path::{Path, PathBuf};

use crate::{context::ToolContext, registry::ToolError};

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
            .map_err(|e| explain_io_error(&e, path, &candidate, context.workspace(), "path"))?;

        if !canonical.starts_with(context.workspace()) {
            return Err(ToolError::PermissionDenied(format!(
                "path outside workspace: {} (workspace: {})",
                path.display(),
                context.workspace().display()
            )));
        }

        Ok(canonical)
    }

    pub fn resolve_new(
        context: &ToolContext,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolError> {
        let path = path.as_ref();

        if path.is_absolute() {
            return Err(ToolError::PermissionDenied(format!(
                "absolute paths are not allowed: {} (workspace: {})",
                path.display(),
                context.workspace().display()
            )));
        }

        let candidate = context.workspace().join(path);

        let parent = candidate.parent().ok_or_else(|| {
            ToolError::InvalidArguments(format!("invalid destination path: {}", path.display()))
        })?;

        let canonical_parent = std::fs::canonicalize(parent).map_err(|e| {
            explain_io_error(&e, path, parent, context.workspace(), "parent directory")
        })?;

        if !canonical_parent.starts_with(context.workspace()) {
            return Err(ToolError::PermissionDenied(format!(
                "destination outside workspace: {} (workspace: {})",
                path.display(),
                context.workspace().display()
            )));
        }

        let filename = candidate.file_name().ok_or_else(|| {
            ToolError::InvalidArguments(format!("invalid filename: {}", path.display()))
        })?;

        Ok(canonical_parent.join(filename))
    }
}

/// Turn an io error from `canonicalize` into an actionable `ToolError`
/// that names the input, the resolved candidate, the workspace and the
/// current working directory. `noun` describes what we tried to resolve
/// (`"path"` / `"parent directory"`).
fn explain_io_error(
    e: &std::io::Error,
    input: &Path,
    candidate: &Path,
    workspace: &Path,
    noun: &str,
) -> ToolError {
    use std::io::ErrorKind;
    let workspace_disp = workspace.display();
    let cwd_disp = std::env::current_dir()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<unknown>".into());

    match e.kind() {
        ErrorKind::NotFound => ToolError::Execution(format!(
            "{noun} not found: {} (resolved to {} against workspace {}; cwd was {cwd_disp}; try --workspace <root>)",
            input.display(),
            candidate.display(),
            workspace_disp,
        )),
        ErrorKind::PermissionDenied => ToolError::PermissionDenied(format!(
            "permission denied: {} (resolved to {} against workspace {})",
            input.display(),
            candidate.display(),
            workspace_disp,
        )),
        _ => ToolError::Execution(format!(
            "{noun} error: {} ({}; workspace {})",
            input.display(),
            e,
            workspace_disp,
        )),
    }
}
