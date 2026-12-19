//! GitHub tag management on top of the shared [`GitHubClient`].
//!
//! All networking lives in `GitHubClient` (the same HTTP client used by the
//! Issue/Milestone/Label/PR/Actions services); this layer validates inputs,
//! builds the GitHub REST requests (Git Data API: `/git/refs`, `/git/tags`,
//! `/git/commits`) and maps payloads into stable `Tag*Json` results.
//!
//! Submodules:
//!   * [`types`] — raw API payloads, `--json` shapes and tag-name validation;
//!   * `operations` — list/view/create/delete.

pub mod operations;
pub mod types;

use crate::github::client::GitHubClient;

pub use types::{
    encode_ref_name, is_commit_sha, validate_tag_name, CreateRefRequest, CreateTagObjectRequest,
    GhGitCommit, GhGitPerson, GhGitRef, GhGitRefObject, GhGitTagObject, TagActionJson,
    TagCreateOptions, TagJson, TagListJson, TagViewJson,
};

/// GitHub tag operations (`rtools git tag ...`).
#[derive(Debug, Clone)]
pub struct TagService {
    client: GitHubClient,
}

impl TagService {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    /// Underlying client (shared with the other GitHub services).
    pub fn client(&self) -> &GitHubClient {
        &self.client
    }
}
