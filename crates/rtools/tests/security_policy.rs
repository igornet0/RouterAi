//! P0: permissions helpers + `ToolRegistry::execute` policy-check.

use rtools::{
    register_default_tools, Permission, Permissions, ToolContext, ToolError, ToolRegistry,
};

// --- Permissions helpers ---

#[test]
fn helpers_are_disjoint_as_expected() {
    assert!(Permissions::read().allows(Permission::FsRead));
    assert!(!Permissions::read().allows(Permission::FsWrite));
    assert!(!Permissions::read().allows(Permission::Shell));

    assert!(Permissions::write().allows(Permission::FsRead));
    assert!(Permissions::write().allows(Permission::FsWrite));

    assert!(Permissions::shell().allows(Permission::FsRead));
    assert!(Permissions::shell().allows(Permission::Shell));
    assert!(!Permissions::shell().allows(Permission::FsWrite));
}

#[test]
fn all_covers_every_variant() {
    let all = Permissions::all();
    for p in [
        Permission::Network,
        Permission::FsRead,
        Permission::FsWrite,
        Permission::Shell,
        Permission::EventEmit,
        Permission::Ai,
        Permission::Messaging,
        Permission::GitWrite,
    ] {
        assert!(all.allows(p), "missing {p:?}");
    }
}

#[test]
fn git_write_helper_includes_fswrite_and_gitwrite() {
    let gw = Permissions::git_write();
    assert!(gw.allows(Permission::FsRead));
    assert!(gw.allows(Permission::FsWrite));
    assert!(gw.allows(Permission::GitWrite));
    assert!(!gw.allows(Permission::Shell));
    assert!(!gw.allows(Permission::Network));
}

#[test]
fn extend_and_superset() {
    let mut p = Permissions::read();
    let q = Permissions::write();
    assert!(!p.is_superset_of(&q));
    p.extend_from(&q);
    assert!(p.is_superset_of(&q));
    assert!(p.is_superset_of(&Permissions::read()));
    assert!(Permissions::all().is_superset_of(&Permissions::shell()));
}

// --- ToolContext ---

#[test]
fn ctx_new_has_no_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    assert!(ctx.permissions().is_none());
}

#[test]
fn ctx_new_with_permissions_exposes_them() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new_with_permissions(dir.path(), Permissions::read()).unwrap();
    assert!(ctx.permissions().is_some());
    assert!(ctx.permissions().unwrap().allows(Permission::FsRead));
}

// --- Registry policy-check ---

#[tokio::test]
async fn execute_denied_without_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new_with_permissions(dir.path(), Permissions::none()).unwrap();
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let err = reg
        .execute("filesystem.tree", serde_json::json!({}), &ctx)
        .await
        .expect_err("must reject without FsRead");
    assert!(matches!(err, ToolError::PermissionDenied(_)));
}

#[tokio::test]
async fn execute_allowed_with_read() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new_with_permissions(dir.path(), Permissions::read()).unwrap();
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let out = reg
        .execute("filesystem.tree", serde_json::json!({}), &ctx)
        .await
        .expect("read permission must allow filesystem.tree");
    assert_eq!(out["schema_version"], 1);
}

#[tokio::test]
async fn execute_trusted_context_skips_policy() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(dir.path()).unwrap();
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let out = reg
        .execute("filesystem.tree", serde_json::json!({}), &ctx)
        .await
        .expect("trusted context must allow filesystem.tree");
    assert_eq!(out["schema_version"], 1);
}

#[tokio::test]
async fn execute_git_commit_denied_without_gitwrite() {
    let dir = tempfile::tempdir().unwrap();
    let _ = git2::Repository::init(dir.path()).unwrap();
    let ctx = ToolContext::new_with_permissions(dir.path(), Permissions::write()).unwrap();
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let err = reg
        .execute("git.commit", serde_json::json!({"message": "x"}), &ctx)
        .await
        .expect_err("must reject without GitWrite");
    assert!(matches!(err, ToolError::PermissionDenied(_)));
}

#[tokio::test]
async fn execute_git_commit_allowed_with_gitwrite() {
    let dir = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(dir.path()).unwrap();
    {
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Test User").unwrap();
        cfg.set_str("user.email", "test@example.com").unwrap();
    }
    let ctx = ToolContext::new_with_permissions(dir.path(), Permissions::git_write()).unwrap();
    let mut reg = ToolRegistry::new();
    register_default_tools(&mut reg);

    let out = reg
        .execute(
            "git.commit",
            serde_json::json!({"message": "x", "dry_run": true}),
            &ctx,
        )
        .await
        .expect("git.commit should pass permission gate with git_write()");
    assert_eq!(out["dry_run"], true);
    assert!(out["hash"].is_null());
}
