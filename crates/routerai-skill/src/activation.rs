//! Skill activation: bound resource loading, permission/tool checks, prompt rendering.

use std::path::Path;

use serde::{Deserialize, Serialize};

use routerai_errors::Result;
use routerai_security::Permissions;

use crate::error::{load_failed, permission_denied};
use crate::registry::SkillRegistry;

/// Load limits for instructions and attached resources.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillLoadLimits {
    /// Maximum instructions bytes per skill.
    pub max_instructions_bytes: usize,
    /// Maximum bytes per resource.
    pub max_resource_bytes: usize,
    /// Maximum total resource bytes across the activation chain.
    pub max_total_bytes: usize,
    /// Maximum inline resources across the chain.
    pub max_resources: usize,
}

impl Default for SkillLoadLimits {
    fn default() -> Self {
        Self {
            max_instructions_bytes: 64 * 1024,
            max_resource_bytes: 128 * 1024,
            max_total_bytes: 512 * 1024,
            max_resources: 32,
        }
    }
}

/// Agent-side context checked at activation time.
#[derive(Debug, Clone, Copy)]
pub struct ActivationContext<'a> {
    /// Tool ids the agent may call (effective inside this run).
    pub agent_tools: &'a [String],
    /// Permissions granted to the agent.
    pub agent_permissions: &'a Permissions,
}

/// An inlined resource.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedResource {
    /// Owning skill id.
    pub skill_id: String,
    /// Relative path.
    pub path: String,
    /// File content.
    pub content: String,
    /// Shown to the model but not guaranteed complete if truncated.
    pub truncated: bool,
}

/// Result of activating one skill plus its dependency chain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillActivation {
    /// Primary skill id.
    pub skill_id: String,
    /// Dependency-first chain, including the primary skill.
    pub chain: Vec<String>,
    /// Combined instructions (primary last).
    pub instructions: String,
    /// Inlined resources.
    pub resources: Vec<LoadedResource>,
    /// Effective tool allow-list for the run.
    pub tools: Vec<String>,
    /// Permissions required by the chain (already verified against the agent).
    pub permissions: Permissions,
    /// Ready-to-inject system prompt section.
    pub prompt: String,
}

impl SkillRegistry {
    /// Activate a skill for an agent: dependency chain, permission check, tool
    /// intersection, bounded instruction/resource loading.
    pub async fn activate(
        &self,
        id: &str,
        ctx: ActivationContext<'_>,
        limits: &SkillLoadLimits,
    ) -> Result<SkillActivation> {
        let chain = self.dependency_order(id).await?;
        let mut tools: Vec<String> = ctx.agent_tools.to_vec();
        let mut required = Permissions::none();
        let mut instructions = String::new();
        let mut resources = Vec::new();
        let mut total_bytes = 0usize;

        for skill_id in &chain {
            let entry = self
                .get(skill_id)
                .await
                .ok_or_else(|| load_failed(skill_id, "disappeared from registry"))?;
            let manifest = &entry.manifest;

            let missing = manifest.permissions.missing_from(ctx.agent_permissions);
            if !missing.is_empty() {
                return Err(permission_denied(format!(
                    "skill `{skill_id}` requires {:?}, not granted to agent",
                    missing
                )));
            }
            for permission in &manifest.permissions.allow {
                required.insert(*permission);
            }

            if !manifest.allowed_tools.is_empty() {
                tools.retain(|tool| manifest.allowed_tools.iter().any(|allowed| allowed == tool));
            }

            let text = if let Some(inline) = &manifest.instructions {
                if inline.len() > limits.max_instructions_bytes {
                    return Err(load_failed(
                        skill_id,
                        format!(
                            "inline instructions are {} bytes (limit {})",
                            inline.len(),
                            limits.max_instructions_bytes
                        ),
                    ));
                }
                inline.clone()
            } else {
                let dir = entry.dir.as_ref().ok_or_else(|| {
                    load_failed(skill_id, "compiled-in skill has no instructions")
                })?;
                read_bounded(
                    skill_id,
                    &dir.join(&manifest.instructions_file),
                    dir,
                    limits.max_instructions_bytes,
                )
                .await?
                .0
            };

            if !instructions.is_empty() {
                instructions.push_str("\n\n---\n\n");
            }
            instructions.push_str(&format!(
                "# Skill: {} ({})\n\n{}",
                manifest.name, manifest.id, text
            ));

            for resource in manifest.resources.iter().filter(|r| r.inline) {
                if resources.len() >= limits.max_resources {
                    return Err(load_failed(
                        skill_id,
                        format!("resource count exceeds {}", limits.max_resources),
                    ));
                }
                let dir = entry.dir.as_ref().ok_or_else(|| {
                    load_failed(skill_id, "compiled-in skill cannot inline resources")
                })?;
                let (content, truncated) = read_bounded(
                    skill_id,
                    &dir.join(&resource.path),
                    dir,
                    limits.max_resource_bytes,
                )
                .await?;
                total_bytes = total_bytes.saturating_add(content.len());
                if total_bytes > limits.max_total_bytes {
                    return Err(load_failed(
                        skill_id,
                        format!("total resources exceed {} bytes", limits.max_total_bytes),
                    ));
                }
                resources.push(LoadedResource {
                    skill_id: skill_id.clone(),
                    path: resource.path.clone(),
                    content,
                    truncated,
                });
            }
        }

        let prompt = render_prompt(id, &chain, &instructions, &resources);
        let primary = self
            .get(id)
            .await
            .ok_or_else(|| load_failed(id, "disappeared from registry"))?;
        Ok(SkillActivation {
            skill_id: primary.manifest.id.clone(),
            chain,
            instructions,
            resources,
            tools,
            permissions: required,
            prompt,
        })
    }
}

