//! Filesystem discovery of skill directories.
//!
//! Discovery is intentionally conservative: no symlinks, bounded depth, hidden
//! directories skipped, and duplicate ids are rejected instead of silently merged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use routerai_errors::Result;

use crate::error::{invalid_manifest, load_failed};
use crate::manifest::SkillManifest;

/// Discovery settings.
#[derive(Debug, Clone)]
pub struct DiscoveryConfig {
    /// Root directories to scan.
    pub roots: Vec<PathBuf>,
    /// Maximum directory depth below each root.
    pub max_depth: usize,
    /// Maximum number of skills returned.
    pub max_skills: usize,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            max_depth: 4,
            max_skills: 1_000,
        }
    }
}

impl DiscoveryConfig {
    /// New config with roots.
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            roots: roots.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Bound recursion.
    pub fn with_max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }
}

/// A skill manifest plus the directory it came from.
#[derive(Debug, Clone)]
pub struct DiscoveredSkill {
    /// Parsed manifest.
    pub manifest: SkillManifest,
    /// Skill directory (resources are resolved relative to it).
    pub dir: PathBuf,
}

/// Discover all skills under the configured roots, dependency-independent.
pub async fn discover(config: &DiscoveryConfig) -> Result<Vec<DiscoveredSkill>> {
    let mut found: Vec<DiscoveredSkill> = Vec::new();
    let mut seen: HashMap<String, PathBuf> = HashMap::new();

    for root in &config.roots {
        let meta = tokio::fs::metadata(root)
            .await
            .map_err(|e| load_failed("discovery", format!("root {}: {e}", root.display())))?;
        if !meta.is_dir() {
            return Err(load_failed(
                "discovery",
                format!("root is not a directory: {}", root.display()),
            ));
        }

        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            if found.len() >= config.max_skills {
                tracing::warn!(limit = config.max_skills, "skill discovery limit reached");
                break;
            }

            if dir.join("skill.toml").is_file() {
                let manifest = SkillManifest::from_path(&dir.join("skill.toml")).await?;
                if let Some(existing) = seen.get(&manifest.id) {
                    return Err(invalid_manifest(format!(
                        "duplicate skill id `{}` in {} and {}",
                        manifest.id,
                        existing.display(),
                        dir.display()
                    )));
                }
                seen.insert(manifest.id.clone(), dir.clone());
                found.push(DiscoveredSkill { manifest, dir });
                // A skill directory is a leaf: nested skill.toml files would make
                // resource paths ambiguous.
                continue;
            }

            if depth >= config.max_depth {
                continue;
            }

            let mut entries = match tokio::fs::read_dir(&dir).await {
                Ok(entries) => entries,
                Err(e) => {
                    tracing::warn!(dir = %dir.display(), error = %e, "skipping unreadable skill directory");
                    continue;
                }
            };
            while let Some(entry) = entries
                .next_entry()
                .await
                .map_err(|e| load_failed("discovery", format!("{}: {e}", dir.display())))?
            {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') || name == "target" || name == "node_modules" {
                    continue;
                }
                let file_type = entry.file_type().await.map_err(|e| {
                    load_failed("discovery", format!("{}: {e}", entry.path().display()))
                })?;
                if file_type.is_dir() {
                    stack.push((entry.path(), depth + 1));
                }
            }
        }
    }

    found.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    Ok(found)
}

impl SkillManifest {
    /// Load and validate `<dir>/skill.toml`, resolving nothing else.
    pub async fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let raw = tokio::fs::read_to_string(path)
            .await
            .map_err(|e| invalid_manifest(format!("cannot read {}: {e}", path.display())))?;
        Self::from_toml(&raw)
    }

    /// Load a manifest from a skill directory.
    pub async fn from_dir(dir: impl AsRef<Path>) -> Result<Self> {
        Self::from_path(dir.as_ref().join("skill.toml")).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn write_skill(root: &Path, id: &str, extra: &str) {
        let dir = root.join(id);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(
            dir.join("skill.toml"),
            format!(
                "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\ninstructions = \"Do {id}\"\n{extra}"
            ),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn discovers_skills_and_skips_hidden_and_nested() {
        let root = std::env::temp_dir().join(format!("routerai-skills-{}", uuid_like()));
        let _ = tokio::fs::remove_dir_all(&root).await;
        tokio::fs::create_dir_all(&root).await.unwrap();
        write_skill(&root, "alpha", "").await;
        write_skill(&root.join("nested"), "beta", "").await;
        tokio::fs::create_dir_all(root.join(".hidden"))
            .await
            .unwrap();
        write_skill(&root.join(".hidden"), "hidden", "").await;

        let found = discover(&DiscoveryConfig::new([root.clone()]))
            .await
            .unwrap();
        let ids: Vec<_> = found.iter().map(|s| s.manifest.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "beta"]);

        tokio::fs::remove_dir_all(&root).await.unwrap();
    }

    #[tokio::test]
    async fn rejects_duplicate_ids() {
        let root = std::env::temp_dir().join(format!("routerai-skills-dup-{}", uuid_like()));
        let _ = tokio::fs::remove_dir_all(&root).await;
        write_skill(&root.join("a"), "same", "").await;
        write_skill(&root.join("b"), "same", "").await;
        let err = discover(&DiscoveryConfig::new([root.clone()]))
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::SkillInvalidManifest);
        assert!(err.message.contains("duplicate"));
        tokio::fs::remove_dir_all(&root).await.unwrap();
    }

    fn uuid_like() -> u128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    }
}
