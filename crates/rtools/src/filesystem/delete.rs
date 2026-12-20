//! `fs.delete` — delete a file, empty directory, or tree (with preview).

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::FsError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteKind {
    File,
    Dir,
    Symlink,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FsDeleteOptions {
    pub path: String,
    pub recursive: bool,
    pub missing_ok: bool,
    pub preview: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletePreview {
    pub files: Vec<String>,
    pub total_bytes: u64,
    pub total_entries: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsDeleteReport {
    pub path: String,
    pub deleted: bool,
    pub kind: DeleteKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<DeletePreview>,
}

pub fn delete_path(ctx: &ToolContext, options: FsDeleteOptions) -> Result<FsDeleteReport, FsError> {
    if options.path.is_empty() {
        return Err(FsError::InvalidArgument("path is required".into()));
    }
    let trimmed = options.path.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(FsError::InvalidArgument(
            "refusing to delete workspace root".into(),
        ));
    }

    // Resolve for write, but tolerate a missing target (the report below
    // distinguishes `missing_ok` from a hard error). Deleting a dangling
    // symlink is allowed as long as it lives inside the workspace.
    let resolved = match WorkspaceSecurity::resolve_existing_write(ctx, &options.path) {
        Ok(path) => path,
        Err(err) if options.missing_ok && err.to_string().contains("not found") => {
            let candidate = if std::path::Path::new(&options.path).is_absolute() {
                std::path::PathBuf::from(&options.path)
            } else {
                ctx.workspace().join(&options.path)
            };
            let lexical = candidate
                .parent()
                .and_then(|p| std::fs::canonicalize(p).ok())
                .map(|p| p.join(candidate.file_name().unwrap_or_default()))
                .filter(|p| p.starts_with(ctx.workspace()));
            match lexical {
                Some(path) if std::fs::symlink_metadata(&path).is_ok() => path,
                _ => return Err(FsError::Tool(err)),
            }
        }
        Err(err) => return Err(FsError::Tool(err)),
    };
    let rel = rel_path(ctx, &resolved);

    let sym_meta = match std::fs::symlink_metadata(&resolved) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && options.missing_ok => {
            return Ok(FsDeleteReport {
                path: rel,
                deleted: false,
                kind: DeleteKind::File,
                preview: None,
            });
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(FsError::NotFound(rel));
        }
        Err(e) => return Err(FsError::Io(e)),
    };

    let ft = sym_meta.file_type();
    let kind = if ft.is_symlink() {
        DeleteKind::Symlink
    } else if ft.is_dir() {
        DeleteKind::Dir
    } else {
        DeleteKind::File
    };

    if options.preview {
        let preview = build_preview(&resolved, kind, sym_meta.len());
        return Ok(FsDeleteReport {
            path: rel,
            deleted: false,
            kind,
            preview: Some(preview),
        });
    }

    match kind {
        DeleteKind::File | DeleteKind::Symlink => {
            std::fs::remove_file(&resolved)?;
        }
        DeleteKind::Dir => {
            if options.recursive {
                std::fs::remove_dir_all(&resolved)?;
            } else {
                let mut it = std::fs::read_dir(&resolved)?;
                if it.next().is_some() {
                    return Err(FsError::InvalidArgument(format!(
                        "directory not empty: {rel} (set recursive=true)"
                    )));
                }
                std::fs::remove_dir(&resolved)?;
            }
        }
    }

    Ok(FsDeleteReport {
        path: rel,
        deleted: true,
        kind,
        preview: None,
    })
}

fn build_preview(root: &std::path::Path, kind: DeleteKind, file_size: u64) -> DeletePreview {
    if kind != DeleteKind::Dir {
        return DeletePreview {
            files: vec![root.to_string_lossy().to_string()],
            total_bytes: file_size,
            total_entries: 1,
        };
    }
    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    let mut total_entries = 0u64;
    walk(root, &mut files, &mut total_bytes, &mut total_entries);
    DeletePreview {
        files,
        total_bytes,
        total_entries,
    }
}

fn walk(
    dir: &std::path::Path,
    files: &mut Vec<String>,
    total_bytes: &mut u64,
    total_entries: &mut u64,
) {
    *total_entries += 1;
    files.push(dir.to_string_lossy().to_string());
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return,
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            walk(&path, files, total_bytes, total_entries);
        } else {
            *total_bytes += meta.len();
            *total_entries += 1;
            files.push(path.to_string_lossy().to_string());
        }
    }
}

fn rel_path(ctx: &ToolContext, abs: &std::path::Path) -> String {
    abs.strip_prefix(ctx.workspace())
        .map(|p| {
            if p.as_os_str().is_empty() {
                ".".to_string()
            } else {
                p.to_string_lossy().replace('\\', "/")
            }
        })
        .unwrap_or_else(|_| abs.to_string_lossy().replace('\\', "/"))
}
