//! Resolve `owner/repository` from a Git remote URL or from an explicit
//! `owner/repo` argument.
//!
//! Supported remote URL shapes:
//!   * `https://github.com/owner/repo(.git)`
//!   * `http://github.com/owner/repo(.git)`
//!   * `https://user[:token]@github.com/owner/repo(.git)`
//!   * `ssh://git@github.com[:22]/owner/repo(.git)`
//!   * `git@github.com:owner/repo(.git)` (SCP-like syntax)
//!   * `git://github.com/owner/repo(.git)`
//!
//! Credentials embedded in a remote URL are never echoed in errors or logs.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::error::GitError;

use super::error::GitHubError;

/// GitHub host name.
pub const GITHUB_HOST: &str = "github.com";

/// A resolved GitHub repository (`owner/repo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHubRepository {
    pub owner: String,
    pub name: String,
    /// Web URL, e.g. `https://github.com/owner/repo`.
    pub html_url: String,
}

impl GitHubRepository {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// Build from a `owner/repo` or `owner/repo.git` string.
    ///
    /// Each part must be a valid GitHub owner/repository name:
    /// `[A-Za-z0-9_.-]+`, and must not be `.` or `..`. This rejects path
    /// traversal attempts (`../evil`, `a/..`) and whitespace or control
    /// characters before they reach API paths or logs.
    pub fn parse_slug(slug: &str) -> Result<Self, GitHubError> {
        let trimmed = slug.trim();
        let trimmed = trimmed.strip_prefix("github.com/").unwrap_or(trimmed);
        let trimmed = trimmed.trim_end_matches('/');
        let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        let mut parts = trimmed.split('/');
        let owner = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        if parts.next().is_some() || !is_valid_slug_part(owner) || !is_valid_slug_part(name) {
            return Err(GitHubError::UnsupportedRemote(format!(
                "invalid repository slug {slug:?}; expected owner/repo"
            )));
        }
        Ok(Self {
            owner: owner.to_string(),
            name: name.to_string(),
            html_url: format!("https://github.com/{owner}/{name}"),
        })
    }
}

/// Whether `part` is a valid GitHub owner or repository name: non-empty,
/// only ASCII letters, digits, `_`, `.` and `-`, and not `.` or `..`.
fn is_valid_slug_part(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Parse a GitHub remote URL into `GitHubRepository`.
///
/// Returns `UnsupportedRemote` for non-GitHub hosts (with the credential-free
/// URL in the message) — never echoes an embedded token.
pub fn parse_remote_url(url: &str) -> Result<GitHubRepository, GitHubError> {
    let url = url.trim();
    if url.is_empty() {
        return Err(GitHubError::UnsupportedRemote("empty remote URL".into()));
    }
    let (host, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("ssh://"))
        .or_else(|| url.strip_prefix("git://"))
    {
        // Strip optional credentials, then split host[:port] from path.
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        let host = host_port.split(':').next().unwrap_or(host_port);
        (host.to_ascii_lowercase(), path.to_string())
    } else if let Some((left, path)) = url.split_once(':') {
        // SCP-like syntax: git@github.com:owner/repo.git
        // Reject anything with a scheme we don't understand (e.g. `file:`).
        if left.contains('/') {
            return Err(GitHubError::UnsupportedRemote(redact_url(url)));
        }
        let host = left.rsplit_once('@').map(|(_, h)| h).unwrap_or(left);
        (host.to_ascii_lowercase(), path.to_string())
    } else {
        return Err(GitHubError::UnsupportedRemote(redact_url(url)));
    };

    if host != GITHUB_HOST && host != "ssh.github.com" {
        return Err(GitHubError::UnsupportedRemote(format!(
            "remote host is {host}, not {GITHUB_HOST}"
        )));
    }
    let path = path.trim_start_matches('/');
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut segments = path.split('/');
    let owner = segments.next().unwrap_or_default();
    let name = segments.next().unwrap_or_default();
    if segments.next().is_some() || owner.is_empty() || name.is_empty() {
        return Err(GitHubError::UnsupportedRemote(redact_url(&redact_url_raw(
            url,
        ))));
    }
    Ok(GitHubRepository {
        owner: owner.to_string(),
        name: name.to_string(),
        html_url: format!("https://github.com/{owner}/{name}"),
    })
}

/// Remove any `user:pass@` / `user@` credentials from a URL before display.
pub fn redact_url(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        if let Some((_, host)) = authority.rsplit_once('@') {
            return format!("{scheme}://{host}/{path}");
        }
    }
    url.to_string()
}

