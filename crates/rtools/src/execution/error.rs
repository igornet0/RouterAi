//! Domain errors for `exec.*`.

use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum ExecError {
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("path outside workspace: {0}")]
    OutsideWorkspace(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl From<ExecError> for ToolError {
    fn from(e: ExecError) -> Self {
        match e {
            ExecError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            ExecError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            ExecError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            ExecError::Io(e) => ToolError::Execution(format!("io: {e}")),
            ExecError::Json(e) => ToolError::Execution(format!("json: {e}")),
            ExecError::Tool(e) => e,
        }
    }
}
