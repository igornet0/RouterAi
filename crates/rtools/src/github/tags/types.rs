//! GitHub git references and tag objects (Git Data API) used by
//! `rtools git tag ...` and `rtools git release ...`.
//!
//! * `GET /repos/{o}/{r}/git/ref/{kind}/{name}` — resolve a ref (`heads` or
//!   `tags`); the name is URL-encoded per segment so slashes in branch names
//!   stay path separators;
//! * `GET /repos/{o}/{r}/git/tags/{sha}` — read an annotated tag object
//!   (tag message, tagger, target commit);
//! * `GET /repos/{o}/{r}/git/commits/{sha}` — read a commit (author, message);
//! * `POST /repos/{o}/{r}/git/tags` — create an annotated tag object;
//! * `POST /repos/{o}/{r}/git/refs` — create a ref (`refs/tags/<name>` or
//!   `refs/heads/<name>`);
//! * `DELETE /repos/{o}/{r}/git/refs/{kind}/{name}` — delete a ref.
//!
//! The payloads here tolerate unknown and nullable fields; the `Tag*Json`
//! types are the stable machine-readable contract.

use serde::{Deserialize, Serialize};

use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;

// ---------------------------------------------------------------------------
// Raw API models
// ---------------------------------------------------------------------------

/// Git object reference (`GET /git/ref/...`, `POST /git/refs`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhGitRef {
    #[serde(default)]
    pub r#ref: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub object: GhGitRefObject,
}

/// The object a ref points to (`type` is `commit` or `tag`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhGitRefObject {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub url: Option<String>,
}

/// Person embedded in a git commit or tag object.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhGitPerson {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
}

/// Annotated tag object (`GET /git/tags/{sha}`, `POST /git/tags`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhGitTagObject {
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub tagger: Option<GhGitPerson>,
    #[serde(default)]
    pub object: GhGitRefObject,
    #[serde(default)]
    pub verification: Option<serde_json::Value>,
}

/// Git commit object (`GET /git/commits/{sha}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhGitCommit {
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub author: Option<GhGitPerson>,
    #[serde(default)]
    pub committer: Option<GhGitPerson>,
    #[serde(default)]
    pub html_url: Option<String>,
}

/// Request body of `POST /git/tags`.
#[derive(Debug, Clone, Serialize)]
pub struct CreateTagObjectRequest {
    pub tag: String,
    pub message: String,
    pub object: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// Request body of `POST /git/refs`.
#[derive(Debug, Clone, Serialize)]
pub struct CreateRefRequest {
    pub r#ref: String,
    pub sha: String,
}

// ---------------------------------------------------------------------------
// Stable output shapes (`--json`)
// ---------------------------------------------------------------------------

/// One tag entry in `tag list` / `tag view` / `tag create` / `tag delete`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagJson {
    /// Tag name without the `refs/tags/` prefix, e.g. `v2.5.0`.
    pub name: String,
    /// Full ref, e.g. `refs/tags/v2.5.0`.
    pub r#ref: String,
    /// `lightweight` (ref points directly to a commit) or `annotated`
    /// (ref points to a tag object with message/tagger).
    pub kind: String,
    /// Commit SHA the tag ultimately points to (peeled for annotated tags).
    pub commit_sha: String,
    /// Annotated tag object SHA, when the tag is annotated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_sha: Option<String>,
    /// Tag message (annotated tags only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Tagger name (annotated tags only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tagger_name: Option<String>,
    /// Tagger email (annotated tags only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tagger_email: Option<String>,
    /// Tagger date (annotated tags) or commit date (lightweight tags).
    pub created_at: Option<String>,
    /// Target commit subject line (first line of the commit message).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_subject: Option<String>,
    /// Target commit author name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_author: Option<String>,
    /// Web URL of the tag/commit on GitHub.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl TagJson {
    pub fn is_annotated(&self) -> bool {
        self.kind == "annotated"
    }
}

