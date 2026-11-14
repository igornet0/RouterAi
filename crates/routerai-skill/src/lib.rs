//! RouterAI skill system.
//!
//! A **plugin** extends RouterAI with code and tools. A **skill** is a
//! specialised instruction bundle plus optional resources and a tool subset,
//! selected for one task and injected into an agent run.
//!
//! Implemented here:
//! - validated `skill.toml` manifests, semver and dependencies;
//! - filesystem discovery of skill directories;
//! - registry with search/scoring and dependency resolution;
//! - activation: prompt rendering, bounded resource loading, tool filtering and
//!   permission checks against the agent;
//! - prompt rendering for the model.
//!
//! Skills can be compiled-in (manifest supplied by code) or loaded from disk.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod activation;
pub mod discovery;
pub mod error;
pub mod manifest;
pub mod registry;

pub use activation::{
    render_prompt, ActivationContext, LoadedResource, SkillActivation, SkillLoadLimits,
};
pub use discovery::{discover, DiscoveredSkill, DiscoveryConfig};
pub use error::{dependency_failed, invalid_manifest, load_failed, not_found, permission_denied};
pub use manifest::{SkillDependency, SkillManifest, SkillResource, SKILL_API_VERSION};
pub use registry::{SkillEntry, SkillQuery, SkillRegistry, SkillSelection};
