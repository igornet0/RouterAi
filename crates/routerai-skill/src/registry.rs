//! Skill registry, keyword selection and dependency ordering.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use semver::VersionReq;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use routerai_errors::Result;

use crate::discovery::DiscoveredSkill;
use crate::error::{dependency_failed, invalid_manifest, not_found};
use crate::manifest::SkillManifest;

/// A registered skill.
#[derive(Debug, Clone)]
pub struct SkillEntry {
    /// Manifest.
    pub manifest: Arc<SkillManifest>,
    /// Directory used to resolve resources (absent for compiled-in skills).
    pub dir: Option<PathBuf>,
    /// Disabled skills are not selectable.
    pub enabled: bool,
}

/// Selection request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillQuery {
    /// Task text (usually the run input).
    pub text: String,
    /// Tools the current agent may use; used for compatibility scoring.
    #[serde(default)]
    pub available_tools: Vec<String>,
    /// Maximum results.
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Include disabled skills (operator views).
    #[serde(default)]
    pub include_disabled: bool,
}

fn default_limit() -> usize {
    5
}

impl SkillQuery {
    /// Query for a task.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            available_tools: Vec::new(),
            limit: default_limit(),
            include_disabled: false,
        }
    }
}

/// One scored candidate.
#[derive(Debug, Clone)]
pub struct SkillSelection {
    /// Skill entry.
    pub skill: SkillEntry,
    /// Score (higher is better).
    pub score: u32,
    /// Human-readable reasons for the score.
    pub reasons: Vec<String>,
}

/// In-memory skill registry.
#[derive(Default)]
pub struct SkillRegistry {
    skills: RwLock<HashMap<String, SkillEntry>>,
}

impl SkillRegistry {
    /// Empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register one skill. Rejects duplicates and invalid manifests.
    pub async fn register(
        &self,
        manifest: SkillManifest,
        dir: Option<PathBuf>,
    ) -> Result<SkillEntry> {
        manifest.validate()?;
        let mut skills = self.skills.write().await;
        if skills.contains_key(&manifest.id) {
            return Err(invalid_manifest(format!(
                "skill `{}` is already registered",
                manifest.id
            )));
        }
        let entry = SkillEntry {
            manifest: Arc::new(manifest),
            dir,
            enabled: true,
        };
        skills.insert(entry.manifest.id.clone(), entry.clone());
        Ok(entry)
    }

    /// Register everything returned by discovery.
    pub async fn register_discovered(&self, skills: Vec<DiscoveredSkill>) -> Result<usize> {
        let mut count = 0;
        for skill in skills {
            self.register(skill.manifest, Some(skill.dir)).await?;
            count += 1;
        }
        Ok(count)
    }

    /// Remove a skill. Refuses while another registered skill depends on it.
    pub async fn remove(&self, id: &str) -> Result<()> {
        let mut skills = self.skills.write().await;
        if !skills.contains_key(id) {
            return Err(not_found(id));
        }
        let dependents: Vec<String> = skills
            .values()
            .filter(|s| s.manifest.dependencies.iter().any(|d| d.id == id))
            .map(|s| s.manifest.id.clone())
            .collect();
        if !dependents.is_empty() {
            return Err(invalid_manifest(format!(
                "cannot remove `{id}`: dependents {dependents:?}"
            )));
        }
        skills.remove(id);
        Ok(())
    }

    /// Get one skill.
    pub async fn get(&self, id: &str) -> Option<SkillEntry> {
        self.skills.read().await.get(id).cloned()
    }

    /// All skills sorted by id.
    pub async fn list(&self) -> Vec<SkillEntry> {
        let mut out: Vec<_> = self.skills.read().await.values().cloned().collect();
        out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
        out
    }

    /// Enable or disable a skill.
    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<()> {
        let mut skills = self.skills.write().await;
        let entry = skills.get_mut(id).ok_or_else(|| not_found(id))?;
        entry.enabled = enabled;
        Ok(())
    }

