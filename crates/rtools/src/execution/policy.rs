//! ShellPolicy — allowlist + denylist + workspace cwd + env sanitize.
//!
//! Thin adapter around [`routerai_security::CommandGuard`]: the guard owns the
//! binary allow/deny lists, deny patterns, URL/SSRF checks, workspace
//! containment and environment sanitization.

use std::collections::HashSet;
use std::path::Path;

use routerai_security::{CommandGuard, CommandGuardError};

use super::error::ExecError;

pub struct ShellPolicy {
    guard: CommandGuard,
    allowed: HashSet<String>,
}

impl ShellPolicy {
    fn from_guard(guard: CommandGuard) -> Self {
        let allowed: HashSet<String> = guard.allowed().iter().cloned().collect();
        Self { guard, allowed }
    }

    /// Build from `RTOOLS_ALLOW_CMDS` env (comma-separated). Default empty
    /// (deny all) — preserves CLI semantics.
    pub fn from_env() -> Self {
        let mut items = Vec::new();
        if let Ok(env) = std::env::var("RTOOLS_ALLOW_CMDS") {
            for s in env.split(',') {
                let s = s.trim();
                if !s.is_empty() {
                    items.push(s.to_string());
                }
            }
        }
        Self::from_guard(CommandGuard::new(items))
    }

    /// Developer-agent policy: `RTOOLS_ALLOW_CMDS` when set (non-empty),
    /// otherwise [`CommandGuard::agent_default`].
    pub fn for_agent() -> Self {
        let env_items: Vec<String> = std::env::var("RTOOLS_ALLOW_CMDS")
            .map(|env| {
                env.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if env_items.is_empty() {
            Self::from_guard(CommandGuard::agent_default())
        } else {
            Self::from_guard(CommandGuard::new(env_items))
        }
    }

    /// Build from an explicit list (CLI `--allow-cmd`).
    pub fn with_allowed<I, S>(items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::from_guard(CommandGuard::new(items))
    }

    /// Underlying guard.
    pub fn guard(&self) -> &CommandGuard {
        &self.guard
    }

    pub fn allowed_commands(&self) -> &HashSet<String> {
        &self.allowed
    }

    pub fn validate(&self, argv: &[String], cwd: &Path, workspace: &Path) -> Result<(), ExecError> {
        self.guard
            .validate(argv, cwd, Some(workspace))
            .map_err(guard_error_to_exec)
    }

    pub fn should_sanitize_env(&self, key: &str) -> bool {
        routerai_security::should_sanitize_env(key)
    }
}

fn guard_error_to_exec(err: CommandGuardError) -> ExecError {
    match err {
        CommandGuardError::InvalidArgument(msg) => ExecError::InvalidArgument(msg),
        CommandGuardError::Denied(msg) => ExecError::PermissionDenied(msg),
        CommandGuardError::OutsideWorkspace(msg) => ExecError::OutsideWorkspace(msg),
        CommandGuardError::UnsafeUrl(msg) => ExecError::PermissionDenied(msg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_env_empty_denies_all() {
        // The test process may have RTOOLS_ALLOW_CMDS unset (default) — an
        // explicit with_allowed(empty) must deny everything regardless.
        let policy = ShellPolicy::with_allowed(Vec::<String>::new());
        let err = policy
            .validate(&["ls".to_string()], Path::new("."), Path::new("."))
            .unwrap_err();
        assert!(matches!(err, ExecError::PermissionDenied(_)));
    }

    #[test]
    fn for_agent_allows_cargo_and_denies_rm() {
        let policy = ShellPolicy::for_agent();
        // with an explicit allow list the workspace is optional for `ls`
        assert!(policy
            .validate(
                &["cargo".to_string(), "--version".to_string()],
                Path::new("."),
                Path::new(".")
            )
            .is_ok());
        let err = policy
            .validate(
                &["rm".to_string(), "-rf".to_string(), "x".to_string()],
                Path::new("."),
                Path::new("."),
            )
            .unwrap_err();
        assert!(matches!(err, ExecError::PermissionDenied(_)));
        assert!(policy.should_sanitize_env("OPENAI_API_KEY"));
        assert!(!policy.should_sanitize_env("PATH"));
    }
}