async fn read_bounded(
    skill_id: &str,
    path: &Path,
    root: &Path,
    limit: usize,
) -> Result<(String, bool)> {
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|e| load_failed(skill_id, format!("{}: {e}", root.display())))?;
    let canonical = tokio::fs::canonicalize(path)
        .await
        .map_err(|e| load_failed(skill_id, format!("{}: {e}", path.display())))?;
    if !canonical.starts_with(&canonical_root) {
        return Err(load_failed(
            skill_id,
            format!("resource escapes skill directory: {}", path.display()),
        ));
    }

    let meta = tokio::fs::metadata(&canonical)
        .await
        .map_err(|e| load_failed(skill_id, format!("{}: {e}", canonical.display())))?;
    let truncated = meta.len() as usize > limit;
    let mut bytes = tokio::fs::read(&canonical)
        .await
        .map_err(|e| load_failed(skill_id, format!("{}: {e}", canonical.display())))?;
    if truncated {
        bytes.truncate(limit);
    }
    let content = String::from_utf8_lossy(&bytes).into_owned();
    Ok((content, truncated))
}

/// Render the activation as a stable system-prompt section.
pub fn render_prompt(
    primary_id: &str,
    chain: &[String],
    instructions: &str,
    resources: &[LoadedResource],
) -> String {
    let mut out = String::new();
    out.push_str("# Active skill\n\n");
    out.push_str(&format!("Primary skill: `{primary_id}`.\n"));
    if chain.len() > 1 {
        out.push_str(&format!(
            "Applied skills (dependency order): {}.\n",
            chain.join(" -> ")
        ));
    }
    out.push_str("\nFollow the skill instructions below for this task. They take precedence over generic habits, but never over platform safety and permission rules.\n\n");
    out.push_str(instructions);
    if !resources.is_empty() {
        out.push_str("\n\n## Attached resources\n");
        for resource in resources {
            out.push_str(&format!(
                "\n### {} (from {})\n\n```\n{}\n```\n",
                resource.path, resource.skill_id, resource.content
            ));
            if resource.truncated {
                out.push_str("\n_Resource was truncated by the host._\n");
            }
        }
    }
    out
}

