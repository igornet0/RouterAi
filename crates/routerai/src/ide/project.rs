//! Registered projects (workspaces).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ids::ProjectId;

/// A registered workspace directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    /// Id (`prj_…`).
    pub id: ProjectId,
    /// Display name.
    pub name: String,
    /// Canonical root path (symlinks resolved).
    pub root_path: String,
    /// Created timestamp (UTC).
    pub created_at: DateTime<Utc>,
    /// Updated timestamp (UTC).
    pub updated_at: DateTime<Utc>,
}

impl Project {
    /// Create a new project with a fresh id and current timestamps.
    pub fn new(name: impl Into<String>, root_path: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            id: ProjectId::new(),
            name: name.into(),
            root_path: root_path.into(),
            created_at: now,
            updated_at: now,
        }
    }

    /// Touch `updated_at`.
    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }
}

/// Validation failures for project registration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProjectStoreError {
    /// Root path missing / not a directory / forbidden system directory.
    #[error("{0}")]
    InvalidRoot(String),
    /// Root is outside the configured workspace allow-list.
    #[error("{0}")]
    OutsideWorkspace(String),
    /// Another project already has this canonical root.
    #[error("project root is already registered: {0}")]
    DuplicateRoot(String),
    /// Root overlaps (nested inside / contains) another project root.
    #[error("project root overlaps existing project {0}")]
    NestedRoot(String),
    /// Name is empty.
    #[error("project name must not be empty")]
    InvalidName,
}
