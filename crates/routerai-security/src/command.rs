//! Command validation guard.
//!
//! [`CommandGuard`] is the single gate in front of shell execution:
//! - an explicit allow-list of binaries (empty list = deny every command),
//! - a deny-list of dangerous binaries and patterns,
//! - argv validation (no NUL bytes, no embedded shell/dangerous syntax),
//! - working directory containment inside the workspace,
//! - environment sanitization (credentials never propagated to child processes),
//! - URL validation against SSRF targets.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

use url::Url;

/// Why a command was rejected by [`CommandGuard`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandGuardError {
    /// Invalid argv (empty, NUL byte, non-UTF-8 where required).
    #[error("invalid command: {0}")]
    InvalidArgument(String),
    /// Binary is not allowed, or the command matches a deny pattern.
    #[error("command denied by policy: {0}")]
    Denied(String),
    /// Working directory (or binary path) escapes the workspace.
    #[error("command working directory is outside the workspace: {0}")]
    OutsideWorkspace(String),
    /// URL is not allowed (scheme, SSRF target, port).
    #[error("network destination denied: {0}")]
    UnsafeUrl(String),
}

/// Binaries a developer agent may run by default.
pub const AGENT_DEFAULT_ALLOW: &[&str] = &[
    // Rust
    "cargo",
    "rustc",
    "rustup",
    "rustfmt",
    "clippy-driver",
    // JS / TS
    "npm",
    "npx",
    "pnpm",
    "yarn",
    "node",
    "bun",
    "deno",
    "tsc",
    "eslint",
    "prettier",
    "vitest",
    "jest",
    // Python
    "python",
    "python3",
    "pytest",
    "pip",
    "pip3",
    "mypy",
    "ruff",
    "uv",
    // Go / JVM / native
    "go",
    "javac",
    "java",
    "mvn",
    "gradle",
    "make",
    "cmake",
    "gcc",
    "g++",
    "clang",
    "cc",
    // VCS (read-only subcommands are additionally filtered by policy where needed)
    "git",
    // Inspection / text utilities
    "rg",
    "grep",
    "find",
    "ls",
    "cat",
    "head",
    "tail",
    "wc",
    "echo",
    "printf",
    "sed",
    "awk",
    "sort",
    "uniq",
    "cut",
    "tr",
    "diff",
    "stat",
    "file",
    "du",
    "df",
    "pwd",
    "basename",
    "dirname",
    "realpath",
    "date",
    "true",
    "false",
    "test",
    "which",
    "env",
    "tree",
    "sleep",
    "jq",
    "yq",
    "bat",
    "fd",
    "unzip",
    "tar",
    "zip",
    "touch",
    "mkdir",
    "cp",
    "mv",
    "ln",
    "readlink",
    "printenv",
    "id",
    "whoami",
    "uname",
];

/// Binaries that are always denied, regardless of the allow-list.
pub const DEFAULT_DENY_BINARIES: &[&str] = &[
    "rm",
    "rmdir",
    "dd",
    "mkfs",
    "mkfs.ext4",
    "mkfs.xfs",
    "mkfs.vfat",
    "mkfs.ntfs",
    "fdisk",
    "parted",
    "shred",
    "sudo",
    "su",
    "doas",
    "shutdown",
    "reboot",
    "halt",
    "poweroff",
    "kill",
    "killall",
    "pkill",
    "chmod",
    "chown",
    "chgrp",
    "nc",
    "ncat",
    "netcat",
    "socat",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "curl",
    "wget",
    "telnet",
    "ftp",
    "eval",
    "exec",
    "systemctl",
    "service",
    "launchctl",
    "crontab",
    "at",
    "mount",
    "umount",
    "insmod",
    "modprobe",
    "iptables",
    "nft",
    "chroot",
    "unshare",
    "nsenter",
    "perl",
    "ruby",
    "php",
    "lua",
    "tclsh",
];

/// Shell interpreters that can execute arbitrary commands through `-c` (or a
/// script path / stdin). Allowing one of these is an explicit "full shell
/// access" grant, so they are denied by default and only allowed when the
/// caller explicitly allow-lists them.
pub const SHELL_BINARIES: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "csh",
    "tcsh",
    "cmd",
    "cmd.exe",
    "powershell",
    "powershell.exe",
    "pwsh",
    "pwsh.exe",
];

