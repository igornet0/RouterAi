//! Domain errors for `project.*`.

use crate::filesystem::tree::TreeError;
use crate::registry::ToolError;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("path not found: {0}")]
    NotFound(String),
    #[error("not a file: {0}")]
    NotAFile(String),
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
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("regex error: {0}")]
    Regex(#[from] regex::Error),
    #[error("tree error: {0}")]
    Tree(#[from] TreeError),
    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl From<ProjectError> for ToolError {
    fn from(e: ProjectError) -> Self {
        match e {
            ProjectError::NotFound(s) => ToolError::InvalidArguments(format!("not found: {s}")),
            ProjectError::NotAFile(s) => {
                ToolError::InvalidArguments(format!("not a file: {s}"))
            }
            ProjectError::NotADirectory(s) => {
                ToolError::InvalidArguments(format!("not a directory: {s}"))
            }
            ProjectError::OutsideWorkspace(s) => ToolError::PermissionDenied(s),
            ProjectError::PermissionDenied(s) => ToolError::PermissionDenied(s),
            ProjectError::InvalidArgument(s) => ToolError::InvalidArguments(s),
            ProjectError::Io(e) => ToolError::Execution(format!("io: {e}")),
            ProjectError::Json(e) => ToolError::Execution(format!("json: {e}")),
            ProjectError::Regex(e) => ToolError::InvalidArguments(format!("regex: {e}")),
            ProjectError::Tree(e) => ToolError::Execution(format!("tree: {e}")),
            ProjectError::Tool(e) => e,
        }
    }
}
