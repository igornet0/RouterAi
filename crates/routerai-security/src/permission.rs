//! Permission vocabulary shared by tools, plugins and skills.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// A capability an extension may request.
///
/// The set is intentionally coarse: it is enforced at the host boundary, not
/// inside extension code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Network egress.
    Network,
    /// Read filesystem.
    FsRead,
    /// Write filesystem.
    FsWrite,
    /// Shell execution.
    Shell,
    /// Emit platform events.
    EventEmit,
    /// Call models.
    Ai,
    /// Send messages through channel adapters.
    Messaging,
    /// Manage plugins (install / enable / unload).
    PluginAdmin,
    /// Manage skills (install / enable / unload).
    SkillAdmin,
    /// Write operations on a git repository (add, commit, checkout, branch
    /// changes, reset).
    GitWrite,
}

impl Permission {
    /// Every permission known to this host version.
    pub const ALL: [Permission; 10] = [
        Permission::Network,
        Permission::FsRead,
        Permission::FsWrite,
        Permission::Shell,
        Permission::EventEmit,
        Permission::Ai,
        Permission::Messaging,
        Permission::PluginAdmin,
        Permission::SkillAdmin,
        Permission::GitWrite,
    ];
}

/// A set of granted permissions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    /// Granted permissions.
    #[serde(default)]
    pub allow: HashSet<Permission>,
}

impl Permissions {
    /// Empty set (deny everything).
    pub fn none() -> Self {
        Self::default()
    }

    /// Every permission (operator-only; never grant to third-party extensions by default).
    pub fn all() -> Self {
        let mut allow = HashSet::new();
        allow.extend(Permission::ALL);
        Self { allow }
    }

    /// AI + event emission — the default for first-party agents.
    pub fn ai_safe() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::Ai);
        allow.insert(Permission::EventEmit);
        Self { allow }
    }

    /// Network read tools.
    pub fn network() -> Self {
        let mut allow = HashSet::new();
        allow.insert(Permission::Network);
        Self { allow }
    }

    /// Filesystem read tools (`FsRead`).
    pub fn read() -> Self {
        Self::from_iter([Permission::FsRead])
    }

    /// Filesystem write tools (`FsRead` + `FsWrite`).
    pub fn write() -> Self {
        Self::from_iter([Permission::FsRead, Permission::FsWrite])
    }

    /// Shell execution tools (`FsRead` + `Shell`).
    pub fn shell() -> Self {
        Self::from_iter([Permission::FsRead, Permission::Shell])
    }

    /// Git write tools (`FsRead` + `FsWrite` + `GitWrite`).
    pub fn git_write() -> Self {
        Self::from_iter([
            Permission::FsRead,
            Permission::FsWrite,
            Permission::GitWrite,
        ])
    }

    /// Does the set contain the permission?
    pub fn allows(&self, permission: Permission) -> bool {
        self.allow.contains(&permission)
    }

    /// Add one permission.
    pub fn insert(&mut self, permission: Permission) -> &mut Self {
        self.allow.insert(permission);
        self
    }

    /// True when this set is empty.
    pub fn is_empty(&self) -> bool {
        self.allow.is_empty()
    }

    /// Number of permissions.
    pub fn len(&self) -> usize {
        self.allow.len()
    }

    /// Permissions present in `self` but not in `granted`, sorted for stable output.
    pub fn missing_from(&self, granted: &Permissions) -> Vec<Permission> {
        let mut missing: Vec<_> = self
            .allow
            .iter()
            .copied()
            .filter(|p| !granted.allows(*p))
            .collect();
        missing.sort_by_key(|p| format!("{p:?}"));
        missing
    }

    /// True when every permission in `self` is also in `granted`.
    pub fn is_subset_of(&self, granted: &Permissions) -> bool {
        self.allow.iter().all(|p| granted.allows(*p))
    }

    /// Intersection of two sets.
    pub fn intersection(&self, other: &Permissions) -> Permissions {
        Permissions {
            allow: self.allow.intersection(&other.allow).copied().collect(),
        }
    }

    /// Extend this set with every permission in `other`.
    pub fn extend(&mut self, other: impl IntoIterator<Item = Permission>) -> &mut Self {
        self.allow.extend(other);
        self
    }

    /// Extend this set with the permissions of `other`.
    pub fn extend_from(&mut self, other: &Permissions) -> &mut Self {
        self.allow.extend(other.allow.iter().copied());
        self
    }

    /// True when every permission in `other` is also in `self`.
    pub fn is_superset_of(&self, other: &Permissions) -> bool {
        other.is_subset_of(self)
    }
}

impl FromIterator<Permission> for Permissions {
    fn from_iter<T: IntoIterator<Item = Permission>>(iter: T) -> Self {
        Self {
            allow: iter.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subset_and_missing() {
        let requested = Permissions::from_iter([Permission::Network, Permission::Shell]);
        let granted = Permissions::from_iter([Permission::Network]);
        assert!(!requested.is_subset_of(&granted));
        assert_eq!(requested.missing_from(&granted), vec![Permission::Shell]);
        assert!(Permissions::none().is_subset_of(&granted));
    }

    #[test]
    fn all_contains_every_permission() {
        let all = Permissions::all();
        for permission in Permission::ALL {
            assert!(all.allows(permission));
        }
    }

    #[test]
    fn intersection_is_not_union() {
        let a = Permissions::from_iter([Permission::Ai, Permission::Network]);
        let b = Permissions::from_iter([Permission::Ai]);
        let i = a.intersection(&b);
        assert!(i.allows(Permission::Ai));
        assert!(!i.allows(Permission::Network));
    }
}
