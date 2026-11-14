use regex::Regex;
use serde_json::{json, Value};
use walkdir::WalkDir;

use crate::{
    context::ToolContext,
    registry::ToolError,
};

pub fn search_content(
    context: &ToolContext,
    pattern: &str,
) -> Result<Value, ToolError> {
    let regex = Regex::new(pattern)
        .map_err(|e| ToolError::InvalidArguments(e.to_string()))?;

    let mut results = Vec::new();

    for entry in WalkDir::new(context.workspace())
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();

        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };

        for (index, line) in content.lines().enumerate() {
            if regex.is_match(line) {
                results.push(json!({
                    "file": path
                        .strip_prefix(context.workspace())
                        .unwrap_or(path)
                        .to_string_lossy(),
                    "line": index + 1,
                    "content": line.trim()
                }));
            }

            if results.len() >= 1000 {
                break;
            }
        }

        if results.len() >= 1000 {
            break;
        }
    }

    Ok(json!({
        "results": results,
        "count": results.len()
    }))
}