//! GitHub-level operations on top of [`GitHubClient`]:
//!
//! * connectivity / token / repository check (`rtools git github check`),
//! * repository information (`rtools git repo info` / `repo url`).
//!
//! These functions are independent of the CLI so RouterAi agents can call
//! them directly.

use serde::{Deserialize, Serialize};

use super::client::GitHubClient;
use super::error::GitHubError;
use super::repo::GitHubRepository;
use super::types::GhUser;

/// Raw GitHub repository payload (only the fields we need).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct GhRepo {
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub fork: bool,
}

/// Stable JSON output for `rtools git github check`.
///
/// `status` is one of `"ok"`, `"unauthenticated"` or `"error"` so scripts can
/// branch on a single field while still inspecting the individual checks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubCheckJson {
    /// API base URL that was probed.
    pub api_url: String,
    /// Overall result: `ok` | `unauthenticated` | `error`.
    pub status: String,
    /// GitHub API reachable and returned a valid response.
    pub api_reachable: bool,
    /// Whether a token was configured at all.
    pub token_present: bool,
    /// Whether the token was accepted by `GET /user`.
    pub token_valid: bool,
    /// Login of the authenticated user (when the token is valid).
    pub username: Option<String>,
    /// Target repository (`owner/repo`), when one could be resolved.
    pub repository: Option<String>,
    /// Whether the repository is accessible with the current credentials.
    pub repository_accessible: bool,
    /// Human-readable failure reason(s), when `status == "error"`.
    pub message: Option<String>,
}

impl GitHubCheckJson {
    /// Exit status for the CLI: `0` for `ok` and for `unauthenticated`
    /// (public read-only mode — the API and repository checks passed, only no
    /// token is configured), `1` for `error`.
    pub fn passed(&self) -> bool {
        self.status != "error"
    }
}

/// Stable JSON output for `rtools git repo info`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoInfoJson {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_branch: Option<String>,
    pub private: bool,
}

/// Stable JSON output for `rtools git repo url`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoUrlJson {
    pub owner: String,
    pub name: String,
    pub full_name: String,
    pub url: String,
}

/// Client-level GitHub operations.
#[derive(Debug, Clone)]
pub struct GitHubService {
    client: GitHubClient,
}

impl GitHubService {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    pub fn client(&self) -> &GitHubClient {
        &self.client
    }

    /// Return the authenticated user (`GET /user`). Requires a valid token.
    pub async fn authenticated_user(&self) -> Result<GhUser, GitHubError> {
        self.client.get_json("/user", &[]).await
    }

    /// Check that the API is reachable. Any HTTP response (even 401/404)
    /// proves connectivity; only transport errors or 5xx fail.
    pub async fn ping(&self) -> Result<(), GitHubError> {
        match self.client.get_json::<serde_json::Value>("/", &[]).await {
            Ok(_) => Ok(()),
            Err(e @ GitHubError::Network(_)) | Err(e @ GitHubError::Timeout { .. }) => Err(e),
            Err(_) => Ok(()),
        }
    }

    /// Check API reachability, token validity and repository accessibility.
    ///
    /// All checks that can run are attempted (an invalid token still lets us
    /// report whether the repository is publicly readable). `status` is:
    /// * `"ok"` — API reachable, token valid, repository accessible (or no
    ///   repository was requested);
    /// * `"unauthenticated"` — API reachable, repository accessible, but no
    ///   token configured (public read-only mode);
    /// * `"error"` — anything failed (see `message`).
    pub async fn check(&self, repo: Option<&GitHubRepository>) -> GitHubCheckJson {
        let mut out = GitHubCheckJson {
            api_url: self.client.api_base().to_string(),
            status: "error".into(),
            api_reachable: false,
            token_present: self.client.has_token(),
            token_valid: false,
            username: None,
            repository: repo.map(|r| r.full_name()),
            repository_accessible: false,
            message: None,
        };

        // 1. API reachability (transport-level).
        if let Err(e) = self.ping().await {
            out.message = Some(format!("GitHub API is not reachable: {e}"));
            return out;
        }
        out.api_reachable = true;

        // 2. Token validity. Without a token we skip `/user` (it would 401).
        let mut token_error: Option<String> = None;
        if out.token_present {
            match self.authenticated_user().await {
                Ok(user) => {
                    out.token_valid = true;
                    out.username = Some(user.login);
                }
                Err(GitHubError::Unauthorized { .. }) => {
                    token_error = Some("token was rejected by GitHub (invalid or expired)".into());
                }
                Err(GitHubError::RateLimited { .. }) => {
                    token_error = Some("GitHub rate limit exceeded while checking token".into());
                }
                Err(e) => {
                    token_error = Some(format!("token check failed: {e}"));
                }
            }
        }

        // 3. Repository accessibility `GET /repos/{owner}/{repo}`.
        let mut repo_error: Option<String> = None;
        if let Some(repo) = repo {
            let path = format!("/repos/{}/{}", repo.owner, repo.name);
            match self.client.get_json::<GhRepo>(&path, &[]).await {
                Ok(_) => out.repository_accessible = true,
                Err(GitHubError::NotFound { .. }) => {
                    repo_error = Some(format!(
                        "repository {} not found or not accessible",
                        repo.full_name()
                    ));
                }
                Err(GitHubError::Unauthorized { .. }) => {
                    repo_error = Some(format!(
                        "not authorized to access repository {}",
                        repo.full_name()
                    ));
                }
                Err(e) => {
                    repo_error = Some(format!("repository check failed: {e}"));
                }
            }
        }

        out.status = if token_error.is_none() && repo_error.is_none() {
            if out.token_present {
                "ok".into()
            } else {
                "unauthenticated".into()
            }
        } else {
            "error".into()
        };
        let messages: Vec<String> = [token_error, repo_error].into_iter().flatten().collect();
        if !messages.is_empty() {
            out.message = Some(messages.join("; "));
        }
        out
    }

    /// Fetch repository metadata (`GET /repos/{owner}/{repo}`).
    pub async fn repo_info(&self, repo: &GitHubRepository) -> Result<RepoInfoJson, GitHubError> {
        let path = format!("/repos/{}/{}", repo.owner, repo.name);
        let gh: GhRepo = self.client.get_json(&path, &[]).await?;
        Ok(RepoInfoJson {
            owner: repo.owner.clone(),
            name: repo.name.clone(),
            full_name: if gh.full_name.is_empty() {
                repo.full_name()
            } else {
                gh.full_name
            },
            url: if gh.html_url.is_empty() {
                repo.html_url.clone()
            } else {
                gh.html_url
            },
            description: gh.description,
            default_branch: gh.default_branch,
            private: gh.private,
        })
    }
}

/// Build the `repo url` payload without any network call.
pub fn repo_url_json(repo: &GitHubRepository) -> RepoUrlJson {
    RepoUrlJson {
        owner: repo.owner.clone(),
        name: repo.name.clone(),
        full_name: repo.full_name(),
        url: repo.html_url.clone(),
    }
}
