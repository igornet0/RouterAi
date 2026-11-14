use serde_json::{json, Value};
use walkdir::WalkDir;

use crate::{
    context::ToolContext,
    registry::ToolError,
};

pub fn list_files(
    context: &ToolContext,
) -> Result<Value, ToolError> {
    let mut files = Vec::new();

    for entry in WalkDir::new(context.workspace())
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();

        if entry.file_type().is_dir() {
            let name = entry.file_name().to_string_lossy();

            if [
                ".git",
                "target",
                "node_modules",
                "dist",
                "build",
                ".venv",
                "venv",
                "__pycache__",
            ].contains(&name.as_ref()) {
                continue;
            }
        }

        if entry.file_type().is_file() {
            if let Ok(relative) = path.strip_prefix(context.workspace()) {
                files.push(relative.to_string_lossy().to_string());
            }
        }

        if files.len() >= 10_000 {
            break;
        }
    }

    Ok(json!({
        "files": files,
        "count": files.len()
    }))
}