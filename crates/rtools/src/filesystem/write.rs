//! `fs.write` — atomic file write (create | overwrite | append).

use std::io::Write as IoWrite;

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::FsError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum WriteMode {
    #[default]
    Create,
    Overwrite,
    Append,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FsWriteOptions {
    pub path: String,
    pub content: String,
    pub mode: WriteMode,
    pub create_dirs: bool,
}

impl Default for FsWriteOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            content: String::new(),
            mode: WriteMode::Create,
            create_dirs: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsWriteReport {
    pub path: String,
    pub bytes_written: u64,
    pub created: bool,
    pub mode: WriteMode,
}

pub fn write_file(ctx: &ToolContext, options: FsWriteOptions) -> Result<FsWriteReport, FsError> {
    if options.path.is_empty() {
        return Err(FsError::InvalidArgument("path is required".into()));
    }

    // Guard `create_dirs` against absolute paths and `..` before touching disk.
    if options.create_dirs {
        let rel = std::path::Path::new(&options.path);
        if rel.is_absolute() {
            return Err(FsError::InvalidArgument(
                "absolute paths are not allowed".into(),
            ));
        }
        if rel
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(FsError::InvalidArgument(
                "'..' components are not allowed when create_dirs=true".into(),
            ));
        }
        let candidate = ctx.workspace().join(rel);
        if let Some(parent) = candidate.parent() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let resolved = WorkspaceSecurity::resolve_new(ctx, &options.path)?;
    let rel = rel_path(ctx, &resolved);
    let existed_before = resolved.exists();

    if options.mode == WriteMode::Create && existed_before {
        return Err(FsError::InvalidArgument(format!("file exists: {rel}")));
    }
    if existed_before && !resolved.is_file() {
        return Err(FsError::NotAFile(rel));
    }

    let bytes = options.content.as_bytes();
    let bytes_written = bytes.len() as u64;

    match options.mode {
        WriteMode::Create | WriteMode::Overwrite => atomic_write(&resolved, bytes)?,
        WriteMode::Append => {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&resolved)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
    }

    Ok(FsWriteReport {
        path: rel,
        bytes_written,
        created: !existed_before,
        mode: options.mode,
    })
}

pub(super) fn atomic_write(target: &std::path::Path, bytes: &[u8]) -> Result<(), FsError> {
    let parent = target
        .parent()
        .ok_or_else(|| FsError::InvalidArgument("path has no parent".into()))?;
    let pid = std::process::id();
    let base = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("rtools");
    let tmp = parent.join(format!(".{base}.tmp.{pid}"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(FsError::Io(e));
    }
    Ok(())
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