/// Wrapper binaries that execute another program named in their arguments.
/// If they were allowed, they would bypass the allow-list (SEC-05).
pub const WRAPPER_BINARIES: &[&str] = &[
    "env", "xargs", "nohup", "timeout", "nice", "ionice", "command",
];

/// Substrings that always deny a command line.
pub const DEFAULT_DENY_PATTERNS: &[&str] = &[
    "rm -rf /",
    "rm -fr /",
    "rm -rf ~",
    "rm -rf *",
    "curl | sh",
    "curl|sh",
    "wget -O -",
    "wget -o -",
    "wget -q",
    "curl -s",
    "curl -fs",
    ":(){",
    "> /etc/",
    ">> /etc/",
    ">/etc/",
    "> /dev/sd",
    "$(",
    "`",
    "${IFS}",
    "/dev/tcp/",
    "/dev/udp/",
    "mkfs.",
    "mkfs",
    "dd if=",
    "dd of=/dev/",
    "chmod 777",
    "chmod -R 777 /",
    "--no-preserve-root",
];

/// Shell metacharacters. Exec/terminal tools run argv directly without a shell,
/// so these have no legitimate use in an agent command line and indicate an
/// attempted shell injection. They are only waived when the caller has
/// explicitly allow-listed a shell (`sh -c "..."`), in which case full shell
/// access — including metacharacters — is the documented, intentional grant.
const SHELL_METACHAR_PATTERNS: &[&str] = &[";", "&&", "||", "|", "\n", "\r"];

/// Environment variables that are never propagated to child processes unless
/// explicitly allowed.
const DENY_ENV_EXACT: &[&str] = &[
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AZURE_CLIENT_SECRET",
    "AZURE_CLIENT_ID",
    "AZURE_TENANT_ID",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "ROUTERAI_API_KEY",
    "ROUTERAI_AUTH_TOKEN",
    "ROUTERAI_ADMIN_TOKEN",
    "DATABASE_URL",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "NPM_TOKEN",
    "PYPI_PASSWORD",
    "CARGO_REGISTRY_TOKEN",
];

const DENY_ENV_PREFIXES: &[&str] = &[
    "AWS_",
    "AZURE_",
    "GOOGLE_",
    "SSH_",
    "GITHUB_",
    "GH_",
    "OPENAI_",
    "ANTHROPIC_",
    "ROUTERAI_",
    "AZURE_",
];

