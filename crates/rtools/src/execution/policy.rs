//! ShellPolicy — allowlist + denylist + workspace cwd + env sanitize.

use std::collections::HashSet;
use std::path::Path;

use super::error::ExecError;

const DENY_SUBSTRINGS: &[&str] = &[
    "rm -rf /",
    "rm -rf ~",
    "mkfs",
    "dd of=/dev/",
    ":(){:|:&};:",
    "chmod -R 777 /",
    "sudo",
    "su -",
    "shutdown",
    "reboot",
    "curl -s",
    "curl -fs",
    "wget -q",
    "wget -O -",
    "> /dev/sd",
    "> /etc/",
];

pub struct ShellPolicy {
    allowed: HashSet<String>,
}

impl ShellPolicy {
    /// Build from `RTOOLS_ALLOW_CMDS` env (comma-separated). Default empty.
    pub fn from_env() -> Self {
        let mut allowed = HashSet::new();
        if let Ok(env) = std::env::var("RTOOLS_ALLOW_CMDS") {
            for s in env.split(',') {
                let s = s.trim();
                if !s.is_empty() {
                    allowed.insert(s.to_string());
                }
            }
        }
        Self { allowed }
    }

    /// Build from an explicit list (CLI `--allow-cmd`).
    pub fn with_allowed<I, S>(items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let allowed: HashSet<String> = items.into_iter().map(Into::into).collect();
        Self { allowed }
    }

    pub fn allowed_commands(&self) -> &HashSet<String> {
        &self.allowed
    }

    pub fn validate(&self, argv: &[String], cwd: &Path, workspace: &Path) -> Result<(), ExecError> {
        if argv.is_empty() {
            return Err(ExecError::InvalidArgument("empty command".into()));
        }
        let bin = &argv[0];
        let bin_name = Path::new(bin)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| ExecError::InvalidArgument(format!("invalid binary path: {bin}")))?;
        if self.allowed.is_empty() || !self.allowed.contains(bin_name) {
            return Err(ExecError::PermissionDenied(format!(
                "binary {bin_name:?} not in allowlist; set --allow-cmd or RTOOLS_ALLOW_CMDS"
            )));
        }
        let joined = argv.join(" ");
        for pat in DENY_SUBSTRINGS {
            if joined.contains(pat) {
                return Err(ExecError::PermissionDenied(format!(
                    "command matches denylist pattern: {pat:?}"
                )));
            }
        }
        let canon = std::fs::canonicalize(cwd)?;
        let canon_ws = std::fs::canonicalize(workspace)?;
        if !canon.starts_with(&canon_ws) {
            return Err(ExecError::OutsideWorkspace(
                cwd.to_string_lossy().into_owned(),
            ));
        }
        Ok(())
    }

    pub fn should_sanitize_env(&self, key: &str) -> bool {
        if ["AWS_", "AZURE_", "GOOGLE_", "SSH_"]
            .iter()
            .any(|p| key.starts_with(p))
        {
            return true;
        }
        if ["_TOKEN", "_KEY", "_SECRET"]
            .iter()
            .any(|s| key.ends_with(s))
        {
            return true;
        }
        matches!(
            key,
            "ROUTERAI_SECRETS_KEY"
                | "GITHUB_TOKEN"
                | "OPENAI_API_KEY"
                | "ANTHROPIC_API_KEY"
        )
    }
}