/// Convenience: build a context from owned values (avoids lifetime juggling in callers).
pub fn context<'a>(tools: &'a [String], permissions: &'a Permissions) -> ActivationContext<'a> {
    ActivationContext {
        agent_tools: tools,
        agent_permissions: permissions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use routerai_security::Permission;
    use std::path::PathBuf;

    async fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "routerai-skill-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        tokio::fs::create_dir_all(&root).await.unwrap();
        root
    }

    #[tokio::test]
    async fn activates_with_tool_intersection_and_resources() {
        let root = temp_root("activate").await;
        tokio::fs::create_dir_all(root.join("code-review"))
            .await
            .unwrap();
        tokio::fs::write(root.join("code-review/instructions.md"), "Review the diff.")
            .await
            .unwrap();
        tokio::fs::write(root.join("code-review/checklist.md"), "- no panics")
            .await
            .unwrap();
        let manifest = crate::manifest::SkillManifest::from_toml(
            r#"
id = "code-review"
name = "Code review"
version = "1.0.0"
instructions_file = "instructions.md"
allowed_tools = ["filesystem.read", "git.diff"]
resources = [{ path = "checklist.md" }]
[permissions]
allow = ["fs_read"]
"#,
        )
        .unwrap();
        let registry = SkillRegistry::new();
        registry
            .register(manifest, Some(root.join("code-review")))
            .await
            .unwrap();

        let agent_tools = vec!["filesystem.read".to_string(), "shell.exec".to_string()];
        let perms = Permissions::from_iter([Permission::FsRead]);
        let activation = registry
            .activate(
                "code-review",
                ActivationContext {
                    agent_tools: &agent_tools,
                    agent_permissions: &perms,
                },
                &SkillLoadLimits::default(),
            )
            .await
            .unwrap();

        assert_eq!(activation.tools, vec!["filesystem.read"]);
        assert!(activation.prompt.contains("Review the diff."));
        assert!(activation.prompt.contains("- no panics"));
        assert_eq!(activation.resources.len(), 1);
        tokio::fs::remove_dir_all(&root).await.unwrap();
    }

    #[tokio::test]
    async fn permission_gap_is_rejected() {
        let registry = SkillRegistry::new();
        let mut manifest = crate::manifest::SkillManifest::new("net", "Net", "1.0.0");
        manifest.instructions = Some("call the network".into());
        manifest.permissions = Permissions::from_iter([Permission::Network]);
        registry.register(manifest, None).await.unwrap();
        let tools: Vec<String> = vec![];
        let perms = Permissions::none();
        let err = registry
            .activate(
                "net",
                ActivationContext {
                    agent_tools: &tools,
                    agent_permissions: &perms,
                },
                &SkillLoadLimits::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::SkillPermissionDenied);
    }

    #[tokio::test]
    async fn instructions_size_limit_is_enforced() {
        let registry = SkillRegistry::new();
        let mut manifest = crate::manifest::SkillManifest::new("big", "Big", "1.0.0");
        manifest.instructions = Some("x".repeat(100));
        registry.register(manifest, None).await.unwrap();
        let limits = SkillLoadLimits {
            max_instructions_bytes: 10,
            ..SkillLoadLimits::default()
        };
        let err = registry
            .activate(
                "big",
                ActivationContext {
                    agent_tools: &[],
                    agent_permissions: &Permissions::none(),
                },
                &limits,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::SkillLoadFailed);
    }

    #[tokio::test]
    async fn missing_resource_is_reported() {
        let root = temp_root("missing").await;
        tokio::fs::create_dir_all(root.join("s")).await.unwrap();
        tokio::fs::write(root.join("s/instructions.md"), "x")
            .await
            .unwrap();
        let manifest = crate::manifest::SkillManifest::from_toml(
            r#"
id = "s"
name = "S"
version = "1.0.0"
resources = [{ path = "nope.md" }]
"#,
        )
        .unwrap();
        let registry = SkillRegistry::new();
        registry
            .register(manifest, Some(root.join("s")))
            .await
            .unwrap();
        let err = registry
            .activate(
                "s",
                ActivationContext {
                    agent_tools: &[],
                    agent_permissions: &Permissions::none(),
                },
                &SkillLoadLimits::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::SkillLoadFailed);
        tokio::fs::remove_dir_all(&root).await.unwrap();
    }
}
