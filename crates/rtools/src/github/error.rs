//! Domain errors for the GitHub Issues integration (`github.*`).
//!
//! Error messages never contain credentials: tokens are only ever held in
//! `secrecy::SecretString` and are never interpolated into messages.

use crate::git::error::GitError;
use crate::registry::ToolError;

/// Retry window reported by GitHub on a rate-limit response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    /// HTTP status: `403` (secondary/abuse limit) or `429` (too many requests).
    pub status: u16,
    /// Seconds until the limit resets, when GitHub told us (`Retry-After` or
    /// `X-RateLimit-Reset`).
    pub retry_after_seconds: Option<u64>,
    /// `X-RateLimit-Remaining` value at the time of the response.
    pub remaining: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum GitHubError {
    #[error("GitHub authentication failed ({status}): {message}")]
    Unauthorized { status: u16, message: String },

    #[error("GitHub resource not found ({status}): {message}")]
    NotFound { status: u16, message: String },

    #[error("GitHub validation failed ({status}): {message}")]
    Validation { status: u16, message: String },

    #[error("GitHub conflict ({status}): {message}")]
    Conflict { status: u16, message: String },

    #[error("GitHub rate limit exceeded ({status}); retry after {retry_after_seconds}s")]
    RateLimited {
        status: u16,
        retry_after_seconds: u64,
    },

    #[error("GitHub API error ({status}): {message}")]
    Api { status: u16, message: String },

    #[error("GitHub request timed out after {seconds}s")]
    Timeout { seconds: u64 },

    #[error("GitHub network error: {0}")]
    Network(String),

    #[error("invalid GitHub API response: {0}")]
    Decode(String),

    #[error("GitHub token is not configured; set GITHUB_TOKEN or configure github.token")]
    MissingToken,

    #[error("repository is not hosted on GitHub: {0}")]
    UnsupportedRemote(String),

    #[error("git error: {0}")]
    Git(#[from] GitError),

    #[error("tool error: {0}")]
    Tool(#[from] ToolError),
}

impl GitHubError {
    /// Map an HTTP status + parsed GitHub error message to a domain error.
    pub fn from_status(status: u16, message: String, rate: Option<RateLimit>) -> Self {
        if let Some(rate) = rate {
            return GitHubError::RateLimited {
                status: rate.status,
                retry_after_seconds: rate.retry_after_seconds.unwrap_or(60),
            };
        }
        match status {
            401 => GitHubError::Unauthorized { status, message },
            403 => GitHubError::Unauthorized { status, message },
            404 => GitHubError::NotFound { status, message },
            409 => GitHubError::Conflict { status, message },
            422 => GitHubError::Validation { status, message },
            _ => GitHubError::Api { status, message },
        }
    }
}

impl From<reqwest::Error> for GitHubError {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            // The timeout duration is not carried by reqwest::Error; the client
            // substitutes its configured value when it can.
            return GitHubError::Timeout { seconds: 0 };
        }
        // `reqwest::Error::to_string()` includes only the URL and reason; the
        // Authorization header is never part of it.
        GitHubError::Network(e.to_string())
    }
}

impl From<GitHubError> for ToolError {
    fn from(e: GitHubError) -> Self {
        match e {
            GitHubError::Unauthorized { .. } => ToolError::PermissionDenied(e.to_string()),
            GitHubError::Validation { .. } => ToolError::InvalidArguments(e.to_string()),
            GitHubError::NotFound { .. } => ToolError::InvalidArguments(e.to_string()),
            GitHubError::Conflict { .. } => ToolError::InvalidArguments(e.to_string()),
            other => ToolError::Execution(other.to_string()),
        }
    }
}
