use std::path::{Path, PathBuf};

use routerai_security::{FsGuard, FsGuardError};

use crate::{context::ToolContext, registry::ToolError};

pub struct WorkspaceSecurity;

impl WorkspaceSecurity {
    /// Build an [`FsGuard`] for the context workspace. The RouterAI data
    /// directory (`ROUTERAI_DATA_DIR`) is protected automatically.
    pub fn guard(context: &ToolContext) -> Result<FsGuard, ToolError> {
        FsGuard::new(context.workspace())
            .map_err(|e| ToolError::Execution(format!("workspace guard: {e}")))
    }

    /// Resolve an existing path for reading (secret files, `.git` metadata and
    /// symlink escapes are denied).
    pub fn resolve_existing(
        context: &ToolContext,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolError> {
        let path = path.as_ref();
        let guard = Self::guard(context)?;
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            context.workspace().join(path)
        };
        let resolved =
            Self::resolve_io(&guard, path, &candidate, context.workspace(), "path", |p| {
                guard.resolve_existing_read(p)
            })?;
        Ok(resolved)
    }

    /// Resolve an existing path for writing (additionally requires `FsWrite`;
    /// `.git` metadata and secrets are denied).
    pub fn resolve_existing_write(
        context: &ToolContext,
        path: impl AsRef<Path>,
    ) -> Result<PathBuf, ToolError> {
        let path = path.as_ref();
        let guard = Self::guard(context)?;
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            context.workspace().join(path)
        };
        Self::resolve_io(&guard, path, &candidate, context.workspace(), "path", |p| {
            guard.resolve_existing_write(p)
        })
    }

    /// Resolve a read path that may not exist yet (e.g. optional file).
    pub fn resolve_read_optional(
        context: &ToolContext,
        path: impl AsRef<Path>,
    ) -> Result<Option<PathBuf>, ToolError> {
        let path = path.as_ref();
        let guard = Self::guard(context)?;
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            context.workspace().join(path)
        };
        match guard.resolve_read(&candidate) {
            Ok(resolved) => Ok(Some(resolved)),
            Err(FsGuardError::Path(routerai_security::PathGuardError::Io(ref msg)))
                if msg.contains("No such file")
                    || msg.contains("not found")
                    || msg.contains("NotFound") =>
            {
                Ok(None)
            }
            Err(err) => Err(self_error(
                err,
                path,
                &candidate,
                context.workspace(),
                "path",
            )),
        }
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

        let guard = Self::guard(context)?;
        // Resolve the parent directory through the canonical, symlink-aware guard.
        let canonical_parent = match guard.resolve_write(parent) {
            Ok(resolved) => resolved,
            Err(FsGuardError::Path(routerai_security::PathGuardError::Io(msg)))
                if msg.contains("No such file")
                    || msg.contains("not found")
                    || msg.contains("NotFound") =>
            {
                return Err(explain_io_error(
                    &std::io::Error::new(std::io::ErrorKind::NotFound, msg),
                    path,
                    parent,
                    context.workspace(),
                    "parent directory",
                ));
            }
            Err(err) => {
                return Err(self_error(
                    err,
                    path,
                    parent,
                    context.workspace(),
                    "parent directory",
                ))
            }
        };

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

        let target = canonical_parent.join(filename);
        // The final target may be a dangling symlink (e.g. pre-created link to a
        // secret or outside target): reject it up front.
        if let Ok(meta) = std::fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                guard
                    .resolve_write(&target)
                    .map_err(|e| self_error(e, path, &target, context.workspace(), "path"))?;
            }
        }
        // Lexical secret/`.git` check on the workspace-relative path.
        if let Ok(rel) = target.strip_prefix(context.workspace()) {
            if routerai_security::is_secret_relative(rel) {
                return Err(ToolError::PermissionDenied(format!(
                    "access to secret path is denied: {}",
                    target.display()
                )));
            }
            if rel.components().any(|c| {
                c.as_os_str()
                    .to_str()
                    .map(|s| s.eq_ignore_ascii_case(".git"))
                    .unwrap_or(false)
            }) {
                return Err(ToolError::PermissionDenied(format!(
                    "access to git metadata is denied: {}",
                    target.display()
                )));
            }
        }

        Ok(target)
    }

    fn resolve_io<F>(
        _guard: &FsGuard,
        input: &Path,
        candidate: &Path,
        workspace: &Path,
        noun: &str,
        resolve: F,
    ) -> Result<PathBuf, ToolError>
    where
        F: FnOnce(&Path) -> Result<PathBuf, FsGuardError>,
    {
        match resolve(candidate) {
            Ok(canonical) => {
                if !canonical.starts_with(workspace) {
                    return Err(ToolError::PermissionDenied(format!(
                        "path outside workspace: {} (workspace: {})",
                        input.display(),
                        workspace.display()
                    )));
                }
                Ok(canonical)
            }
            Err(FsGuardError::Path(routerai_security::PathGuardError::Io(msg)))
                if msg.contains("No such file")
                    || msg.contains("not found")
                    || msg.contains("NotFound") =>
            {
                // Preserve the actionable "not found" message for existing
                // read paths.
                let err = std::io::Error::new(std::io::ErrorKind::NotFound, msg);
                Err(explain_io_error(&err, input, candidate, workspace, noun))
            }
            Err(FsGuardError::Path(routerai_security::PathGuardError::OutsideRoot(msg))) => {
                Err(ToolError::PermissionDenied(format!(
                    "path outside workspace: {} (workspace: {})",
                    msg,
                    workspace.display()
                )))
            }
            Err(err) => Err(self_error(err, input, candidate, workspace, noun)),
        }
    }
}

