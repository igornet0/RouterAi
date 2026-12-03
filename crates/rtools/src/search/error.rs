//! Domain errors for `search.*`.

use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("path not found: {0}")]
    NotFound(String),
    #[error("not a directory: {0}")]
    NotADirectory(String),
    #[error("path outside workspace: {0}")]
    OutsideWorkspace(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("regex error: {0}")]
    Regex(#[from] regex::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl From<SearchError> for ToolError {
    fn from(e: SearchError) -> Self {
        match e {
            SearchError::NotFound(s) => ToolError::InvalidArguments(format!("not found: {s}")),
            SearchError::NotADirectory(s) => {
                ToolError::InvalidArguments(format!("not a directory: {s}"))
            }
            SearchError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            SearchError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            SearchError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            SearchError::Io(e) => ToolError::Execution(format!("io: {e}")),
            SearchError::Regex(e) => ToolError::InvalidArguments(format!("regex: {e}")),
            SearchError::Json(e) => ToolError::Execution(format!("json: {e}")),
            SearchError::Tool(e) => e,
        }
    }
}
