//! Domain errors for `diagnostics.*`.

use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum DiagError {
    #[error("path not found: {0}")]
    NotFound(String),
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
    #[error("exec error: {0}")]
    Exec(#[from] crate::execution::error::ExecError),
    #[error("code error: {0}")]
    Code(#[from] crate::code::error::CodeError),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl From<DiagError> for ToolError {
    fn from(e: DiagError) -> Self {
        match e {
            DiagError::NotFound(s) => ToolError::InvalidArguments(format!("not found: {s}")),
            DiagError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            DiagError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            DiagError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            DiagError::Io(e) => ToolError::Execution(format!("io: {e}")),
            DiagError::Json(e) => ToolError::Execution(format!("json: {e}")),
            DiagError::Exec(e) => e.into(),
            DiagError::Code(e) => e.into(),
            DiagError::Tool(e) => e,
        }
    }
}
