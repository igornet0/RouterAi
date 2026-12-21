//! Workspace folder browser for the project picker.
//!
//! `GET /api/v1/fs/dirs?path=…` lists the direct subdirectories of one
//! directory so the UI can pick a project folder with a file-manager dialog
//! instead of typing a path by hand.
//!
//! Security model:
//!
//! * the browse root is the configured `workspace_root` (the server refuses
//!   the request with `400` when no workspace root is configured);
//! * every requested directory is resolved through [`PathGuard`] — canonical,
//!   symlink-aware, contained in the workspace; `..` escapes and symlinks that
//!   point outside the workspace are rejected (`403 ACCESS_DENIED`);
//! * entries are direct children only (never recursive), hidden names and
//!   secret/credential files are skipped, and the entry count is capped;
//! * the response exposes directory names, relative paths and a flag telling
//!   whether the folder can be registered as a project (not already a project
//!   root and not nested with one).

use std::path::{Path, PathBuf};

use axum::extract::{Query, State};
use axum::Json;
use routerai_security::{PathGuard, PathGuardError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::ide::error::ApiError;
use crate::ide::routes::IdeState;

/// Maximum number of subdirectories returned for one directory.
const MAX_ENTRIES: usize = 500;

/// Query for `GET /api/v1/fs/dirs`.
#[derive(Debug, Deserialize)]
pub struct DirsQuery {
    /// Directory relative to the workspace root (`""` / `"."` = the root).
    #[serde(default)]
    pub path: Option<String>,
}

/// `GET /api/v1/fs/dirs?path=…` — list direct subdirectories of a workspace folder.
pub async fn list_dirs(
    State(state): State<IdeState>,
    Query(query): Query<DirsQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(ws_raw) = state.config.workspace_root.clone() else {
        return Err(ApiError::bad_request(
            "workspace root is not configured; folder browsing is unavailable",
        ));
    };
    let workspace = PathGuard::new(&ws_raw).map_err(|e| {
        ApiError::internal(format!("configured workspace_root is invalid: {e}"))
    })?;

    let raw = query.path.unwrap_or_default();
    let raw = raw.trim();
    let requested = if raw.is_empty() { "." } else { raw };
    let resolved = resolve_dir(&workspace, requested)?;

    let projects = state
        .runtime
        .store()
        .list_projects()
        .await
        .map_err(ApiError::from)?;
    let project_guards: Vec<PathGuard> = projects
        .iter()
        .filter_map(|p| PathGuard::new(&p.root_path).ok())
        .collect();

    let current_guard = PathGuard::new(&resolved)
        .map_err(|e| ApiError::internal(format!("cannot guard {}: {e}", resolved.display())))?;

    // Registered state of the folder being listed.
    let project = projects
        .iter()
        .find(|p| PathGuard::new(&p.root_path).map(|g| g.root() == resolved).unwrap_or(false));
    let mut parent: Option<String> = None;
    if resolved != workspace.root() {
        if let Ok(rel) = resolved.strip_prefix(workspace.root()) {
            parent = Some(rel.parent().map(rel_string).unwrap_or_default());
        }
    }

    let read_root = resolved.clone();
    let (raw_entries, truncated) =
        tokio::task::spawn_blocking(move || read_entries(&read_root, MAX_ENTRIES))
            .await
            .map_err(|e| ApiError::internal(format!("fs.dirs task: {e}")))?
            .map_err(|e| ApiError::internal(format!("cannot read directory: {e}")))?;

    let mut entries: Vec<Value> = Vec::new();
    for entry in raw_entries {
        let entry_guard = match PathGuard::new(&entry.path) {
            Ok(g) => g,
            // A symlink that resolves outside the workspace (or to a system
            // directory) is not offered as a project folder.
            Err(_) => continue,
        };
        let entry_rel = entry_guard
            .root()
            .strip_prefix(workspace.root())
            .map(rel_string)
            .unwrap_or_default();
        if entry_rel.is_empty() {
            continue;
        }
        let is_project = project_guards
            .iter()
            .any(|g| g.root() == entry_guard.root());
        let nested = project_guards
            .iter()
            .any(|g| g.overlaps(&entry_guard) && !is_project);
        entries.push(json!({
            "name": entry.name,
            "path": entry_rel,
            "is_project": is_project,
            "nested": nested,
            "selectable": !is_project && !nested,
        }));
    }
    entries.sort_by(|a, b| {
        let an = a["name"].as_str().unwrap_or("").to_lowercase();
        let bn = b["name"].as_str().unwrap_or("").to_lowercase();
        an.cmp(&bn)
    });

    let current_rel = resolved
        .strip_prefix(workspace.root())
        .map(rel_string)
        .unwrap_or_default();
    let can_select = resolved != workspace.root()
        && project.is_none()
        && !project_guards
            .iter()
            .any(|g| g.root() != resolved && g.overlaps(&current_guard));

    Ok(Json(json!({
        "workspace": {
            "name": workspace
                .root()
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "workspace".to_string()),
            "path": "",
            "root_path": workspace.root().display().to_string(),
        },
        "path": current_rel,
        "name": resolved
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "workspace".to_string()),
        "parent": parent,
        "can_select": can_select,
        "project": project.map(|p| json!({ "id": p.id, "name": p.name })),
        "entries": entries,
        "truncated": truncated,
    })))
}

struct DirEntry {
    name: String,
    path: PathBuf,
}

fn resolve_dir(workspace: &PathGuard, requested: &str) -> Result<PathBuf, ApiError> {
    let resolved = workspace.resolve(requested).map_err(|e| match e {
        PathGuardError::OutsideRoot(msg) => {
            ApiError::forbidden(format!("path {msg} is outside the workspace"))
        }
        PathGuardError::InvalidPath(msg) | PathGuardError::Io(msg) => {
            ApiError::bad_request(msg)
        }
        PathGuardError::InvalidRoot(msg) => ApiError::internal(msg),
    })?;
    let meta = std::fs::metadata(&resolved)
        .map_err(|_| ApiError::not_found(format!("directory {requested} does not exist")))?;
    if !meta.is_dir() {
        return Err(ApiError::bad_request(format!(
            "{requested} is not a directory"
        )));
    }
    Ok(resolved)
}

fn rel_string(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Read direct subdirectories of `dir` (hidden and secret names skipped).
fn read_entries(dir: &Path, max_entries: usize) -> std::io::Result<(Vec<DirEntry>, bool)> {
    let mut truncated = false;
    let mut entries: Vec<DirEntry> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if routerai_security::is_secret_relative(Path::new(&name)) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        if entries.len() >= max_entries {
            truncated = true;
            continue;
        }
        entries.push(DirEntry { name, path });
    }
    Ok((entries, truncated))
}