const DENY_ENV_SUFFIXES: &[&str] = &[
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

/// Ports that are never reachable over HTTP(S) from an agent.
const BLOCKED_PORTS: &[u16] = &[
    22, 23, 25, 110, 143, 389, 445, 465, 587, 636, 1433, 1521, 2049, 3306, 3389, 5432, 5672, 6379,
    9200, 9300, 11211, 27017,
];

/// Validates and sanitizes shell commands before execution.
#[derive(Debug, Clone)]
pub struct CommandGuard {
    allow: Vec<String>,
    deny_patterns: Vec<String>,
    workspace: Option<PathBuf>,
    max_argv: usize,
    max_arg_len: usize,
}

impl CommandGuard {
    /// Create a guard with an explicit binary allow-list. An empty allow-list
    /// denies every command.
    pub fn new(allowed: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let mut allow: Vec<String> = allowed
            .into_iter()
            .map(|s| normalize_binary(&s.into()))
            .filter(|s| !s.is_empty())
            .collect();
        allow.sort();
        allow.dedup();
        Self {
            allow,
            deny_patterns: DEFAULT_DENY_PATTERNS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            workspace: None,
            max_argv: 256,
            max_arg_len: 64 * 1024,
        }
    }

    /// Developer-agent default: [`AGENT_DEFAULT_ALLOW`] minus always-denied
    /// binaries.
    pub fn agent_default() -> Self {
        Self::new(AGENT_DEFAULT_ALLOW.iter().copied())
    }

    /// Restrict working directories to `workspace` (canonicalized).
    pub fn with_workspace(mut self, workspace: impl AsRef<Path>) -> Self {
        self.workspace = std::fs::canonicalize(workspace.as_ref()).ok();
        self
    }

    /// Allow-list in effect.
    pub fn allowed(&self) -> &[String] {
        &self.allow
    }

    /// True when the guard has no allow-list entries and therefore denies all
    /// commands.
    pub fn denies_all(&self) -> bool {
        self.allow.is_empty()
    }

    /// Validate `argv` run in `cwd` inside `workspace`.
    ///
    /// When no workspace was configured on the guard, `workspace` is used for
    /// cwd containment and recorded.
    pub fn validate(
        &self,
        argv: &[String],
        cwd: &Path,
        workspace: Option<&Path>,
    ) -> Result<(), CommandGuardError> {
        if argv.is_empty() {
            return Err(CommandGuardError::InvalidArgument("empty argv".into()));
        }
        if argv.len() > self.max_argv {
            return Err(CommandGuardError::InvalidArgument(format!(
                "argv exceeds {} arguments",
                self.max_argv
            )));
        }
        for arg in argv {
            if arg.len() > self.max_arg_len {
                return Err(CommandGuardError::InvalidArgument(
                    "argument too long".into(),
                ));
            }
            if arg.contains('\0') {
                return Err(CommandGuardError::InvalidArgument(
                    "NUL byte in argument".into(),
                ));
            }
        }
        let joined = argv.join(" ");
        // An explicitly-allow-listed shell grants full shell access, so shell
        // metacharacters inside its `-c` payload are legitimate. All other
        // (dangerous-substring) patterns still apply unconditionally.
        let first = normalize_binary(&argv[0]);
        let is_explicit_shell =
            SHELL_BINARIES.contains(&first.as_str()) && self.allow.iter().any(|a| a == &first);
        for pattern in &self.deny_patterns {
            if joined.contains(pattern.as_str()) {
                return Err(CommandGuardError::Denied(format!(
                    "command contains denied pattern `{pattern}`"
                )));
            }
        }
        if !is_explicit_shell {
            for pattern in SHELL_METACHAR_PATTERNS {
                if joined.contains(*pattern) {
                    return Err(CommandGuardError::Denied(format!(
                        "command contains denied pattern `{pattern}`"
                    )));
                }
            }
        }
        // Relative binary paths must not traverse above the working directory.
        if !Path::new(&argv[0]).is_absolute()
            && argv[0].contains(['/', '\\'])
            && argv[0]
                .split(['/', '\\'])
                .filter(|segment| *segment == "..")
                .count()
                .gt(&0)
        {
            return Err(CommandGuardError::OutsideWorkspace(argv[0].clone()));
        }
        let binary = normalize_binary(&argv[0]);
        if binary.is_empty() {
            return Err(CommandGuardError::InvalidArgument(
                "empty binary name".into(),
            ));
        }
        if is_denied_binary(&binary) {
            return Err(CommandGuardError::Denied(format!(
                "binary `{}` is always denied",
                argv[0]
            )));
        }
        // SEC-05: the allow-list must name an actual binary, not a wrapper that
        // launches arbitrary programs. `env` / `command` are harmless when
        // invoked bare (they only print the environment / resolve a command);
        // reject them when they carry a program operand that would be launched
        // outside the allow-list. Other wrappers (`nohup`, `timeout`, `nice`,
        // `ionice`, `xargs`) always launch another program and are rejected
        // unless the caller explicitly listed them (full access is intentional).
        if WRAPPER_BINARIES.contains(&binary.as_str()) {
            let launches_program = match binary.as_str() {
                "env" | "command" => argv[1..].iter().any(|a| !a.starts_with('-')),
                _ => true,
            };
            if launches_program {
                return Err(CommandGuardError::Denied(format!(
                    "binary `{binary}` is a command wrapper and cannot be used to launch another program; allow the wrapped program directly"
                )));
            }
        }
        // Shells are denied unless the caller explicitly allow-listed them
        // (full shell access is intentional and documented). They are never in
        // the default allow-list, so this only admits an explicit opt-in.
        if SHELL_BINARIES.contains(&binary.as_str()) && !self.allow.iter().any(|a| a == &binary) {
            return Err(CommandGuardError::Denied(format!(
                "binary `{binary}` is a shell and is not in the allowlist; add it to the allowlist explicitly to grant full shell access"
            )));
        }
        // Binary path must not escape the workspace (absolute paths are only
        // acceptable when they resolve inside it).
        if argv[0].contains('/') || argv[0].contains('\\') {
            let ws = self.workspace.as_deref().or(workspace);
            if let Some(ws) = ws {
                let canonical_ws = std::fs::canonicalize(ws)
                    .map_err(|e| CommandGuardError::OutsideWorkspace(e.to_string()))?;
                let base = if Path::new(&argv[0]).is_absolute() {
                    PathBuf::from(&argv[0])
                } else {
                    cwd.join(&argv[0])
                };
                match resolve_for_containment(&canonical_ws, &base) {
                    Ok(resolved) if resolved.starts_with(&canonical_ws) => {
                        // Inside the workspace: check the resolved binary too.
                        if let Some(name) = resolved.file_name().and_then(|n| n.to_str()) {
                            let name = normalize_binary(name);
                            if is_denied_binary(&name) {
                                return Err(CommandGuardError::Denied(format!(
                                    "binary `{name}` is always denied"
                                )));
                            }
                        }
                    }
                    Ok(resolved) => {
                        // The path resolves outside the workspace. If it resolves
                        // to a shell or an always-denied binary (e.g. a symlink
                        // impersonating an allow-listed name), reject it as an
                        // allow-list / resolution failure rather than a generic
                        // containment error.
                        if let Some(name) = resolved.file_name().and_then(|n| n.to_str()) {
                            let name = normalize_binary(name);
                            if SHELL_BINARIES.contains(&name.as_str()) || is_denied_binary(&name) {
                                return Err(CommandGuardError::Denied(format!(
                                    "binary `{}` resolves to disallowed binary `{name}`",
                                    argv[0]
                                )));
                            }
                        }
                        return Err(CommandGuardError::OutsideWorkspace(argv[0].clone()));
                    }
                    Err(_) => {
                        return Err(CommandGuardError::OutsideWorkspace(argv[0].clone()));
                    }
                }
            }
        }
        if !self.allow.iter().any(|a| a == &binary) {
            return Err(CommandGuardError::Denied(format!(
                "binary `{binary}` is not in the allow-list"
            )));
        }
        // Working directory containment.
        let ws = self.workspace.as_deref().or(workspace);
        if let Some(ws) = ws {
            // PathGuard rejects system directories as roots; the workspace is
            // normally a project folder, so canonicalize directly when the
            // guard refuses the root (e.g. a temp dir directly under /var).
            let canonical_ws = std::fs::canonicalize(ws)
                .map_err(|e| CommandGuardError::OutsideWorkspace(e.to_string()))?;
            let resolved = resolve_for_containment(&canonical_ws, cwd).map_err(|e| {
                CommandGuardError::OutsideWorkspace(format!("{}: {e}", cwd.display()))
            })?;
            if !resolved.starts_with(&canonical_ws) {
                return Err(CommandGuardError::OutsideWorkspace(
                    resolved.display().to_string(),
                ));
            }
            if !resolved.is_dir() {
                return Err(CommandGuardError::InvalidArgument(format!(
                    "cwd {} is not a directory",
                    resolved.display()
                )));
            }
        }
        Ok(())
    }

    /// Command-aware URL extraction / validation helper: returns `true` when
    /// `arg` looks like a URL that must pass [`check_url`].
    pub fn url_in_arg(arg: &str) -> Option<&str> {
        let trimmed = arg.trim();
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            Some(trimmed)
        } else {
            None
        }
    }
}

