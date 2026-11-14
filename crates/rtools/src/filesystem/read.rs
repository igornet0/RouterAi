use serde_json::{json, Value};

use crate::{
    context::ToolContext,
    registry::ToolError,
    security::WorkspaceSecurity,
};

pub async fn read_file(
    context: &ToolContext,
    path: &str,
) -> Result<Value, ToolError> {
    let path = WorkspaceSecurity::resolve_existing(
        context,
        path,
    )?;

    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;

    const MAX_SIZE: u64 = 2 * 1024 * 1024;

    if metadata.len() > MAX_SIZE {
        return Err(ToolError::Execution(
            "File exceeds 2 MB limit".into()
        ));
    }

    let content = tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| ToolError::Execution(e.to_string()))?;

    Ok(json!({
        "path": path,
        "content": content,
        "size": metadata.len()
    }))
}