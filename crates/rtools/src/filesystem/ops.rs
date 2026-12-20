//! `fs.copy`, `fs.move` and `fs.stat` — additional workspace file operations.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::context::ToolContext;
use crate::registry::{ToolError, ToolResult};
use crate::security::WorkspaceSecurity;

use super::error::FsError;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct FsCopyOptions {
    pub source: String,
    pub destination: String,
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsCopyReport {
    pub source: String,
    pub destination: String,
    pub bytes_copied: u64,
    pub overwritten: bool,
}

/// Copy a file (or a directory tree) to a new location inside the workspace.
/// Both the source (read guard) and destination (write guard) are validated,
/// so secret files and symlink escapes are rejected.
pub fn copy_path(ctx: &ToolContext, options: FsCopyOptions) -> Result<FsCopyReport, FsError> {
    if options.source.is_empty() || options.destination.is_empty() {
        return Err(FsError::InvalidArgument(
            "source and destination are required".into(),
        ));
    }
    let src = WorkspaceSecurity::resolve_existing(ctx, &options.source)?;
    let dst = resolve_destination(ctx, &options.destination, &src, options.overwrite)?;

    let meta = std::fs::symlink_metadata(&src)?;
    let bytes_copied = if meta.is_dir() {
        copy_tree(&src, &dst)?
    } else {
        let bytes = std::fs::read(&src)?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        super::write::atomic_write(&dst, &bytes)?;
        bytes.len() as u64
    };

    Ok(FsCopyReport {
        source: rel_path(ctx, &src),
        destination: rel_path(ctx, &dst),
        bytes_copied,
        overwritten: options.overwrite,
    })
}

fn copy_tree(src: &Path, dst: &Path) -> Result<u64, FsError> {
    std::fs::create_dir_all(dst)?;
    let mut total = 0u64;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let target = dst.join(&name);
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            total += copy_tree(&path, &target)?;
        } else if meta.file_type().is_symlink() {
            // Copy symlinks verbatim; re-pointing at a secret is still
            // protected by the guard on read, and dangling links are preserved.
            let link = std::fs::read_link(&path)?;
            let _ = std::fs::remove_file(&target);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link, &target)?;
            #[cfg(windows)]
            {
                let _ = &link;
                std::fs::copy(&path, &target)?;
            }
        } else {
            let copied = std::fs::copy(&path, &target)?;
            total += copied;
        }
    }
    Ok(total)
}

