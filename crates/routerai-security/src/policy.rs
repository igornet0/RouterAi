//! Operator security policy applied at extension load time and at host calls.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::permission::{Permission, Permissions};

/// Result of evaluating a permission request against the operator policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyDecision {
    /// Permissions actually granted (requested minus globally denied).
    pub granted: Permissions,
    /// Non-fatal notes for the audit log.
    pub notes: Vec<String>,
}

/// Why a request was rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    /// One or more requested permissions are outside the operator ceiling.
    #[error("permission(s) denied by policy: {0}")]
    Denied(String),
    /// Filesystem path escapes configured roots.
    #[error("path is outside configured filesystem roots: {0}")]
    FsPathDenied(String),
    /// Network destination is outside configured hosts.
    #[error("network host is not allowed by policy: {0}")]
    NetworkHostDenied(String),
}

/// Security policy configured by the operator.
///
/// Defaults deny `Shell` and `FsWrite` globally. Permissions remain the primary
/// gate: an empty `fs_roots`/`network_hosts` list means "any path/host once the
/// matching permission is granted". Set them to add defence in depth.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityPolicy {
    /// Hard deny list; always subtracted from requested permissions.
    #[serde(default)]
    pub deny: Permissions,
    /// Optional allow ceiling. `None` means "requested permissions are fine
    /// unless denied".
    #[serde(default)]
    pub allow: Option<Permissions>,
    /// Allowed filesystem roots (when non-empty).
    #[serde(default)]
    pub fs_roots: Vec<PathBuf>,
    /// Allowed network hosts, exact or `*.example.com` (when non-empty).
    #[serde(default)]
    pub network_hosts: Vec<String>,
}

impl Default for SecurityPolicy {
    fn default() -> Self {
        Self {
            deny: Permissions::from_iter([Permission::Shell, Permission::FsWrite]),
            allow: None,
            fs_roots: Vec::new(),
            network_hosts: Vec::new(),
        }
    }
}

impl SecurityPolicy {
    /// Permissive policy for trusted first-party code (still no shell/fs-write by default).
    pub fn trusted() -> Self {
        Self {
            deny: Permissions::none(),
            ..Self::default()
        }
    }

    /// Developer-friendly default with explicit filesystem roots.
    pub fn with_fs_roots(mut self, roots: impl IntoIterator<Item = PathBuf>) -> Self {
        self.fs_roots = roots.into_iter().collect();
        self
    }

    /// Restrict network egress to the given hosts.
    pub fn with_network_hosts(mut self, hosts: impl IntoIterator<Item = String>) -> Self {
        self.network_hosts = hosts.into_iter().collect();
        self
    }

    /// Evaluate a permission request.
    pub fn evaluate(&self, requested: &Permissions) -> Result<PolicyDecision, PolicyError> {
        let mut notes = Vec::new();

        let mut violating: Vec<Permission> = requested
            .allow
            .iter()
            .copied()
            .filter(|p| self.deny.allows(*p))
            .collect();

        if let Some(allow) = &self.allow {
            violating.extend(
                requested
                    .allow
                    .iter()
                    .copied()
                    .filter(|p| !allow.allows(*p)),
            );
        }

        if !violating.is_empty() {
            violating.sort_by_key(|p| format!("{p:?}"));
            violating.dedup();
            let names = violating
                .iter()
                .map(|p| format!("{p:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(PolicyError::Denied(names));
        }

        if (requested.allows(Permission::FsRead) || requested.allows(Permission::FsWrite))
            && self.fs_roots.is_empty()
        {
            notes.push("filesystem permission granted without fs_roots restriction".into());
        }
        if requested.allows(Permission::Network) && self.network_hosts.is_empty() {
            notes.push("network permission granted without host restriction".into());
        }

        Ok(PolicyDecision {
            granted: requested.clone(),
            notes,
        })
    }

    /// Check a concrete filesystem path against configured roots.
    ///
    /// Uses lexical normalisation so non-existent target files (writes) are still
    /// checked; symlink escapes remain the responsibility of the caller's OS policy.
    pub fn check_fs_path(&self, path: &Path) -> Result<(), PolicyError> {
        if self.fs_roots.is_empty() {
            return Ok(());
        }
        let normalized = normalize_lexically(path);
        let allowed = self
            .fs_roots
            .iter()
            .any(|root| normalized.starts_with(normalize_lexically(root)));
        if allowed {
            Ok(())
        } else {
            Err(PolicyError::FsPathDenied(normalized.display().to_string()))
        }
    }

    /// Check a concrete network URL against SSRF rules and the configured host
    /// allow-list.
    ///
    /// SSRF validation ([`crate::command::check_url`]) always runs, even when
    /// no host allow-list is configured.
    pub fn check_network_url(&self, raw: &str) -> Result<(), PolicyError> {
        crate::command::check_url(raw)
            .map_err(|e| PolicyError::NetworkHostDenied(e.to_string()))?;
        if self.network_hosts.is_empty() {
            return Ok(());
        }
        let url = Url::parse(raw)
            .map_err(|_| PolicyError::NetworkHostDenied(format!("invalid URL: {raw}")))?;
        let host = url
            .host_str()
            .ok_or_else(|| PolicyError::NetworkHostDenied(format!("URL has no host: {raw}")))?;
        if self
            .network_hosts
            .iter()
            .any(|pattern| host_matches(pattern, host))
        {
            Ok(())
        } else {
            Err(PolicyError::NetworkHostDenied(host.to_string()))
        }
    }
}

fn host_matches(pattern: &str, host: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix("*.") {
        host == suffix || host.ends_with(&format!(".{suffix}"))
    } else {
        pattern.eq_ignore_ascii_case(host)
    }
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_list_wins() {
        let policy = SecurityPolicy::default();
        let requested = Permissions::from_iter([Permission::Ai, Permission::Shell]);
        let err = policy.evaluate(&requested).unwrap_err();
        assert!(matches!(err, PolicyError::Denied(_)));
        assert!(err.to_string().contains("Shell"));
    }

    #[test]
    fn allow_ceiling_is_enforced() {
        let policy = SecurityPolicy {
            deny: Permissions::none(),
            allow: Some(Permissions::from_iter([Permission::Ai])),
            ..SecurityPolicy::default()
        };
        assert!(policy
            .evaluate(&Permissions::from_iter([Permission::Network]))
            .is_err());
        assert!(policy
            .evaluate(&Permissions::from_iter([Permission::Ai]))
            .is_ok());
    }

    #[test]
    fn fs_roots_block_escape() {
        let policy = SecurityPolicy::trusted().with_fs_roots([PathBuf::from("/srv/app")]);
        assert!(policy
            .check_fs_path(Path::new("/srv/app/data/file.txt"))
            .is_ok());
        assert!(policy
            .check_fs_path(Path::new("/srv/app/../etc/passwd"))
            .is_err());
    }

    #[test]
    fn network_hosts_support_wildcards() {
        let policy = SecurityPolicy::trusted()
            .with_network_hosts(["api.example.com".into(), "*.trusted.dev".into()]);
        assert!(policy
            .check_network_url("https://api.example.com/v1")
            .is_ok());
        assert!(policy
            .check_network_url("https://a.trusted.dev/hook")
            .is_ok());
        assert!(policy.check_network_url("https://evil.dev/").is_err());
    }
}