/// Response envelope of `tag list`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagListJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<TagJson>,
}

/// Response envelope of `tag view`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagViewJson {
    pub repository: String,
    pub tag: TagJson,
}

/// Response envelope of `tag create` / `tag delete`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagActionJson {
    pub repository: String,
    /// `create` or `delete`.
    pub action: String,
    pub ok: bool,
    pub tag: TagJson,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Options for `tag create`.
#[derive(Debug, Clone)]
pub struct TagCreateOptions {
    pub name: String,
    /// Branch, tag, commit SHA or ref the tag should point to (default `main`
    /// is applied by the CLI).
    pub target: String,
    /// Annotated tag message; when present an annotated tag object is created
    /// first and the ref points to it.
    pub message: Option<String>,
}

/// Validation of a tag name.
///
/// Rejects empty names, path separators / whitespace / control characters and
/// the characters git forbids in ref names (`~^:?*[\\`), leading/trailing
/// slashes or dots, `..`, `@{`, and a trailing `.lock`.
pub fn validate_tag_name(name: &str) -> Result<String, GitHubError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(GitHubError::Validation {
            status: 0,
            message: "tag name is required".into(),
        });
    }
    if let Some(rest) = trimmed.strip_prefix("refs/tags/") {
        if rest.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "tag name is required".into(),
            });
        }
        return validate_tag_name(rest);
    }
    let invalid_char = |c: char| {
        c.is_control() || c.is_whitespace() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    };
    if trimmed.contains("..") || trimmed.contains("@{") || trimmed.contains("//") {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!(
                "invalid tag name {trimmed:?}: must not contain \"..\", \"@{{\" or \"//\""
            ),
        });
    }
    if let Some(c) = trimmed.chars().find(|c| invalid_char(*c)) {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!("invalid tag name {trimmed:?}: character {c:?} is not allowed"),
        });
    }
    if trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("/.")
    {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!(
                "invalid tag name {trimmed:?}: must not start/end with '/' or '.', contain '/.', or end with '.lock'"
            ),
        });
    }
    if trimmed == "@" {
        return Err(GitHubError::Validation {
            status: 0,
            message: "invalid tag name \"@\"".into(),
        });
    }
    Ok(trimmed.to_string())
}

/// Whether a name looks like a commit SHA (7–40 hex characters).
pub fn is_commit_sha(s: &str) -> bool {
    let s = s.trim();
    (7..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// URL-encode a ref name while keeping `/` as a path separator.
pub fn encode_ref_name(name: &str) -> String {
    name.split('/')
        .map(urlencode_path_segment)
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_name_validation() {
        assert_eq!(validate_tag_name("v2.5.0").unwrap(), "v2.5.0");
        assert_eq!(validate_tag_name("refs/tags/v2.5.0").unwrap(), "v2.5.0");
        assert_eq!(
            validate_tag_name("release/v2.5.0").unwrap(),
            "release/v2.5.0"
        );
        for bad in [
            "",
            "  ",
            "a..b",
            "a b",
            "a~b",
            "a^b",
            "a:b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "/v1",
            "v1/",
            ".v1",
            "v1.",
            "v1.lock",
            "a/..b",
            "a@{0}",
            "@",
            "refs/tags/",
        ] {
            assert!(
                validate_tag_name(bad).is_err(),
                "expected {bad:?} to be invalid"
            );
        }
    }

    #[test]
    fn commit_sha_detection() {
        assert!(is_commit_sha("abc1234"));
        assert!(is_commit_sha(&"a".repeat(40)));
        assert!(!is_commit_sha("main"));
        assert!(!is_commit_sha("abc123"));
        assert!(!is_commit_sha(&"g".repeat(40)));
    }

    #[test]
    fn ref_encoding_keeps_slashes() {
        assert_eq!(encode_ref_name("release/v2.5.0"), "release/v2.5.0");
        assert_eq!(encode_ref_name("a b/c#d"), "a%20b/c%23d");
    }
}
