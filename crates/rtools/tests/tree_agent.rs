//! `project.tree` AgentTool tests. See Tree-TZ §6, §12.

use rtools::registry::ToolRegistry;
use rtools::{register_default_tools, ToolContext};

#[tokio::test]
async fn project_tree_rejects_unknown_fields() {
    let dir = tempfile::tempdir().expect("tmpdir");
    let ctx = ToolContext::new(dir.path()).expect("ctx");
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let err = reg
        .execute(
            "project.tree",
            serde_json::json!({ "toknizer": "approx" }),
            &ctx,
        )
        .await
        .expect_err("must reject unknown field");
    let msg = format!("{err}");
    assert!(msg.contains("unknown field"), "unexpected: {msg}");
}

#[test]
fn register_default_tools_registers_project_tree() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    assert_eq!(reg.list(), vec!["project.tree".to_string()]);
}

#[test]
fn tool_context_rejects_file_workspace() {
    // Workspace must be a directory.
    let tmp = tempfile::NamedTempFile::new().expect("tmp");
    assert!(ToolContext::new(tmp.path()).is_err());
}

#[tokio::test]
async fn project_tree_executes_on_workspace() {
    let dir = tempfile::tempdir().expect("tmpdir");
    std::fs::write(dir.path().join("hello.txt"), "fn main() {}\n").expect("write");
    let ctx = ToolContext::new(dir.path()).expect("ctx");

    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let out = reg
        .execute(
            "project.tree",
            serde_json::json!({ "tokenizer": "approx" }),
            &ctx,
        )
        .await
        .expect("execute");

    assert_eq!(out["schema_version"], 1);
    assert_eq!(out["root_node"]["path"], ".");
}

#[tokio::test]
async fn project_tree_rejects_escape() {
    let dir = tempfile::tempdir().expect("tmpdir");
    let ctx = ToolContext::new(dir.path()).expect("ctx");

    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let err = reg
        .execute("project.tree", serde_json::json!({ "path": "../.." }), &ctx)
        .await
        .expect_err("must reject");

    // Either permission denied or invalid path (canonicalize error).
    let msg = format!("{err}");
    assert!(
        msg.contains("escapes the workspace") || msg.contains("invalid path"),
        "unexpected error: {msg}"
    );
}