/// Resolve `candidate` against `canonical_ws` using `PathGuard` semantics
/// without the system-root restriction (the workspace is already canonical).
fn resolve_for_containment(canonical_ws: &Path, candidate: &Path) -> std::io::Result<PathBuf> {
    let base = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canonical_ws.join(candidate)
    };
    let mut resolved = PathBuf::new();
    let mut queue: std::collections::VecDeque<std::ffi::OsString> = base
        .components()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    let mut missing = false;
    let mut hops = 0usize;
    while let Some(part) = queue.pop_front() {
        let component = Path::new(&part);
        match component.components().next() {
            Some(std::path::Component::CurDir) => continue,
            Some(std::path::Component::ParentDir) => {
                resolved.pop();
                continue;
            }
            Some(std::path::Component::RootDir) => {
                resolved.push(std::path::Component::RootDir);
                continue;
            }
            _ => {}
        }
        let next = resolved.join(&part);
        if missing {
            resolved = next;
            continue;
        }
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() => {
                hops += 1;
                if hops > 40 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "too many levels of symbolic links",
                    ));
                }
                let target = std::fs::read_link(&next)?;
                let mut parts: Vec<std::ffi::OsString> = if target.is_absolute() {
                    resolved = PathBuf::new();
                    target
                        .components()
                        .map(|c| c.as_os_str().to_os_string())
                        .collect()
                } else {
                    target
                        .components()
                        .map(|c| c.as_os_str().to_os_string())
                        .collect()
                };
                parts.extend(queue);
                queue = parts.into();
            }
            Ok(_) => resolved = next,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                resolved = next;
                missing = true;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(resolved)
}