fn self_error(
    err: FsGuardError,
    input: &Path,
    candidate: &Path,
    workspace: &Path,
    noun: &str,
) -> ToolError {
    match err {
        FsGuardError::Path(routerai_security::PathGuardError::OutsideRoot(msg)) => {
            ToolError::PermissionDenied(format!(
                "path outside workspace: {} (workspace: {})",
                if msg.is_empty() {
                    input.display().to_string()
                } else {
                    msg
                },
                workspace.display()
            ))
        }
        FsGuardError::Path(routerai_security::PathGuardError::InvalidPath(msg)) => {
            if msg.contains("does not exist") {
                explain_io_error(
                    &std::io::Error::new(std::io::ErrorKind::NotFound, msg),
                    input,
                    candidate,
                    workspace,
                    noun,
                )
            } else {
                ToolError::InvalidArguments(msg)
            }
        }
        FsGuardError::Path(routerai_security::PathGuardError::InvalidRoot(msg)) => {
            ToolError::Execution(msg)
        }
        FsGuardError::Path(routerai_security::PathGuardError::Io(msg)) => {
            if msg.contains("No such file") || msg.contains("not found") || msg.contains("NotFound")
            {
                explain_io_error(
                    &std::io::Error::new(std::io::ErrorKind::NotFound, msg),
                    input,
                    candidate,
                    workspace,
                    noun,
                )
            } else if msg.contains("Permission denied") {
                ToolError::PermissionDenied(format!(
                    "permission denied: {} (resolved to {} against workspace {})",
                    input.display(),
                    candidate.display(),
                    workspace.display()
                ))
            } else {
                ToolError::Execution(format!(
                    "{noun} error: {} ({msg}; workspace {})",
                    input.display(),
                    workspace.display()
                ))
            }
        }
        FsGuardError::SecretPath(msg) => {
            ToolError::PermissionDenied(format!("access to secret path is denied: {msg}"))
        }
        FsGuardError::DataDir(msg) => ToolError::PermissionDenied(format!(
            "access to RouterAI data directory is denied: {msg}"
        )),
        FsGuardError::GitProtected(msg) => {
            ToolError::PermissionDenied(format!("access to git metadata is denied: {msg}"))
        }
    }
}

impl WorkspaceSecurity {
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
        let target = current.join(filename);
        // Lexical secret/`.git` check on the workspace-relative destination, so
        // a write to `.git/...` or a secret file is rejected before touching
        // the filesystem (mirrors `resolve_new`'s protection for `fs.write`).
        if let Ok(rel) = target.strip_prefix(workspace) {
            if routerai_security::is_secret_relative(rel) {
                return Err(ToolError::PermissionDenied(format!(
                    "access to secret path is denied: {}",
                    target.display()
                )));
            }
            if rel.components().any(|c| {
                c.as_os_str()
                    .to_str()
                    .map(|s| s.eq_ignore_ascii_case(".git"))
                    .unwrap_or(false)
            }) {
                return Err(ToolError::PermissionDenied(format!(
                    "access to git metadata is denied: {}",
                    target.display()
                )));
            }
        }
        Ok((target, created))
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
