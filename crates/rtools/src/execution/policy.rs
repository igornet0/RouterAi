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

/// Shell interpreters that can execute arbitrary commands through `-c` (or a
/// script path / stdin). Allowing one of these is an explicit "full shell
/// access" grant, so the allowlist is no longer a meaningful restriction.
const SHELL_BINARIES: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish", "csh", "tcsh"];

/// Wrapper binaries that execute another program named in their arguments.
/// If they were allowed, they would bypass the allowlist (SEC-05).
const WRAPPER_BINARIES: &[&str] = &[
    "env", "xargs", "nohup", "timeout", "nice", "ionice", "command",
];

pub struct ShellPolicy {
    allowed: HashSet<String>,
}

/// Resolve `bin` inside one `PATH` directory, honouring `PATHEXT` on Windows
/// (COMPAT-02). On Unix this is simply `dir.join(bin)` when it is a file.
#[cfg(windows)]
fn candidate_in_dir(dir: &Path, bin: &str) -> Option<std::path::PathBuf> {
    let bare = dir.join(bin);
    if bare.is_file() {
        return Some(bare);
    }
    let pathext = std::env::var_os("PATHEXT")
        .map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .unwrap_or_else(|| {
            [".COM", ".EXE", ".BAT", ".CMD"]
                .iter()
                .map(std::path::PathBuf::from)
                .collect()
        });
    for ext in pathext {
        let ext = ext.to_string_lossy();
        for suffix in [ext.to_lowercase(), ext.to_uppercase()] {
            let candidate = dir.join(format!("{bin}{suffix}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn candidate_in_dir(dir: &Path, bin: &str) -> Option<std::path::PathBuf> {
    let candidate = dir.join(bin);
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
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

    /// Resolve `bin` to its canonical executable path (following symlinks) so
    /// an allowed name cannot be impersonated by a different binary placed
    /// earlier in `PATH` (SEC-05).
    fn resolve_binary(bin: &str) -> Option<std::path::PathBuf> {
        let p = Path::new(bin);
        if p.components().count() > 1 || p.is_absolute() {
            return std::fs::canonicalize(p).ok();
        }
        let path_var = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path_var) {
            if let Some(candidate) = candidate_in_dir(&dir, bin) {
                if let Ok(canon) = std::fs::canonicalize(&candidate) {
                    return Some(canon);
                }
            }
        }
        None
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

        // SEC-05: the allowlist must name an actual binary, not a wrapper that
        // launches arbitrary programs. Shells are rejected unless the caller
        // explicitly listed that shell (in which case full shell access is
        // intentional and documented).
        let allowed_shell = self
            .allowed
            .iter()
            .any(|a| SHELL_BINARIES.contains(&a.as_str()));
        // `env` / `command` are harmless when invoked bare (they only print the
        // environment / resolve a command); reject them when they carry a
        // program operand that would be launched outside the allowlist.
        if WRAPPER_BINARIES.contains(&bin_name) {
            let launches_program = match bin_name {
                "env" | "command" => argv[1..].iter().any(|a| !a.starts_with('-')),
                _ => true,
            };
            if launches_program {
                return Err(ExecError::PermissionDenied(format!(
                    "binary {bin_name:?} is a command wrapper and cannot be used to launch another program; allow the wrapped program directly"
                )));
            }
        }
        if SHELL_BINARIES.contains(&bin_name) && !allowed_shell {
            return Err(ExecError::PermissionDenied(format!(
                "binary {bin_name:?} is a shell; add the shell to the allowlist explicitly to grant full shell access"
            )));
        }
        // Resolve the binary and make sure it is not a symlink to a shell or a
        // wrapper (a file named `echo` pointing at `sh` must not pass), and
        // that a symlink does not point outside the allowed binary's directory
        // tree. A version-manager shim (e.g. `cargo` → `rustup`, `rustc` →
        // `rustup`, python shims) is legitimate when the allowed binary is a
        // regular file that is itself a symlink to a shim in the same install
        // directory.
        if let Some(resolved) = Self::resolve_binary(bin) {
            let resolved_name = resolved
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let same_as_allowed = resolved_name == bin_name;
            let shim_ok = resolved_name != bin_name
                && self.allowed.contains(resolved_name)
                && !SHELL_BINARIES.contains(&resolved_name)
                && !WRAPPER_BINARIES.contains(&resolved_name);
            if !same_as_allowed && !shim_ok {
                // A symlink to something not in the allowlist is rejected
                // unless the link is the allowed binary's own shim in the same
                // directory (cargo/rustc -> rustup).
                let direct = Path::new(bin);
                let link_dir = if direct.is_absolute() || direct.components().count() > 1 {
                    direct.parent().map(|p| p.to_path_buf())
                } else {
                    Self::resolve_binary(bin).and_then(|r| r.parent().map(|p| p.to_path_buf()))
                };
                let parent_matches = match (&link_dir, resolved.parent()) {
                    (Some(a), Some(b)) => {
                        std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok()
                    }
                    _ => false,
                };
                if !parent_matches {
                    return Err(ExecError::PermissionDenied(format!(
                        "binary {bin:?} resolves to {resolved_name:?}, which is not in the allowlist"
                    )));
                }
            }
            if WRAPPER_BINARIES.contains(&resolved_name) && resolved_name != bin_name {
                return Err(ExecError::PermissionDenied(format!(
                    "binary {bin:?} resolves to a disallowed wrapper ({resolved_name:?})"
                )));
            }
            if SHELL_BINARIES.contains(&resolved_name) && !allowed_shell {
                return Err(ExecError::PermissionDenied(format!(
                    "binary {bin:?} resolves to a disallowed shell ({resolved_name:?})"
                )));
            }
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

    /// True if the variable name looks like a credential and must be stripped
    /// before spawning a child process (SEC-06).
    pub fn should_sanitize_env(&self, key: &str) -> bool {
        let upper = key.to_ascii_uppercase();
        if ["AWS_", "AZURE_", "GOOGLE_", "SSH_"]
            .iter()
            .any(|p| upper.starts_with(p))
        {
            return true;
        }
        // Suffix markers: *_TOKEN, *_KEY, *_SECRET, *_PASSWORD, *_PASS,
        // *_PASSWD, *_AUTH, *_COOKIE, *_CREDENTIAL, *_CREDENTIALS, *_PRIVATE_KEY.
        const SECRET_SUFFIXES: &[&str] = &[
            "_TOKEN",
            "_KEY",
            "_SECRET",
            "_PASSWORD",
            "_PASS",
            "_PASSWD",
            "_PWD",
            "_AUTH",
            "_COOKIE",
            "_CREDENTIAL",
            "_CREDENTIALS",
            "_PRIVATE_KEY",
            "_API_KEY",
            "_ACCESS_KEY",
        ];
        if SECRET_SUFFIXES.iter().any(|s| upper.ends_with(s)) {
            return true;
        }
        if upper.contains("CREDENTIAL")
            || upper.contains("PASSWORD")
            || upper.contains("PASSWD")
            || upper.contains("SECRET")
            || upper.contains("PRIVATE_KEY")
        {
            return true;
        }
        matches!(
            upper.as_str(),
            "ROUTERAI_SECRETS_KEY"
                | "GITHUB_TOKEN"
                | "OPENAI_API_KEY"
                | "ANTHROPIC_API_KEY"
                | "GH_TOKEN"
                | "NPM_TOKEN"
                | "CARGO_REGISTRY_TOKEN"
                | "DATABASE_URL"
                | "PGPASSWORD"
        )
    }
}