fn redact_url_raw(url: &str) -> String {
    redact_url(url)
}

/// Determines the target GitHub repository.
pub struct RepositoryResolver;

impl RepositoryResolver {
    /// Resolve from an explicit `owner/repo` override first, then the Git
    /// remote (`origin`, else the first GitHub remote), then an optional
    /// configured default repository.
    pub fn resolve(
        ctx: &ToolContext,
        explicit: Option<&str>,
        default_repository: Option<&str>,
    ) -> Result<GitHubRepository, GitHubError> {
        if let Some(slug) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return GitHubRepository::parse_slug(slug);
        }
        if let Some(repo) = Self::from_git_remotes(ctx)? {
            return Ok(repo);
        }
        if let Some(slug) = default_repository.map(str::trim).filter(|s| !s.is_empty()) {
            return GitHubRepository::parse_slug(slug);
        }
        Err(GitHubError::UnsupportedRemote(
            "no GitHub remote found; pass --repo owner/repo or configure github.repository".into(),
        ))
    }

    /// Read the Git remote configuration from the repository rooted at or above
    /// the workspace. Prefers `origin`, then any GitHub remote.
    pub fn from_git_remotes(ctx: &ToolContext) -> Result<Option<GitHubRepository>, GitHubError> {
        let remotes = git_remote_urls(ctx.workspace())?;
        if remotes.is_empty() {
            return Ok(None);
        }
        // Prefer `origin`.
        if let Some((_, url)) = remotes.iter().find(|(name, _)| name == "origin") {
            if let Ok(repo) = parse_remote_url(url) {
                return Ok(Some(repo));
            }
        }
        for (_, url) in &remotes {
            if let Ok(repo) = parse_remote_url(url) {
                return Ok(Some(repo));
            }
        }
        // Remotes exist but none point to GitHub — report the first one.
        Err(GitHubError::UnsupportedRemote(redact_url(&remotes[0].1)))
    }
}

