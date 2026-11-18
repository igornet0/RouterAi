//! Domain errors for `git.*`.

use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("path not found: {0}")]
    NotFound(String),
    #[error("not a file: {0}")]
    NotAFile(String),
    #[error("not a directory: {0}")]
    NotADirectory(String),
    #[error("not a git repository: {0}")]
    NotARepository(String),
    #[error("path outside workspace: {0}")]
    OutsideWorkspace(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("git error: {0}")]
    Git(#[from] git2::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("regex error: {0}")]
    Regex(#[from] regex::Error),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl From<GitError> for ToolError {
    fn from(e: GitError) -> Self {
        match e {
            GitError::NotFound(s) => ToolError::InvalidArguments(format!("not found: {s}")),
            GitError::NotAFile(s) => ToolError::InvalidArguments(format!("not a file: {s}")),
            GitError::NotADirectory(s) => {
                ToolError::InvalidArguments(format!("not a directory: {s}"))
            }
            GitError::NotARepository(s) => {
                ToolError::InvalidArguments(format!("not a git repository: {s}"))
            }
            GitError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            GitError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            GitError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            GitError::Io(e) => ToolError::Execution(format!("io: {e}")),
            GitError::Git(e) => ToolError::Execution(format!("git: {e}")),
            GitError::Json(e) => ToolError::Execution(format!("json: {e}")),
            GitError::Regex(e) => ToolError::InvalidArguments(format!("regex: {e}")),
            GitError::Tool(e) => e,
        }
    }
}