    /// Score and select skills for a task.
    pub async fn search(&self, query: &SkillQuery) -> Vec<SkillSelection> {
        let skills = self.skills.read().await;
        let tokens = tokenize(&query.text);
        let mut out: Vec<SkillSelection> = skills
            .values()
            .filter(|entry| query.include_disabled || entry.enabled)
            .map(|entry| score(entry, query, &tokens))
            .filter(|selection| selection.score > 0 || query.text.trim().is_empty())
            .collect();
        out.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.skill.manifest.id.cmp(&b.skill.manifest.id))
        });
        out.truncate(query.limit.max(1));
        out
    }

    /// Resolve a skill and its required dependencies, dependency-first.
    /// All skills in the chain must be enabled.
    pub async fn dependency_order(&self, id: &str) -> Result<Vec<String>> {
        let skills = self.skills.read().await;
        if !skills.contains_key(id) {
            return Err(not_found(id));
        }
        let mut marks: HashMap<String, u8> = HashMap::new();
        let mut stack = Vec::new();
        let mut order = Vec::new();
        visit(&skills, id, &mut marks, &mut stack, &mut order)?;
        Ok(order)
    }
}

fn visit(
    skills: &HashMap<String, SkillEntry>,
    id: &str,
    marks: &mut HashMap<String, u8>,
    stack: &mut Vec<String>,
    order: &mut Vec<String>,
) -> Result<()> {
    match marks.get(id).copied() {
        Some(2) => return Ok(()),
        Some(1) => {
            stack.push(id.to_string());
            return Err(dependency_failed(format!(
                "skill dependency cycle: {}",
                stack.join(" -> ")
            )));
        }
        _ => {}
    }
    marks.insert(id.to_string(), 1);
    stack.push(id.to_string());

    let entry = skills.get(id).ok_or_else(|| not_found(id))?;
    if !entry.enabled {
        return Err(dependency_failed(format!("skill `{id}` is disabled")));
    }
    for dep in &entry.manifest.dependencies {
        match skills.get(&dep.id) {
            Some(dep_entry) => {
                if !dep_entry.enabled {
                    return Err(dependency_failed(format!(
                        "skill `{id}` depends on disabled skill `{}`",
                        dep.id
                    )));
                }
                let version = dep_entry.manifest.parsed_version()?;
                let req = VersionReq::parse(&dep.version).map_err(|e| {
                    dependency_failed(format!(
                        "invalid version requirement `{}` for `{}`: {e}",
                        dep.version, dep.id
                    ))
                })?;
                if !req.matches(&version) {
                    return Err(dependency_failed(format!(
                        "skill `{id}` requires `{}` {req}, but {version} is registered",
                        dep.id
                    )));
                }
                visit(skills, &dep.id, marks, stack, order)?;
            }
            None if dep.optional => {}
            None => {
                return Err(dependency_failed(format!(
                    "skill `{id}` requires missing skill `{}`",
                    dep.id
                )))
            }
        }
    }

    stack.pop();
    marks.insert(id.to_string(), 2);
    order.push(id.to_string());
    Ok(())
}

fn score(entry: &SkillEntry, query: &SkillQuery, tokens: &[String]) -> SkillSelection {
    let m = &entry.manifest;
    let mut score = 0u32;
    let mut reasons = Vec::new();

    let needle = query.text.trim().to_lowercase();
    if !needle.is_empty() {
        if m.id.to_lowercase() == needle {
            score += 100;
            reasons.push("exact id match".into());
        } else if needle.contains(&m.id.to_lowercase()) {
            score += 35;
            reasons.push("id mentioned".into());
        }
        if m.name.to_lowercase().contains(&needle) {
            score += 30;
            reasons.push("name matches task".into());
        }
        for phrase in &m.when_to_use {
            if phrase.to_lowercase().contains(&needle) {
                score += 50;
                reasons.push("when_to_use matches task".into());
                break;
            }
        }
    }

    let mut tag_hits = 0u32;
    for token in tokens {
        if m.tags.iter().any(|tag| tag.to_lowercase() == *token) {
            tag_hits += 1;
        }
    }
    if tag_hits > 0 {
        score += (tag_hits * 20).min(60);
        reasons.push(format!("{tag_hits} tag hit(s)"));
    }

    let mut phrase_hits = 0u32;
    for token in tokens {
        if m.when_to_use
            .iter()
            .any(|phrase| tokenize(phrase).iter().any(|t| t == token))
        {
            phrase_hits += 1;
        }
    }
    if phrase_hits > 0 {
        score += (phrase_hits * 8).min(40);
        reasons.push(format!("{phrase_hits} when_to_use token(s)"));
    }

    let mut description_hits = 0u32;
    for token in tokens {
        if m.description.to_lowercase().contains(token) {
            description_hits += 1;
        }
    }
    if description_hits > 0 {
        score += (description_hits * 5).min(20);
        reasons.push(format!("{description_hits} description token(s)"));
    }

    if !m.allowed_tools.is_empty() && !query.available_tools.is_empty() {
        let allowed: HashSet<&str> = m.allowed_tools.iter().map(String::as_str).collect();
        let available: HashSet<&str> = query.available_tools.iter().map(String::as_str).collect();
        let usable = allowed.intersection(&available).count();
        if usable == allowed.len() {
            score += 15;
            reasons.push("all skill tools available".into());
        } else if usable > 0 {
            score += 5;
            reasons.push(format!("{usable}/{} skill tools available", allowed.len()));
        } else {
            reasons.push("no skill tools available".into());
        }
    }

    SkillSelection {
        skill: entry.clone(),
        score,
        reasons,
    }
}

fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|t| !t.is_empty())
    {
        let token = raw.to_lowercase();
        if token.chars().count() >= 2 && !out.contains(&token) {
            out.push(token);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use routerai_security::Permissions;

    fn manifest(id: &str, tags: &[&str], when: &[&str], tools: &[&str]) -> SkillManifest {
        let mut m = SkillManifest::new(id, id, "1.0.0");
        m.instructions = Some(format!("instructions for {id}"));
        m.description = format!("{id} skill");
        m.tags = tags.iter().map(|s| s.to_string()).collect();
        m.when_to_use = when.iter().map(|s| s.to_string()).collect();
        m.allowed_tools = tools.iter().map(|s| s.to_string()).collect();
        m
    }

    #[tokio::test]
    async fn scores_relevant_skill_higher() {
        let registry = SkillRegistry::new();
        registry
            .register(
                manifest(
                    "code-review",
                    &["review", "rust"],
                    &["review a pull request"],
                    &[],
                ),
                None,
            )
            .await
            .unwrap();
        registry
            .register(
                manifest("invoices", &["finance"], &["process invoices"], &[]),
                None,
            )
            .await
            .unwrap();

        let results = registry
            .search(&SkillQuery::new("review this rust pull request"))
            .await;
        assert_eq!(results[0].skill.manifest.id, "code-review");
        assert!(results.iter().all(|r| r.skill.manifest.id != "invoices"));
    }

    #[tokio::test]
    async fn tool_availability_affects_score() {
        let registry = SkillRegistry::new();
        registry
            .register(
                manifest("code-review", &["review"], &[], &["filesystem.read"]),
                None,
            )
            .await
            .unwrap();
        let mut query = SkillQuery::new("review code");
        query.available_tools = vec!["filesystem.read".into()];
        let results = registry.search(&query).await;
        assert!(results[0]
            .reasons
            .iter()
            .any(|r| r.contains("all skill tools")));
    }

    #[tokio::test]
    async fn disabled_skills_are_not_selected() {
        let registry = SkillRegistry::new();
        registry
            .register(manifest("review", &["review"], &[], &[]), None)
            .await
            .unwrap();
        registry.set_enabled("review", false).await.unwrap();
        assert!(registry.search(&SkillQuery::new("review")).await.is_empty());

        let mut query = SkillQuery::new("review");
        query.include_disabled = true;
        assert_eq!(registry.search(&query).await.len(), 1);
    }

    #[tokio::test]
    async fn dependency_order_and_cycles() {
        let registry = SkillRegistry::new();
        let mut base = manifest("base", &[], &[], &[]);
        base.permissions = Permissions::none();
        registry.register(base, None).await.unwrap();
        let mut child = manifest("child", &[], &[], &[]);
        child.dependencies = vec![crate::manifest::SkillDependency::required("base", "^1")];
        registry.register(child, None).await.unwrap();
        assert_eq!(
            registry.dependency_order("child").await.unwrap(),
            vec!["base", "child"]
        );

        let mut a = manifest("a", &[], &[], &[]);
        a.dependencies = vec![crate::manifest::SkillDependency::required("b", "^1")];
        let mut b = manifest("b", &[], &[], &[]);
        b.dependencies = vec![crate::manifest::SkillDependency::required("a", "^1")];
        registry.register(a, None).await.unwrap();
        registry.register(b, None).await.unwrap();
        let err = registry.dependency_order("a").await.unwrap_err();
        assert!(err.message.contains("cycle"));
    }
}