fn resolve_destination(
    ctx: &ToolContext,
    destination: &str,
    src: &Path,
    overwrite: bool,
) -> Result<PathBuf, FsError> {
    // Allow copying onto an existing destination only when `overwrite` is set;
    // otherwise resolve as a new path (which still rejects escapes/secrets).
    let candidate = {
        let raw = Path::new(destination);
        if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            ctx.workspace().join(raw)
        }
    };
    if std::fs::symlink_metadata(&candidate).is_ok() {
        let resolved =
            WorkspaceSecurity::resolve_existing_write(ctx, destination).map_err(FsError::Tool)?;
        if resolved == src {
            return Err(FsError::InvalidArgument(
                "source and destination are the same path".into(),
            ));
        }
        if !overwrite {
            return Err(FsError::InvalidArgument(format!(
                "destination exists: {destination} (set overwrite=true)"
            )));
        }
        return Ok(resolved);
    }
    WorkspaceSecurity::resolve_new(ctx, destination).map_err(FsError::Tool)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct FsMoveOptions {
    pub source: String,
    pub destination: String,
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsMoveReport {
    pub source: String,
    pub destination: String,
    pub renamed: bool,
    pub overwritten: bool,
}

/// Move / rename a file or directory inside the workspace.
pub fn move_path(ctx: &ToolContext, options: FsMoveOptions) -> Result<FsMoveReport, FsError> {
    if options.source.is_empty() || options.destination.is_empty() {
        return Err(FsError::InvalidArgument(
            "source and destination are required".into(),
        ));
    }
    let src = WorkspaceSecurity::resolve_existing(ctx, &options.source).map_err(FsError::Tool)?;
    let src_meta = std::fs::symlink_metadata(&src)?;
    if src_meta.is_dir() && src == ctx.workspace() {
        return Err(FsError::InvalidArgument(
            "refusing to move the workspace root".into(),
        ));
    }
    let dst = resolve_destination(ctx, &options.destination, &src, options.overwrite)?;
    if dst == src {
        return Err(FsError::InvalidArgument(
            "source and destination are the same path".into(),
        ));
    }
    if src_meta.is_dir() && dst.starts_with(&src) {
        return Err(FsError::InvalidArgument(
            "cannot move a directory into itself".into(),
        ));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::symlink_metadata(&dst).is_ok() {
        if !options.overwrite {
            return Err(FsError::InvalidArgument(format!(
                "destination exists: {} (set overwrite=true)",
                options.destination
            )));
        }
        let existing = std::fs::symlink_metadata(&dst)?;
        if existing.is_dir() {
            std::fs::remove_dir_all(&dst)?;
        } else {
            std::fs::remove_file(&dst)?;
        }
    }
    match std::fs::rename(&src, &dst) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
            // Different mount points: copy then remove the source.
            let copy = FsCopyOptions {
                source: options.source.clone(),
                destination: options.destination.clone(),
                overwrite: true,
            };
            copy_path(ctx, copy)?;
            if src_meta.is_dir() {
                std::fs::remove_dir_all(&src)?;
            } else {
                std::fs::remove_file(&src)?;
            }
        }
        Err(err) => return Err(FsError::Io(err)),
    }
    Ok(FsMoveReport {
        source: rel_path(ctx, &src),
        destination: rel_path(ctx, &dst),
        renamed: true,
        overwritten: options.overwrite,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct FsStatOptions {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsStatReport {
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub readable: bool,
    pub writable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_symlink: Option<bool>,
}

/// Stat a path inside the workspace (read guard: secrets and `.git` denied).
pub fn stat_path(ctx: &ToolContext, options: FsStatOptions) -> Result<FsStatReport, FsError> {
    if options.path.is_empty() {
        return Err(FsError::InvalidArgument("path is required".into()));
    }
    let candidate = if Path::new(&options.path).is_absolute() {
        PathBuf::from(&options.path)
    } else {
        ctx.workspace().join(&options.path)
    };
    let symlink = std::fs::symlink_metadata(&candidate)
        .ok()
        .map(|m| m.file_type().is_symlink());
    // Read guard first (secret / `.git` / escape denial), including dangling links.
    let resolved =
        WorkspaceSecurity::resolve_read_optional(ctx, &options.path).map_err(FsError::Tool)?;
    let Some(resolved) = resolved else {
        return Err(FsError::NotFound(options.path.clone()));
    };
    let meta = match std::fs::symlink_metadata(&resolved) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(FsError::NotFound(options.path.clone()));
        }
        Err(err) => return Err(FsError::Io(err)),
    };
    let file_type = meta.file_type();
    let kind = if file_type.is_dir() {
        "dir"
    } else if file_type.is_file() {
        "file"
    } else if file_type.is_symlink() {
        "symlink"
    } else {
        "other"
    };
    let modified = meta
        .modified()
        .ok()
        .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
    Ok(FsStatReport {
        path: rel_path(ctx, &resolved),
        kind: kind.to_string(),
        size: if file_type.is_dir() { 0 } else { meta.len() },
        readable: resolved.exists(),
        writable: file_type.is_file() || file_type.is_dir(),
        modified,
        is_symlink: symlink,
    })
}

pub(crate) fn rel_path(ctx: &ToolContext, abs: &Path) -> String {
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

// ---------------------------------------------------------------------------
// AgentTool wrappers
// ---------------------------------------------------------------------------

use async_trait::async_trait;

use crate::registry::{AgentTool, Permissions, ToolCategory};

pub struct CopyTool;
pub struct MoveTool;
pub struct StatTool;

#[async_trait]
impl AgentTool for CopyTool {
    fn name(&self) -> &'static str {
        "fs.copy"
    }
    fn description(&self) -> &'static str {
        "Copy a file or directory to another path inside the workspace. \
         Secret files and paths escaping the workspace are rejected."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "source": { "type": "string" },
                "destination": { "type": "string" },
                "overwrite": { "type": "boolean" }
            },
            "required": ["source", "destination"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsCopyOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || copy_path(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.copy task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::write()
    }
}

#[async_trait]
impl AgentTool for MoveTool {
    fn name(&self) -> &'static str {
        "fs.move"
    }
    fn description(&self) -> &'static str {
        "Move or rename a file or directory inside the workspace. Fails when \
         the destination exists unless overwrite=true."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "source": { "type": "string" },
                "destination": { "type": "string" },
                "overwrite": { "type": "boolean" }
            },
            "required": ["source", "destination"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsMoveOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || move_path(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.move task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::write()
    }
}

#[async_trait]
impl AgentTool for StatTool {
    fn name(&self) -> &'static str {
        "fs.stat"
    }
    fn description(&self) -> &'static str {
        "Return metadata for a path inside the workspace: kind (file/dir/\
         symlink), size in bytes and last-modified timestamp."
    }
    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" }
            },
            "required": ["path"]
        })
    }
    async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
        let opts: FsStatOptions = serde_json::from_value(input)
            .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;
        let ctx = context.clone();
        let report = tokio::task::spawn_blocking(move || stat_path(&ctx, opts))
            .await
            .map_err(|e| ToolError::Execution(format!("fs.stat task: {e}")))?
            .map_err(ToolError::from)?;
        serde_json::to_value(&report).map_err(|e| ToolError::Execution(format!("serialize: {e}")))
    }
    fn category(&self) -> ToolCategory {
        ToolCategory::Filesystem
    }
    fn required_permissions(&self) -> Permissions {
        Permissions::read()
    }
}

