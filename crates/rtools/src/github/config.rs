//! GitHub authentication and endpoint configuration.
//!
//! Resolution order for the Personal Access Token:
//!   1. `GITHUB_TOKEN` environment variable (highest priority),
//!   2. `token` in the configuration file,
//!   3. `token_env` (default `GITHUB_TOKEN`) — only relevant when the config
//!      was loaded explicitly and names another variable.
//!
//! Configuration file lookup (first match wins):
//!   * `$RTOOLS_GITHUB_CONFIG` — explicit path,
//!   * `$XDG_CONFIG_HOME/rtools/github.toml`,
//!   * `~/.config/rtools/github.toml`.
//!
//! Tokens are held as `SecretString` and are never logged or printed. The
//! configuration file is expected to live *outside* the repository with
//! owner-only permissions (warned about when world-readable on Unix).

use std::path::{Path, PathBuf};

use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;

use super::error::GitHubError;

/// Default GitHub REST API base URL.
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
/// Default environment variable carrying the token.
pub const DEFAULT_TOKEN_ENV: &str = "GITHUB_TOKEN";

/// File-format configuration (`github.toml`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitHubConfigFile {
    /// Personal Access Token. Prefer the environment variable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Name of the environment variable that holds the token
    /// (default `GITHUB_TOKEN`).
    pub token_env: Option<String>,
    /// Optional override of the REST API base URL (e.g. GitHub Enterprise).
    pub api_base: Option<String>,
    /// Optional default `owner/repo` when the git remote is unavailable.
    pub repository: Option<String>,
}

/// Resolved runtime configuration.
#[derive(Debug, Clone)]
pub struct GitHubConfig {
    token: Option<SecretString>,
    api_base: String,
    default_repository: Option<String>,
}

impl GitHubConfig {
    /// Resolve configuration from the environment and the user config file.
    ///
    /// `GITHUB_TOKEN` always wins over the config file so that a token can be
    /// injected per-process (CI, shell one-off, tests) without editing files.
    pub fn load() -> Self {
        let file = load_config_file();
        Self::from_file_and_env(file)
    }

    /// Build from an explicit config file and environment lookup.
    pub fn from_file_and_env(file: Option<GitHubConfigFile>) -> Self {
        let file = file.unwrap_or_default();
        let token = resolve_token(&file, |k| std::env::var(k).ok());
        let api_base = file
            .api_base
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_API_BASE.to_string());
        let default_repository = file
            .repository
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string());
        Self {
            token: token.map(|s| SecretString::new(s.into())),
            api_base,
            default_repository,
        }
    }

    /// Build with an explicit token (tests, library usage).
    pub fn with_token(token: impl Into<String>) -> Self {
        Self {
            token: Some(SecretString::new(token.into().into())),
            api_base: DEFAULT_API_BASE.to_string(),
            default_repository: None,
        }
    }

    /// Build against a custom API base URL with an explicit token.
    pub fn with_token_and_base(token: impl Into<String>, api_base: impl Into<String>) -> Self {
        Self {
            token: Some(SecretString::new(token.into().into())),
            api_base: api_base.into(),
            default_repository: None,
        }
    }

    /// Token, if configured.
    pub fn token(&self) -> Option<&SecretString> {
        self.token.as_ref()
    }

    /// API base URL without a trailing slash.
    pub fn api_base(&self) -> &str {
        self.api_base.trim_end_matches('/')
    }

    /// Optional fallback `owner/repo`.
    pub fn default_repository(&self) -> Option<&str> {
        self.default_repository.as_deref()
    }

    /// Require a token, returning `MissingToken` otherwise.
    pub fn require_token(&self) -> Result<&SecretString, GitHubError> {
        self.token.as_ref().ok_or(GitHubError::MissingToken)
    }

    /// Parse & set a token from a raw string. Kept small so callers do not
    /// have to touch `SecretString` directly.
    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token.map(|s| SecretString::new(s.into()));
    }
}

/// Resolve the token using the documented precedence.
///
/// `getenv` is a closure so tests can exercise precedence without mutating the
/// process environment.
pub fn resolve_token(
    file: &GitHubConfigFile,
    getenv: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let non_empty = |s: String| {
        let t = s.trim().to_string();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    };
    if let Some(v) = getenv(DEFAULT_TOKEN_ENV).and_then(non_empty) {
        return Some(v);
    }
    if let Some(env_name) = file
        .token_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(v) = getenv(env_name).and_then(non_empty) {
            return Some(v);
        }
    }
    file.token.as_deref().map(str::trim).and_then(|s| {
        if s.is_empty() {
            None
        } else {
            Some(s.to_string())
        }
    })
}

