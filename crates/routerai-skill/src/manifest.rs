//! `skill.toml` manifest and validation.

use std::path::{Component, Path};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use routerai_errors::Result;
use routerai_security::Permissions;

use crate::error::invalid_manifest;

/// Version of the skill contract implemented by this crate.
pub const SKILL_API_VERSION: u32 = 1;

fn default_api_version() -> u32 {
    SKILL_API_VERSION
}

fn default_instructions_file() -> String {
    "instructions.md".into()
}

/// A file attached to a skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillResource {
    /// Path relative to the skill directory.
    pub path: String,
    /// Optional human description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Load this resource into the prompt (default true). False means
    /// "available on demand" and is listed but not inlined.
    #[serde(default = "default_true")]
    pub inline: bool,
}

fn default_true() -> bool {
    true
}

/// Dependency on another skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDependency {
    /// Skill id.
    pub id: String,
    /// Semver requirement (defaults to `*`).
    #[serde(default = "any_version")]
    pub version: String,
    /// Optional dependencies are skipped when absent.
    #[serde(default)]
    pub optional: bool,
}

fn any_version() -> String {
    "*".into()
}

impl SkillDependency {
    /// Required dependency.
    pub fn required(id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            optional: false,
        }
    }
}

/// Declarative skill metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillManifest {
    /// Stable id (`code-review`, `finance.invoices`).
    pub id: String,
    /// Human name.
    pub name: String,
    /// Skill version (semver).
    pub version: String,
    /// Contract version; must equal [`SKILL_API_VERSION`].
    #[serde(default = "default_api_version")]
    pub api_version: u32,
    /// One-line summary.
    #[serde(default)]
    pub description: String,
    /// Natural-language situations where this skill applies. Used for scoring.
    #[serde(default)]
    pub when_to_use: Vec<String>,
    /// Keywords for discovery.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Inline instructions (alternative to `instructions_file`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// Markdown file with the instructions, relative to the skill directory.
    #[serde(default = "default_instructions_file")]
    pub instructions_file: String,
    /// Attached files.
    #[serde(default)]
    pub resources: Vec<SkillResource>,
    /// Tools this skill may use. Empty = inherit the agent's allow-list.
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// Permissions the skill requires from the agent.
    #[serde(default)]
    pub permissions: Permissions,
    /// Skill dependencies.
    #[serde(default)]
    pub dependencies: Vec<SkillDependency>,
    /// Optional model hint (`provider/model`) shown to the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_hint: Option<String>,
}

impl SkillManifest {
    /// Minimal in-memory skill.
    pub fn new(id: impl Into<String>, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            version: version.into(),
            api_version: SKILL_API_VERSION,
            description: String::new(),
            when_to_use: Vec::new(),
            tags: Vec::new(),
            instructions: None,
            instructions_file: default_instructions_file(),
            resources: Vec::new(),
            allowed_tools: Vec::new(),
            permissions: Permissions::none(),
            dependencies: Vec::new(),
            model_hint: None,
        }
    }

    /// Parse and validate TOML.
    pub fn from_toml(raw: &str) -> Result<Self> {
        let manifest: SkillManifest = toml::from_str(raw)
            .map_err(|e| invalid_manifest(format!("cannot parse skill manifest: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Parse version.
    pub fn parsed_version(&self) -> Result<Version> {
        Version::parse(&self.version)
            .map_err(|e| invalid_manifest(format!("invalid skill version `{}`: {e}", self.version)))
    }

    /// Validate ids, versions, resources and dependencies.
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.id, "skill")?;
        if self.name.trim().is_empty() {
            return Err(invalid_manifest("skill name must not be empty"));
        }
        self.parsed_version()?;
        if self.api_version != SKILL_API_VERSION {
            return Err(invalid_manifest(format!(
                "unsupported skill api_version {} (host supports {})",
                self.api_version, SKILL_API_VERSION
            )));
        }
        if self.instructions.is_none() && self.instructions_file.trim().is_empty() {
            return Err(invalid_manifest(
                "skill needs inline `instructions` or a non-empty `instructions_file`",
            ));
        }
        validate_relative_path(&self.instructions_file)?;
        for resource in &self.resources {
            validate_relative_path(&resource.path)?;
        }
        let mut seen = std::collections::HashSet::new();
        for dep in &self.dependencies {
            validate_id(&dep.id, "dependency")?;
            VersionReq::parse(&dep.version).map_err(|e| {
                invalid_manifest(format!(
                    "invalid dependency version `{}` for `{}`: {e}",
                    dep.version, dep.id
                ))
            })?;
            if dep.id == self.id {
                return Err(invalid_manifest("skill cannot depend on itself"));
            }
            if !seen.insert(dep.id.as_str()) {
                return Err(invalid_manifest(format!(
                    "duplicate dependency `{}`",
                    dep.id
                )));
            }
        }
        Ok(())
    }

    /// Instructions file is meaningful only when inline instructions are absent.
    pub fn needs_instructions_file(&self) -> bool {
        self.instructions.is_none()
    }
}

fn validate_relative_path(raw: &str) -> Result<()> {
    let path = Path::new(raw);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(invalid_manifest(format!(
            "path `{raw}` must be relative and must not contain `..`"
        )));
    }
    Ok(())
}

fn validate_id(id: &str, kind: &str) -> Result<()> {
    let valid_len = (1..=128).contains(&id.len());
    let valid_chars = id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
    let clean_edges = !id.starts_with(['-', '_', '.']) && !id.ends_with(['-', '_', '.']);
    if valid_len && valid_chars && clean_edges {
        Ok(())
    } else {
        Err(invalid_manifest(format!(
            "invalid {kind} id `{id}`: use 1-128 lowercase latin letters, digits, '-', '_' or '.'"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
id = "code-review"
name = "Code review"
version = "1.2.0"
description = "Review a diff for correctness and security"
when_to_use = ["review a pull request", "find bugs in a patch"]
tags = ["review", "rust", "security"]
instructions_file = "instructions.md"
allowed_tools = ["filesystem.read", "git.diff"]
dependencies = [{ id = "baseline", version = "^1" }]

[permissions]
allow = ["fs_read"]
"#;

    #[test]
    fn parses_valid_manifest() {
        let manifest = SkillManifest::from_toml(SAMPLE).unwrap();
        assert_eq!(manifest.id, "code-review");
        assert!(manifest
            .permissions
            .allows(routerai_security::Permission::FsRead));
        assert_eq!(manifest.allowed_tools.len(), 2);
        assert_eq!(manifest.dependencies.len(), 1);
    }

    #[test]
    fn rejects_path_traversal() {
        let mut m = SkillManifest::new("safe", "Safe", "1.0.0");
        m.instructions = Some("x".into());
        m.resources = vec![SkillResource {
            path: "../secret".into(),
            description: None,
            inline: true,
        }];
        assert!(m.validate().is_err());
        m.resources.clear();
        m.instructions_file = "/etc/passwd".into();
        assert!(m.validate().is_err());
    }

    #[test]
    fn rejects_self_dependency_and_bad_version() {
        let mut m = SkillManifest::new("safe", "Safe", "1.0.0");
        m.instructions = Some("x".into());
        m.dependencies = vec![SkillDependency::required("safe", "^1")];
        assert!(m.validate().is_err());
        m.dependencies.clear();
        m.version = "v1".into();
        assert!(m.validate().is_err());
    }
}
