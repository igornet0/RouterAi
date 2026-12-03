//! Plugin manifest (`plugin.toml`) and validation.

use std::path::Path;

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use routerai_errors::Result;
use routerai_security::Permissions;

use crate::error::invalid_manifest;

/// Version of the plugin contract implemented by this crate.
pub const PLUGIN_API_VERSION: u32 = 1;

fn default_api_version() -> u32 {
    PLUGIN_API_VERSION
}

/// A dependency on another plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDependency {
    /// Dependency plugin id.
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

impl PluginDependency {
    /// New required dependency.
    pub fn required(id: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            optional: false,
        }
    }

    fn validate(&self) -> Result<()> {
        validate_id(&self.id, "dependency")?;
        VersionReq::parse(&self.version).map_err(|e| {
            invalid_manifest(format!(
                "invalid dependency version `{}`: {e}",
                self.version
            ))
        })?;
        Ok(())
    }
}

/// Declarative plugin metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    /// Stable plugin id (`com.example.tools`).
    pub id: String,
    /// Human name.
    pub name: String,
    /// Plugin version (semver).
    pub version: String,
    /// Contract version; must equal [`PLUGIN_API_VERSION`].
    #[serde(default = "default_api_version")]
    pub api_version: u32,
    /// Short description.
    #[serde(default)]
    pub description: String,
    /// Author / vendor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Homepage or repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Free-form capability labels used for discovery/diagnostics.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Permissions requested from the host.
    #[serde(default)]
    pub permissions: Permissions,
    /// Plugin dependencies.
    #[serde(default)]
    pub dependencies: Vec<PluginDependency>,
}

impl PluginManifest {
    /// Create a minimal manifest.
    pub fn new(id: impl Into<String>, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            version: version.into(),
            api_version: PLUGIN_API_VERSION,
            description: String::new(),
            author: None,
            homepage: None,
            capabilities: Vec::new(),
            permissions: Permissions::none(),
            dependencies: Vec::new(),
        }
    }

    /// Parse and validate a manifest from TOML.
    pub fn from_toml(raw: &str) -> Result<Self> {
        let manifest: PluginManifest = toml::from_str(raw)
            .map_err(|e| invalid_manifest(format!("cannot parse plugin manifest: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Load and validate `plugin.toml`.
    pub async fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let raw = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| invalid_manifest(format!("cannot read {}: {e}", path.display())))?;
        Self::from_toml(&raw)
    }

    /// Parsed version.
    pub fn parsed_version(&self) -> Result<Version> {
        Version::parse(&self.version).map_err(|e| {
            invalid_manifest(format!("invalid plugin version `{}`: {e}", self.version))
        })
    }

    /// Validate id, versions, API compatibility and dependencies.
    pub fn validate(&self) -> Result<()> {
        validate_id(&self.id, "plugin")?;
        if self.name.trim().is_empty() {
            return Err(invalid_manifest("plugin name must not be empty"));
        }
        self.parsed_version()?;
        if self.api_version != PLUGIN_API_VERSION {
            return Err(invalid_manifest(format!(
                "unsupported plugin api_version {} (host supports {})",
                self.api_version, PLUGIN_API_VERSION
            )));
        }
        for dep in &self.dependencies {
            dep.validate()?;
            if dep.id == self.id {
                return Err(invalid_manifest("plugin cannot depend on itself"));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for dep in &self.dependencies {
            if !seen.insert(dep.id.as_str()) {
                return Err(invalid_manifest(format!(
                    "duplicate dependency `{}`",
                    dep.id
                )));
            }
        }
        Ok(())
    }

    /// Does `version` satisfy dependency's requirement?
    pub fn dependency_satisfied(&self, dep: &PluginDependency, version: &Version) -> bool {
        VersionReq::parse(&dep.version).is_ok_and(|req| req.matches(version))
    }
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
id = "com.example.tools"
name = "Example tools"
version = "1.2.3"
description = "Adds example tools"
capabilities = ["tools"]
dependencies = [{ id = "com.example.base", version = "^0.2" }]

[permissions]
allow = ["network", "event_emit"]
"#;

    #[test]
    fn parses_and_validates_manifest() {
        let manifest = PluginManifest::from_toml(SAMPLE).unwrap();
        assert_eq!(manifest.id, "com.example.tools");
        assert!(manifest
            .permissions
            .allows(routerai_security::Permission::Network));
        assert_eq!(manifest.dependencies.len(), 1);
        assert_eq!(manifest.parsed_version().unwrap().major, 1);
    }

    #[test]
    fn rejects_bad_ids_and_versions() {
        let mut manifest = PluginManifest::new("Bad Id", "x", "1.0.0");
        assert!(manifest.validate().is_err());
        manifest.id = "good.id".into();
        manifest.version = "not-semver".into();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn rejects_unsupported_api_and_cycles() {
        let mut manifest = PluginManifest::new("test.plugin", "x", "1.0.0");
        manifest.api_version = 999;
        assert!(manifest.validate().is_err());
        manifest.api_version = PLUGIN_API_VERSION;
        manifest.dependencies = vec![PluginDependency::required("test.plugin", "^1")];
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn dependency_version_req_works() {
        let manifest = PluginManifest::from_toml(SAMPLE).unwrap();
        let dep = &manifest.dependencies[0];
        assert!(manifest.dependency_satisfied(dep, &Version::new(0, 2, 9)));
        assert!(!manifest.dependency_satisfied(dep, &Version::new(0, 3, 0)));
    }
}