/// Locate the config file per the documented lookup order.
pub fn config_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("RTOOLS_GITHUB_CONFIG") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("rtools").join("github.toml"));
        }
    }
    let home = std::env::var("HOME").ok()?;
    if home.trim().is_empty() {
        return None;
    }
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("rtools")
            .join("github.toml"),
    )
}

fn load_config_file() -> Option<GitHubConfigFile> {
    let path = config_path()?;
    parse_config_file(&path)
}

fn parse_config_file(path: &Path) -> Option<GitHubConfigFile> {
    let content = std::fs::read_to_string(path).ok()?;
    warn_if_world_readable(path);
    match toml::from_str::<GitHubConfigFile>(&content) {
        Ok(cfg) => Some(cfg),
        Err(e) => {
            // Report the parse error without echoing the file contents (it may
            // contain a token).
            eprintln!("warning: failing to parse {}: {e}", path.display());
            None
        }
    }
}

#[cfg(unix)]
fn warn_if_world_readable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().mode() & 0o077 != 0 {
            eprintln!(
                "warning: {} is readable by group/others; run `chmod 600 {}` \
                 (it may contain a GitHub token)",
                path.display(),
                path.display()
            );
        }
    }
}

#[cfg(not(unix))]
fn warn_if_world_readable(_path: &Path) {}

/// Extract the token value out of a `SecretString` without ever printing it.
pub fn token_value(token: &SecretString) -> String {
    token.expose_secret().to_string()
}

/// Copy the token into a zeroizing buffer (SEC-08) so the plaintext does not
/// outlive the client's `Authorization` header construction.
pub fn token_zeroizing(token: &SecretString) -> zeroize::Zeroizing<String> {
    zeroize::Zeroizing::new(token.expose_secret().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_debug_redacts_token_and_zeroizing_copy_roundtrips() {
        let secret = SecretString::from("super-secret-token".to_string());
        let copy = token_zeroizing(&secret);
        assert_eq!(copy.as_str(), "super-secret-token");
        let client = crate::github::client::GitHubClient::build(
            "https://api.github.com",
            Some(copy),
            std::time::Duration::from_secs(1),
        )
        .unwrap();
        let rendered = format!("{client:?}");
        assert!(!rendered.contains("super-secret-token"), "{rendered}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
    }

    #[test]
    fn env_token_wins_over_file_token() {
        let file = GitHubConfigFile {
            token: Some("file-token".into()),
            ..Default::default()
        };
        let got = resolve_token(&file, |k| (k == "GITHUB_TOKEN").then(|| "env-token".into()));
        assert_eq!(got.as_deref(), Some("env-token"));
    }

    #[test]
    fn file_token_used_when_env_missing() {
        let file = GitHubConfigFile {
            token: Some("  file-token  ".into()),
            ..Default::default()
        };
        let got = resolve_token(&file, |_| None);
        assert_eq!(got.as_deref(), Some("file-token"));
    }

    #[test]
    fn empty_env_token_falls_back_to_file() {
        let file = GitHubConfigFile {
            token: Some("file-token".into()),
            ..Default::default()
        };
        let got = resolve_token(&file, |_| Some("   ".into()));
        assert_eq!(got.as_deref(), Some("file-token"));
    }

    #[test]
    fn custom_token_env_is_honoured() {
        let file = GitHubConfigFile {
            token_env: Some("MY_GH_TOKEN".into()),
            ..Default::default()
        };
        let got = resolve_token(&file, |k| (k == "MY_GH_TOKEN").then(|| "custom".into()));
        assert_eq!(got.as_deref(), Some("custom"));
    }

    #[test]
    fn missing_token_is_error_and_message_never_leaks() {
        let cfg = GitHubConfig::from_file_and_env(Some(GitHubConfigFile::default()));
        assert!(cfg.token().is_none());
        let err = cfg.require_token().unwrap_err();
        assert!(matches!(err, GitHubError::MissingToken));
        assert!(err.to_string().contains("GITHUB_TOKEN"));
    }

    #[test]
    fn config_struct_debug_does_not_include_token() {
        let cfg = GitHubConfig::with_token("super-secret-token");
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("super-secret-token"));
    }

    #[test]
    fn config_file_parse_and_deny_unknown_fields() {
        let cfg: GitHubConfigFile = toml::from_str("token = \"x\"\n").unwrap();
        assert_eq!(cfg.token.as_deref(), Some("x"));
        let bad = toml::from_str::<GitHubConfigFile>("nope = 1\n");
        assert!(bad.is_err());
    }
}