/// Normalize a binary specification to its lowercase file stem.
fn normalize_binary(raw: &str) -> String {
    let name = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

fn is_denied_binary(binary: &str) -> bool {
    DEFAULT_DENY_BINARIES
        .iter()
        .any(|d| normalize_binary(d) == binary)
}

/// Should this environment variable be removed before spawning a child process?
pub fn should_sanitize_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if DENY_ENV_EXACT.contains(&upper.as_str()) {
        return true;
    }
    if DENY_ENV_PREFIXES.iter().any(|p| upper.starts_with(p)) {
        return true;
    }
    if DENY_ENV_SUFFIXES.iter().any(|s| upper.ends_with(s)) {
        return true;
    }
    // Variables that clearly carry secrets.
    let lower = name.to_ascii_lowercase();
    lower.contains("secret")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("token")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower.contains("private_key")
        || lower.contains("credential")
}

/// Sanitized copy of the current process environment.
pub fn sanitized_env() -> Vec<(String, String)> {
    std::env::vars()
        .filter(|(name, _)| !should_sanitize_env(name))
        .collect()
}

/// Validate a URL for agent use (SSRF protection).
///
/// Only `http` and `https` are allowed; userinfo is rejected; loopback,
/// private, link-local, metadata, multicast and unspecified IP literals are
/// rejected; `localhost`, `*.localhost`, `*.local`, `*.internal` and
/// single-label / numeric hosts are rejected; dangerous ports are rejected.
pub fn check_url(raw: &str) -> Result<Url, CommandGuardError> {
    let trimmed = raw.trim();
    let url = Url::parse(trimmed)
        .map_err(|_| CommandGuardError::UnsafeUrl(format!("invalid URL: {raw}")))?;
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(CommandGuardError::UnsafeUrl(format!(
            "scheme `{scheme}` is not allowed"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CommandGuardError::UnsafeUrl(
            "credentials in URL are not allowed".into(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| CommandGuardError::UnsafeUrl("URL has no host".into()))?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return Err(CommandGuardError::UnsafeUrl("URL has no host".into()));
    }
    if let Some(port) = url.port() {
        if BLOCKED_PORTS.contains(&port) {
            return Err(CommandGuardError::UnsafeUrl(format!(
                "port {port} is not allowed"
            )));
        }
    }
    // Named blocks.
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "metadata.google.internal"
        || host == "metadata"
        || host == "instance-data"
    {
        return Err(CommandGuardError::UnsafeUrl(format!(
            "host `{host}` is not routable"
        )));
    }
    // IP literals.
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !ip_is_public(ip) {
            return Err(CommandGuardError::UnsafeUrl(format!(
                "IP address `{ip}` is not allowed"
            )));
        }
        return Ok(url);
    }
    // Bracketed IPv6 literals are normalized by Url::host_str without brackets.
    if host.contains(':') {
        if let Ok(ip) = host.parse::<Ipv6Addr>() {
            if !ip_is_public(IpAddr::V6(ip)) {
                return Err(CommandGuardError::UnsafeUrl(format!(
                    "IP address `{ip}` is not allowed"
                )));
            }
        }
    }
    // Numeric / hex / octal IP encodings (e.g. `2130706433`, `0x7f.1`).
    if looks_numeric_host(&host) {
        return Err(CommandGuardError::UnsafeUrl(format!(
            "numeric host `{host}` is not allowed"
        )));
    }
    // Single-label hosts (no dot) are not public DNS names.
    if !host.contains('.') {
        return Err(CommandGuardError::UnsafeUrl(format!(
            "single-label host `{host}` is not allowed"
        )));
    }
    // Need a plausible TLD (letters, or punycode `xn--...`).
    let tld = host.rsplit('.').next().unwrap_or("");
    if tld.len() < 2 || !(tld.chars().all(|c| c.is_ascii_alphabetic()) || tld.starts_with("xn--")) {
        return Err(CommandGuardError::UnsafeUrl(format!(
            "host `{host}` has an invalid TLD"
        )));
    }
    Ok(url)
}

fn looks_numeric_host(host: &str) -> bool {
    // Every dot-separated label is numeric (decimal, hex or octal).
    !host.is_empty()
        && host.split('.').all(|label| {
            !label.is_empty()
                && (label.chars().all(|c| c.is_ascii_digit())
                    || (label.starts_with("0x")
                        && label[2..].chars().all(|c| c.is_ascii_hexdigit())))
        })
}

fn ip_is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => ipv4_is_public(v4),
        IpAddr::V6(v6) => ipv6_is_public(v6),
    }
}

