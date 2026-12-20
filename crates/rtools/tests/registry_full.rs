//! `register_default_tools` registers all tools from P0..=P8.

use rtools::{register_default_tools, Permission, ToolCategory, ToolRegistry};

#[test]
fn registry_contains_p0_to_p8_tools() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    assert_eq!(
        reg.list(),
        vec![
            "code.analyze".to_string(),
            "code.diff".to_string(),
            "code.format".to_string(),
            "code.lint".to_string(),
            "diagnostics.errors".to_string(),
            "diagnostics.explain".to_string(),
            "diagnostics.health".to_string(),
            "diagnostics.lsp".to_string(),
            "exec.build".to_string(),
            "exec.check".to_string(),
            "exec.command".to_string(),
            "exec.test".to_string(),
            "filesystem.tree".to_string(),
            "fs.copy".to_string(),
            "fs.delete".to_string(),
            "fs.edit".to_string(),
            "fs.find".to_string(),
            "fs.list".to_string(),
            "fs.move".to_string(),
            "fs.patch".to_string(),
            "fs.read".to_string(),
            "fs.search".to_string(),
            "fs.stat".to_string(),
            "fs.tree".to_string(),
            "fs.write".to_string(),
            "git.add".to_string(),
            "git.blame".to_string(),
            "git.branch".to_string(),
            "git.changes".to_string(),
            "git.checkout".to_string(),
            "git.commit".to_string(),
            "git.diff".to_string(),
            "git.log".to_string(),
            "git.show".to_string(),
            "git.status".to_string(),
            "project.anomalies".to_string(),
            "project.dependencies".to_string(),
            "project.detect".to_string(),
            "project.scan".to_string(),
            "project.stats".to_string(),
            "project.structure".to_string(),
            "search.files".to_string(),
            "search.references".to_string(),
            "search.symbols".to_string(),
            "search.text".to_string(),
            "terminal.execute".to_string(),
            "terminal.list".to_string(),
            "terminal.read".to_string(),
            "terminal.start".to_string(),
            "terminal.stop".to_string(),
            "terminal.write".to_string(),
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
    for name in [
        "search.text",
        "search.files",
        "search.symbols",
        "search.references",
    ] {
        let tool = reg.get(name).expect("search tool registered");
        assert_eq!(tool.category(), ToolCategory::Search, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
}

#[test]
fn git_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    for name in [
        "git.status",
        "git.diff",
        "git.log",
        "git.blame",
        "git.branch",
    ] {
        let tool = reg.get(name).expect("git tool registered");
        assert_eq!(tool.category(), ToolCategory::Git, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
}

#[test]
fn git_commit_publishes_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    let tool = reg.get("git.commit").expect("git.commit registered");
    assert_eq!(tool.category(), ToolCategory::Git);
    assert!(tool.required_permissions().allows(Permission::FsRead));
    assert!(tool.required_permissions().allows(Permission::FsWrite));
    assert!(tool.required_permissions().allows(Permission::GitWrite));
    assert!(!tool.required_permissions().allows(Permission::Shell));
}

#[test]
fn exec_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    for name in ["exec.command", "exec.build", "exec.test", "exec.check"] {
        let tool = reg.get(name).expect("exec tool registered");
        assert_eq!(tool.category(), ToolCategory::Execution, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(tool.required_permissions().allows(Permission::Shell));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
    }
}

#[test]
fn code_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    for name in ["code.diff", "code.analyze"] {
        let tool = reg.get(name).expect("code tool registered");
        assert_eq!(tool.category(), ToolCategory::CodeAnalysis, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
    for name in ["code.lint", "code.format"] {
        let tool = reg.get(name).expect("code tool registered");
        assert_eq!(tool.category(), ToolCategory::CodeAnalysis, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(tool.required_permissions().allows(Permission::Shell));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
    }
}

#[test]
fn diagnostics_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    let tool = reg
        .get("diagnostics.errors")
        .expect("diagnostics.errors registered");
    assert_eq!(tool.category(), ToolCategory::Diagnostics);
    assert!(tool.required_permissions().allows(Permission::FsRead));
    assert!(tool.required_permissions().allows(Permission::Shell));
    assert!(!tool.required_permissions().allows(Permission::FsWrite));
    for name in ["diagnostics.explain", "diagnostics.health"] {
        let tool = reg.get(name).expect("diagnostics tool registered");
        assert_eq!(tool.category(), ToolCategory::Diagnostics, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
}

#[test]
fn project_tools_publish_metadata() {
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);
    for name in [
        "project.scan",
        "project.stats",
        "project.anomalies",
        "project.detect",
        "project.structure",
        "project.dependencies",
    ] {
        let tool = reg.get(name).expect("project tool registered");
        assert_eq!(tool.category(), ToolCategory::Project, "{name}");
        assert!(tool.required_permissions().allows(Permission::FsRead));
        assert!(!tool.required_permissions().allows(Permission::FsWrite));
        assert!(!tool.required_permissions().allows(Permission::Shell));
    }
}
