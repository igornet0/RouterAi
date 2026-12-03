//! Integration coverage for the plugin and skill extension points.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use routerai::{
    published_agent, Permission, Permissions, Plugin, PluginCallContext, PluginFactory,
    PluginManifest, PluginToolContribution, PluginToolHandler, RouterRuntime, SecurityPolicy,
    SkillLoadLimits, SkillManifest, SkillRegistry, UnifiedError,
};

struct EchoTool;

#[async_trait]
impl PluginToolHandler for EchoTool {
    async fn call(&self, _ctx: &PluginCallContext, input: Value) -> Result<Value, UnifiedError> {
        Ok(json!({ "plugin_echo": input }))
    }
}

struct DemoPlugin {
    manifest: PluginManifest,
}

#[async_trait]
impl Plugin for DemoPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn tools(&self) -> Vec<PluginToolContribution> {
        vec![PluginToolContribution {
            id: "demo.echo".into(),
            name: "Demo echo".into(),
            description: "Echo input from a plugin".into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            permissions: Permissions::none(),
            handler: Arc::new(EchoTool),
        }]
    }
}

struct DemoFactory {
    manifest: PluginManifest,
}

#[async_trait]
impl PluginFactory for DemoFactory {
    async fn create(
        &self,
        _manifest: Arc<PluginManifest>,
    ) -> Result<Box<dyn Plugin>, UnifiedError> {
        Ok(Box::new(DemoPlugin {
            manifest: self.manifest.clone(),
        }))
    }
}

#[tokio::test]
async fn plugin_tools_follow_lifecycle_without_core_changes() {
    let manifest = PluginManifest::new("demo.tools", "Demo tools", "1.0.0");
    let factory = Arc::new(DemoFactory {
        manifest: manifest.clone(),
    });

    let runtime = RouterRuntime::builder()
        .security_policy(SecurityPolicy::trusted())
        .plugin(manifest, factory)
        .autostart_plugins(true)
        .build()
        .await
        .unwrap();

    let mut agent = routerai::Agent::new("plugin-agent", "use tools");
    agent.tools = vec!["demo.echo".into()];
    agent.permissions = Permissions::from_iter([Permission::Ai]);

    let out = runtime
        .tools()
        .execute_for_agent("demo.echo", json!({ "x": 1 }), &agent)
        .await
        .unwrap();
    assert_eq!(out["plugin_echo"]["x"], 1);

    // The definition is visible to the model-facing tool list.
    assert!(runtime
        .tools()
        .list()
        .await
        .iter()
        .any(|tool| tool.id == "demo.echo"));

    runtime.plugins().stop("demo.tools").await.unwrap();
    let err = runtime
        .tools()
        .execute_for_agent("demo.echo", json!({}), &agent)
        .await
        .unwrap_err();
    assert_eq!(err.code, routerai::ErrorCode::NotFound);

    runtime.plugins().start("demo.tools").await.unwrap();
    assert!(runtime
        .tools()
        .execute_for_agent("demo.echo", json!({ "y": 2 }), &agent)
        .await
        .is_ok());
}

async fn write_skill(root: &std::path::Path) -> PathBuf {
    let dir = root.join("review");
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(
        dir.join("skill.toml"),
        r#"
id = "review"
name = "Review"
version = "1.0.0"
description = "Review code changes"
when_to_use = ["review a pull request"]
tags = ["review", "rust"]
instructions_file = "instructions.md"
allowed_tools = ["json.echo"]
[permissions]
allow = ["ai", "event_emit"]
"#,
    )
    .await
    .unwrap();
    tokio::fs::write(
        dir.join("instructions.md"),
        "Always check for panics before answering.",
    )
    .await
    .unwrap();
    dir
}

#[tokio::test]
async fn skills_are_discovered_selected_and_injected() {
    let root = std::env::temp_dir().join(format!(
        "routerai-ext-skill-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    tokio::fs::create_dir_all(&root).await.unwrap();
    let dir = write_skill(&root).await;

    let runtime = RouterRuntime::builder()
        .discover_skills(&root)
        .build()
        .await
        .unwrap();

    let mut agent = published_agent("reviewer", "You are a reviewer.");
    agent.tools = vec!["json.echo".into(), "web.search".into()];
    agent.auto_select_skill = true;
    agent.skills = vec!["review".into()];
    let id = agent.id.clone();
    runtime.upsert_agent(agent).await.unwrap();

    let (activation, notes) = runtime
        .plan_skill(
            &runtime.agents().get(&id).await.unwrap(),
            &json!({ "message": "please review my rust pull request" }),
        )
        .await
        .unwrap();
    let activation = activation.expect("skill should be selected");
    assert_eq!(activation.skill_id, "review");
    assert_eq!(activation.tools, vec!["json.echo"]);
    assert!(activation.prompt.contains("Always check for panics"));
    assert!(!notes.is_empty());

    // End-to-end through the runtime: no AiClient, so the run is a stub, but the
    // activation step is visible in the trace.
    let run = runtime
        .start_run(&id, json!({ "message": "review a pull request" }), None)
        .await
        .unwrap();
    assert!(run
        .steps
        .iter()
        .any(|step| step.summary.contains("skill `review` activated")));

    // Metadata from the manifest is visible to the registry.
    assert_eq!(runtime.skills().list().await.len(), 1);
    let entry = runtime.skills().get("review").await.unwrap();
    assert_eq!(entry.dir.as_deref(), Some(dir.as_path()));

    tokio::fs::remove_dir_all(&root).await.unwrap();
}

#[tokio::test]
async fn explicit_skill_without_permissions_fails_the_run() {
    let mut manifest = SkillManifest::new("networked", "Networked", "1.0.0");
    manifest.instructions = Some("use the network".into());
    manifest.permissions = Permissions::from_iter([Permission::Network]);

    let mut agent = routerai::Agent::new("agent", "x");
    agent.skills = vec!["networked".into()];
    // Agent has no Network permission.
    let runtime = RouterRuntime::builder().build().await.unwrap();
    runtime
        .skills()
        .register(manifest.clone(), None)
        .await
        .unwrap();
    let err = runtime
        .plan_skill(&agent, &json!({ "message": "go" }))
        .await
        .unwrap_err();
    assert_eq!(err.code, routerai::ErrorCode::SkillPermissionDenied);

    // Keep the activation API covered directly as well.
    let registry = SkillRegistry::new();
    registry.register(manifest, None).await.unwrap();
    let err = registry
        .activate(
            "networked",
            routerai_skill::ActivationContext {
                agent_tools: &[],
                agent_permissions: &agent.permissions,
            },
            &SkillLoadLimits::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, routerai::ErrorCode::SkillPermissionDenied);
}