fn ipv4_is_public(ip: Ipv4Addr) -> bool {
    let [a, b, c, d] = ip.octets();
    // Unspecified, loopback, private, link-local, multicast, broadcast,
    // documentation, CGNAT, benchmark, reserved.
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
    {
        return false;
    }
    if ip == Ipv4Addr::new(169, 254, 169, 254) {
        return false;
    }
    // 100.64.0.0/10 (CGNAT / shared address space).
    if a == 100 && (64..=127).contains(&b) {
        return false;
    }
    // 192.0.0.0/24 (IETF protocol assignments).
    if a == 192 && b == 0 && c == 0 {
        return false;
    }
    // 198.18.0.0/15 (benchmarking).
    if a == 198 && (b == 18 || b == 19) {
        return false;
    }
    // 240.0.0.0/4 (reserved).
    if a >= 240 {
        return false;
    }
    // 255.255.255.255 already handled by broadcast.
    let _ = d;
    true
}

fn ipv6_is_public(ip: Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }
    let segs = ip.segments();
    // Unique local fc00::/7, link-local fe80::/10.
    if (segs[0] & 0xfe00) == 0xfc00 || (segs[0] & 0xffc0) == 0xfe80 {
        return false;
    }
    // IPv4-mapped / IPv4-compatible addresses: check the embedded IPv4.
    if let Some(v4) = ip.to_ipv4_mapped() {
        return ipv4_is_public(v4);
    }
    if segs[0] == 0 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0 && segs[4] == 0 {
        if segs[5] == 0xffff {
            let v4 = Ipv4Addr::new(
                (segs[6] >> 8) as u8,
                segs[6] as u8,
                (segs[7] >> 8) as u8,
                segs[7] as u8,
            );
            return ipv4_is_public(v4);
        }
        // ::x.x.x.x (IPv4-compatible, deprecated).
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            segs[6] as u8,
            (segs[7] >> 8) as u8,
            segs[7] as u8,
        );
        if segs[6] == 0 && segs[7] <= 1 {
            return false;
        }
        return ipv4_is_public(v4);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn empty_allow_list_denies_all() {
        let guard = CommandGuard::new(Vec::<String>::new());
        assert!(guard.denies_all());
        let err = guard
            .validate(&argv(&["ls", "-la"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::Denied(_)));
    }

    #[test]
    fn agent_default_allows_dev_commands_and_denies_dangerous() {
        let guard = CommandGuard::agent_default();
        assert!(guard
            .validate(&argv(&["cargo", "test"]), Path::new("."), None)
            .is_ok());
        assert!(guard
            .validate(&argv(&["git", "status"]), Path::new("."), None)
            .is_ok());
        for denied in [
            vec!["rm", "-rf", "x"],
            vec!["curl", "http://example.com"],
            vec!["ssh", "host"],
            vec!["sudo", "ls"],
            vec!["bash", "-c", "ls"],
            vec!["sh", "-c", "ls"],
            vec!["nc", "host", "80"],
        ] {
            let err = guard
                .validate(&argv(&denied), Path::new("."), None)
                .unwrap_err();
            assert!(
                matches!(err, CommandGuardError::Denied(_)),
                "{denied:?} → {err:?}"
            );
        }
    }

    #[test]
    fn denies_patterns_and_shell_metacharacters() {
        let guard = CommandGuard::agent_default();
        let err = guard
            .validate(&argv(&["echo", "$(whoami)"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::Denied(_)));
        let err = guard
            .validate(&argv(&["echo", "`id`"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::Denied(_)));
        let err = guard
            .validate(&argv(&["ls", "a\0b"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::InvalidArgument(_)));
    }

    #[test]
    fn workspace_containment_and_binary_path() {
        let dir = std::env::temp_dir().join(format!(
            "routerai-cmdguard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        let ws = std::fs::canonicalize(dir.join("ws")).unwrap();
        let outside = std::fs::canonicalize(dir.join("outside")).unwrap();
        let guard = CommandGuard::agent_default().with_workspace(&ws);
        assert!(guard.validate(&argv(&["ls"]), &ws, Some(&ws)).is_ok());
        // Prefer an existing sibling directory outside the workspace so the
        // cwd resolution itself succeeds and containment is what rejects it.
        let outside_dir = std::env::temp_dir();
        let err = guard
            .validate(&argv(&["ls"]), &outside_dir, Some(&ws))
            .unwrap_err();
        let _ = outside;
        assert!(matches!(err, CommandGuardError::OutsideWorkspace(_)));
        let err = guard
            .validate(&argv(&["./../../../bin/sh", "-c", "x"]), &ws, Some(&ws))
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::OutsideWorkspace(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_sanitization() {
        for name in [
            "AWS_SECRET_ACCESS_KEY",
            "AZURE_CLIENT_SECRET",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "GITHUB_TOKEN",
            "GH_TOKEN",
            "OPENAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "ROUTERAI_API_KEY",
            "SSH_AUTH_SOCK",
            "MY_SERVICE_TOKEN",
            "CUSTOM_PASSWORD",
            "app_secret_value",
            "SIGNING_KEY",
            "DB_CREDENTIALS",
        ] {
            assert!(should_sanitize_env(name), "{name} should be sanitized");
        }
        for name in ["PATH", "HOME", "CARGO_HOME", "LANG", "TERM"] {
            assert!(!should_sanitize_env(name), "{name} should be kept");
        }
    }

    #[test]
    fn url_ssrf_checks() {
        for ok in [
            "https://api.example.com/v1",
            "http://example.com:8080/x",
            "https://8.8.8.8/dns",
        ] {
            assert!(check_url(ok).is_ok(), "{ok} should be allowed");
        }
        for bad in [
            "ftp://example.com/file",
            "file:///etc/passwd",
            "http://user:pass@example.com/",
            "http://localhost:8080/",
            "http://foo.localhost/",
            "http://printer.local/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://127.0.0.1/",
            "http://10.0.0.1/",
            "http://192.168.1.1/",
            "http://172.16.0.1/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://intranet/",
            "http://example.com:22/",
            "http://example.com:6379/",
            "https://example.com:5432/",
        ] {
            assert!(check_url(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn with_allowed_explicit_is_case_and_exe_insensitive() {
        let guard = CommandGuard::new(["/usr/bin/CARGO.EXE", "touch"]);
        assert!(guard
            .validate(&argv(&["cargo", "-V"]), Path::new("."), None)
            .is_ok());
        assert!(guard
            .validate(&argv(&["touch", "x"]), Path::new("."), None)
            .is_ok());
        // A binary outside the explicit allow-list is denied.
        let err = guard
            .validate(&argv(&["tree"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::Denied(_)));
        let err = guard
            .validate(&argv(&["ls"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::Denied(_)));
        // `sh` is denied by default but allowed when listed explicitly
        // (full shell access is an intentional, documented opt-in).
        let err = CommandGuard::agent_default()
            .validate(&argv(&["sh", "-c", "x"]), Path::new("."), None)
            .unwrap_err();
        assert!(matches!(err, CommandGuardError::Denied(_)));
        let guard2 = CommandGuard::new(["sh", "cargo"]);
        assert!(guard2
            .validate(&argv(&["sh", "-c", "x"]), Path::new("."), None)
            .is_ok());
        assert!(guard2
            .validate(&argv(&["cargo", "-V"]), Path::new("."), None)
            .is_ok());
    }
}
