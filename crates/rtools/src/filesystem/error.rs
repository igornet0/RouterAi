//! Domain errors for `filesystem.*`.

use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("path not found: {0}")]
    NotFound(String),
    #[error("not a file: {0}")]
    NotAFile(String),
    #[error("not a directory: {0}")]
    NotADirectory(String),
    #[error("path outside workspace: {0}")]
    OutsideWorkspace(String),
    #[error("file too large: {path} ({size} > {limit})")]
    TooLarge { path: String, size: u64, limit: u64 },
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("utf-8 error: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl From<FsError> for ToolError {
    fn from(e: FsError) -> Self {
        match e {
            FsError::NotFound(s) => ToolError::InvalidArguments(format!("not found: {s}")),
            FsError::NotAFile(s) => ToolError::InvalidArguments(format!("not a file: {s}")),
            FsError::NotADirectory(s) => {
                ToolError::InvalidArguments(format!("not a directory: {s}"))
            }
            FsError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            FsError::TooLarge { path, size, limit } => {
                ToolError::InvalidArguments(format!("file too large: {path} ({size} > {limit})"))
            }
            FsError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            FsError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            FsError::Io(e) => ToolError::Execution(format!("io: {e}")),
            FsError::Utf8(e) => ToolError::InvalidArguments(format!("utf-8: {e}")),
            FsError::Tool(e) => e,
        }
    }
}
