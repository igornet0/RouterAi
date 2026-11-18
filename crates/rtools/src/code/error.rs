//! Domain errors for `code.*`.

use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum CodeError {
    #[error("path not found: {0}")]
    NotFound(String),
    #[error("not a file: {0}")]
    NotAFile(String),
    #[error("path outside workspace: {0}")]
    OutsideWorkspace(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
    #[error("exec error: {0}")]
    Exec(#[from] crate::execution::error::ExecError),
}

impl From<CodeError> for ToolError {
    fn from(e: CodeError) -> Self {
        match e {
            CodeError::NotFound(s) => ToolError::InvalidArguments(format!("not found: {s}")),
            CodeError::NotAFile(s) => ToolError::InvalidArguments(format!("not a file: {s}")),
            CodeError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            CodeError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            CodeError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            CodeError::Io(e) => ToolError::Execution(format!("io: {e}")),
            CodeError::Json(e) => ToolError::Execution(format!("json: {e}")),
            CodeError::Tool(e) => e,
            CodeError::Exec(e) => e.into(),
        }
    }
}