/// Extract `(name, url)` pairs from the repository config using git2.
fn git_remote_urls(workspace: &Path) -> Result<Vec<(String, String)>, GitHubError> {
    let repo = match git2::Repository::discover(workspace) {
        Ok(r) => r,
        Err(_) => return Ok(Vec::new()),
    };
    let config = repo.config().map_err(GitError::from)?;
    let mut out = Vec::new();
    let mut entries = config.entries(None).map_err(GitError::from)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(GitError::from)?;
        let entry_name = match entry.name() {
            Ok(name) => name.to_string(),
            Err(_) => continue,
        };
        let Some(remote) = entry_name.strip_prefix("remote.") else {
            continue;
        };
        let Some((remote_name, key)) = remote.rsplit_once('.') else {
            continue;
        };
        if key != "url" {
            continue;
        }
        if let Ok(value) = entry.value() {
            out.push((remote_name.to_string(), value.to_string()));
        }
    }
    // Deterministic ordering independent of config file order.
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_parse(url: &str, owner: &str, name: &str) {
        let repo = parse_remote_url(url).unwrap_or_else(|e| panic!("{url}: {e}"));
        assert_eq!(repo.owner, owner, "{url}");
        assert_eq!(repo.name, name, "{url}");
        assert_eq!(repo.html_url, format!("https://github.com/{owner}/{name}"));
    }

    #[test]
    fn parses_https_remote_variants() {
        assert_parse(
            "https://github.com/igornet0/RouterAi",
            "igornet0",
            "RouterAi",
        );
        assert_parse(
            "https://github.com/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
        assert_parse(
            "https://github.com/igornet0/RouterAi/",
            "igornet0",
            "RouterAi",
        );
        assert_parse(
            "https://x-access-token:ghs_secret@github.com/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
        assert_parse("http://github.com/a/b.git", "a", "b");
    }

    #[test]
    fn parses_ssh_remote_variants() {
        assert_parse(
            "git@github.com:igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
        assert_parse("git@github.com:igornet0/RouterAi", "igornet0", "RouterAi");
        assert_parse(
            "ssh://git@github.com/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
        assert_parse(
            "ssh://git@github.com:22/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
        assert_parse(
            "ssh://git@ssh.github.com:443/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
        assert_parse(
            "git://github.com/igornet0/RouterAi.git",
            "igornet0",
            "RouterAi",
        );
    }

    #[test]
    fn rejects_non_github_hosts() {
        let err = parse_remote_url("https://gitlab.com/a/b.git").unwrap_err();
        assert!(matches!(err, GitHubError::UnsupportedRemote(_)));
        let err = parse_remote_url("git@bitbucket.org:a/b.git").unwrap_err();
        assert!(matches!(err, GitHubError::UnsupportedRemote(_)));
        let err = parse_remote_url("/local/path/repo").unwrap_err();
        assert!(matches!(err, GitHubError::UnsupportedRemote(_)));
    }

    #[test]
    fn error_message_never_contains_embedded_token() {
        let err = parse_remote_url("https://user:ghp_TOPSECRET@gitlab.com/a/b.git").unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains("ghp_TOPSECRET"), "{msg}");
        let err = parse_remote_url("https://user:ghp_TOPSECRET@github.com/onlyowner").unwrap_err();
        let msg = err.to_string();
        assert!(!msg.contains("ghp_TOPSECRET"), "{msg}");
    }

    #[test]
    fn parse_slug_variants() {
        let r = GitHubRepository::parse_slug("igornet0/RouterAi").unwrap();
        assert_eq!(r.full_name(), "igornet0/RouterAi");
        let r = GitHubRepository::parse_slug("igornet0/RouterAi.git").unwrap();
        assert_eq!(r.full_name(), "igornet0/RouterAi");
        assert!(GitHubRepository::parse_slug("no-slash").is_err());
        assert!(GitHubRepository::parse_slug("a/b/c").is_err());
        assert!(GitHubRepository::parse_slug("/repo").is_err());
    }

    #[test]
    fn test_parse_slug_rejects_traversal_and_invalid_chars() {
        // SEC-02: `..`, `.`, path separators inside a part, whitespace and
        // special characters are rejected.
        for bad in [
            "../evil",
            "evil/..",
            "../..",
            "./repo",
            "owner/.",
            "a\\b",
            "owner/repo name",
            "own er/repo",
            "owner/repo?x=1",
            "owner/repo#frag",
            "owner/%2e%2e",
            "owner/..",
        ] {
            assert!(
                GitHubRepository::parse_slug(bad).is_err(),
                "slug {bad:?} must be rejected"
            );
        }
        // Valid characters still work.
        for good in ["a/b", "a_b/c-d", "User.Name/repo.git", "github.com/a/b"] {
            assert!(
                GitHubRepository::parse_slug(good).is_ok(),
                "slug {good:?} must be accepted"
            );
        }
    }

    #[test]
    fn resolver_prefers_explicit_slug() {
        let dir = tempfile::TempDir::new().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let repo = RepositoryResolver::resolve(&ctx, Some("foo/bar"), None).unwrap();
        assert_eq!(repo.full_name(), "foo/bar");
    }

    #[test]
    fn resolver_reads_ssh_remote_from_git_config() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("origin", "git@github.com:igornet0/RouterAi.git")
            .unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let resolved = RepositoryResolver::resolve(&ctx, None, None).unwrap();
        assert_eq!(resolved.full_name(), "igornet0/RouterAi");
    }

    #[test]
    fn resolver_reads_https_remote_and_ignores_non_origin_github() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = git2::Repository::init(dir.path()).unwrap();
        repo.remote("upstream", "https://github.com/other/project.git")
            .unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let resolved = RepositoryResolver::resolve(&ctx, None, None).unwrap();
        assert_eq!(resolved.full_name(), "other/project");
    }

    #[test]
    fn resolver_falls_back_to_default_repository() {
        let dir = tempfile::TempDir::new().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let resolved = RepositoryResolver::resolve(&ctx, None, Some("org/fallback")).unwrap();
        assert_eq!(resolved.full_name(), "org/fallback");
    }

    #[test]
    fn resolver_errors_without_remote() {
        let dir = tempfile::TempDir::new().unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let err = RepositoryResolver::resolve(&ctx, None, None).unwrap_err();
        assert!(matches!(err, GitHubError::UnsupportedRemote(_)));
    }
}
