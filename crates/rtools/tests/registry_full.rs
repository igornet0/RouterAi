//! `register_default_tools` registers all tools from P0 + P1 + P2.

use rtools::{register_default_tools, Permission, ToolCategory, ToolRegistry};

#[test]
fn registry_contains_p0_p1_p2_tools() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    assert_eq!(
        reg.list(),
        vec![
            "code.diff".to_string(),
            "filesystem.tree".to_string(),
            "fs.delete".to_string(),
            "fs.list".to_string(),
            "fs.patch".to_string(),
            "fs.read".to_string(),
            "fs.write".to_string(),
            "search.files".to_string(),
            "search.text".to_string(),
        ]
    );
}

#[test]
fn tree_tool_publishes_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    let tool = reg.get("filesystem.tree").expect("tree tool registered");
    assert_eq!(tool.category(), ToolCategory::Project);
    assert_eq!(tool.version(), "1.0.0");
    assert!(tool.required_permissions().allows(Permission::FsRead));
    assert!(!tool.required_permissions().allows(Permission::FsWrite));
    assert!(!tool.required_permissions().allows(Permission::Shell));
}

#[test]
fn fs_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    for name in ["fs.read", "fs.list"] {
        let tool = reg.get(name).expect("fs read tool registered");
        assert_eq!(tool.category(), ToolCategory::Filesystem, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
    for name in ["fs.write", "fs.patch", "fs.delete"] {
        let tool = reg.get(name).expect("fs write tool registered");
        assert_eq!(tool.category(), ToolCategory::Filesystem, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
}

#[test]
fn search_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    for name in ["search.text", "search.files"] {
        let tool = reg.get(name).expect("search tool registered");
        assert_eq!(tool.category(), ToolCategory::Search, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
}

#[test]
fn code_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    let tool = reg.get("code.diff").expect("code.diff registered");
    assert_eq!(tool.category(), ToolCategory::CodeAnalysis);
    assert!(tool.required_permissions().allows(Permission::FsRead));
    assert!(!tool.required_permissions().allows(Permission::FsWrite));
    assert!(!tool.required_permissions().allows(Permission::Shell));
}
