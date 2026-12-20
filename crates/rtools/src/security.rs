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

    /// Resolve a relative path whose final component may not exist yet,
    /// creating any missing intermediate directories component by component.
    ///
    /// Every existing component (and every directory we create) is verified
    /// to resolve inside the workspace before moving on, so a symlink in the
    /// middle of the path can never redirect directory creation or the file
    /// write outside the workspace (SEC-01 / BUG-01).
    ///
    /// Returns `(resolved_file, dirs_created)` where `resolved_file` is
    /// `canonical_parent.join(filename)`. When `create_dirs` is `false` the
    /// parent must already exist.
    pub fn resolve_new_creating(
        context: &ToolContext,
        path: impl AsRef<Path>,
        create_dirs: bool,
    ) -> Result<(PathBuf, Vec<PathBuf>), ToolError> {
        let path = path.as_ref();
        if path.is_absolute() {
            return Err(ToolError::PermissionDenied(format!(
                "absolute paths are not allowed: {} (workspace: {})",
                path.display(),
                context.workspace().display()
            )));
        }
        let workspace = context.workspace();
        let mut components: Vec<std::ffi::OsString> = Vec::new();
        for comp in path.components() {
            match comp {
                std::path::Component::CurDir => {}
                std::path::Component::Normal(part) => components.push(part.to_os_string()),
                std::path::Component::ParentDir => {
                    return Err(ToolError::InvalidArguments(
                        "'..' components are not allowed".into(),
                    ));
                }
                _ => {
                    return Err(ToolError::PermissionDenied(format!(
                        "invalid path: {} (workspace: {})",
                        path.display(),
                        workspace.display()
                    )));
                }
            }
        }
        let Some(filename) = components.pop() else {
            return Err(ToolError::InvalidArguments(format!(
                "invalid destination path: {}",
                path.display()
            )));
        };

        let mut current = workspace.to_path_buf();
        let mut created = Vec::new();
        for part in components {
            let next = current.join(&part);
            match std::fs::symlink_metadata(&next) {
                Ok(_) => {
                    // Existing component (file, dir or symlink): it must
                    // resolve inside the workspace and be a directory.
                    let canon = std::fs::canonicalize(&next).map_err(|e| {
                        explain_io_error(&e, path, &next, workspace, "parent directory")
                    })?;
                    if !canon.starts_with(workspace) {
                        return Err(ToolError::PermissionDenied(format!(
                            "destination outside workspace: {} (workspace: {})",
                            path.display(),
                            workspace.display()
                        )));
                    }
                    if !canon.is_dir() {
                        return Err(ToolError::Execution(format!(
                            "parent is not a directory: {} (resolved to {})",
                            next.display(),
                            canon.display()
                        )));
                    }
                    current = canon;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if !create_dirs {
                        return Err(explain_io_error(
                            &e,
                            path,
                            &next,
                            workspace,
                            "parent directory",
                        ));
                    }
                    let canon = create_verified_dir(&next, path, workspace)?;
                    created.push(canon.clone());
                    current = canon;
                }
                Err(e) => {
                    return Err(explain_io_error(
                        &e,
                        path,
                        &next,
                        workspace,
                        "parent directory",
                    ));
                }
            }
        }

        if !current.starts_with(workspace) {
            return Err(ToolError::PermissionDenied(format!(
                "destination outside workspace: {} (workspace: {})",
                path.display(),
                workspace.display()
            )));
        }
        Ok((current.join(filename), created))
    }
}

/// Create one directory component and verify what actually landed on disk.
/// A racing symlink (or a pre-existing file) must never redirect us outside
/// the workspace; anything suspicious is rejected (and removed if we created
/// it).
fn create_verified_dir(next: &Path, path: &Path, workspace: &Path) -> Result<PathBuf, ToolError> {
    let mut we_created = false;
    match std::fs::create_dir(next) {
        Ok(()) => we_created = true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Raced with another creator: fall through to verification.
        }
        Err(e) => return Err(ToolError::Execution(e.to_string())),
    }
    let canon = std::fs::canonicalize(next)
        .map_err(|e| explain_io_error(&e, path, next, workspace, "parent directory"))?;
    if !canon.starts_with(workspace) || !canon.is_dir() {
        if we_created {
            let _ = std::fs::remove_dir(next);
        }
        return Err(ToolError::PermissionDenied(format!(
            "destination outside workspace: {} (workspace: {})",
            path.display(),
            workspace.display()
        )));
    }
    Ok(canon)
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