// ---------------------------------------------------------------------------
// Aliases: `fs.edit`, `fs.tree`, `fs.search`, `fs.find`
// ---------------------------------------------------------------------------

macro_rules! alias_tool {
    ($alias:ident, $inner:ty, $name:literal, $desc:literal, $perm:expr) => {
        pub struct $alias;

        #[async_trait]
        impl AgentTool for $alias {
            fn name(&self) -> &'static str {
                $name
            }
            fn description(&self) -> &'static str {
                $desc
            }
            fn schema(&self) -> Value {
                let inner = <$inner as Default>::default();
                AgentTool::schema(&inner)
            }
            async fn execute(&self, input: Value, context: &ToolContext) -> ToolResult<Value> {
                let inner = <$inner as Default>::default();
                AgentTool::execute(&inner, input, context).await
            }
            fn category(&self) -> ToolCategory {
                let inner = <$inner as Default>::default();
                AgentTool::category(&inner)
            }
            fn required_permissions(&self) -> Permissions {
                $perm
            }
        }
    };
}

alias_tool!(
    EditTool,
    super::agent::PatchTool,
    "fs.edit",
    "Alias of fs.patch: apply a targeted edit to an existing file (replace, \
     line_range, insert or delete mode).",
    Permissions::write()
);
alias_tool!(
    TreeTool,
    super::tree::agent::TreeTool,
    "fs.tree",
    "Alias of filesystem.tree: render the workspace or a subdirectory as a \
     filtered project tree.",
    Permissions::read()
);
alias_tool!(
    SearchTool,
    crate::search::agent::TextTool,
    "fs.search",
    "Alias of search.text: search file contents with a regex inside the \
     workspace.",
    Permissions::read()
);
alias_tool!(
    FindTool,
    crate::search::agent::FilesTool,
    "fs.find",
    "Alias of search.files: find files by name/glob inside the workspace.",
    Permissions::read()
);

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn copy_move_stat_roundtrip() {
        let dir = ws();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let report = copy_path(
            &ctx,
            FsCopyOptions {
                source: "a.txt".into(),
                destination: "sub/b.txt".into(),
                overwrite: false,
            },
        )
        .unwrap();
        assert_eq!(report.bytes_copied, 5);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("sub/b.txt")).unwrap(),
            "hello"
        );

        let err = copy_path(
            &ctx,
            FsCopyOptions {
                source: "a.txt".into(),
                destination: "sub/b.txt".into(),
                overwrite: false,
            },
        )
        .unwrap_err();
        assert!(matches!(err, FsError::InvalidArgument(_)));

        let moved = move_path(
            &ctx,
            FsMoveOptions {
                source: "sub/b.txt".into(),
                destination: "c.txt".into(),
                overwrite: false,
            },
        )
        .unwrap();
        assert_eq!(moved.destination, "c.txt");
        assert!(!dir.path().join("sub/b.txt").exists());

        let stat = stat_path(
            &ctx,
            FsStatOptions {
                path: "c.txt".into(),
            },
        )
        .unwrap();
        assert_eq!(stat.kind, "file");
        assert_eq!(stat.size, 5);
        assert!(stat.modified.is_some());
    }

    #[test]
    fn rejects_escape_and_secrets() {
        let dir = ws();
        std::fs::write(dir.path().join("ok.txt"), "x").unwrap();
        std::fs::write(dir.path().join(".env"), "SECRET=1").unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        assert!(copy_path(
            &ctx,
            FsCopyOptions {
                source: ".env".into(),
                destination: "copy.txt".into(),
                overwrite: false,
            }
        )
        .is_err());
        assert!(copy_path(
            &ctx,
            FsCopyOptions {
                source: "ok.txt".into(),
                destination: "../escape.txt".into(),
                overwrite: false,
            }
        )
        .is_err());
        assert!(stat_path(
            &ctx,
            FsStatOptions {
                path: ".env".into()
            }
        )
        .is_err());
        assert!(stat_path(
            &ctx,
            FsStatOptions {
                path: "../x".into()
            }
        )
        .is_err());
    }
}
