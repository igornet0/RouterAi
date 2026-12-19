//! GitHub Release management on top of the shared [`GitHubClient`]:
//! releases, tags (`git tag ...`), release assets, changelog generation and
//! release validation.
//!
//! All networking lives in `GitHubClient` (the same HTTP client used by the
//! Issue/Milestone/Label/PR/Actions services); this layer validates inputs,
//! builds the GitHub REST requests and maps payloads into stable
//! `Release*Json` results.
//!
//! Submodules:
//!   * [`types`] — raw API payloads, `--json` shapes and options;
//!   * [`operations`] — list/latest/view/create/edit/delete;
//!   * [`assets`] — list, streaming upload/download with verification, delete;
//!   * [`notes`] — deterministic changelog generator;
//!   * [`validation`] — release readiness checks (never publishes).

pub mod assets;
pub mod notes;
pub mod operations;
pub mod types;
pub mod validation;

use crate::github::client::GitHubClient;

pub use assets::{
    file_sha256, format_bytes, guess_mime_type, parse_sha256_digest, DEFAULT_MAX_ASSET_BYTES,
};
pub use notes::{
    categorize_pr, category_for_label, category_for_text, extract_issue_refs,
    generate_changelog_markdown, render_changelog_markdown,
};
pub use types::{
    effective_release_state, parse_make_latest, ChangelogCategory, ChangelogContributorJson,
    ChangelogEntryJson, ChangelogJson, ChangelogOptions, CreateReleaseRequest, GhRelease,
    GhReleaseAsset, ProgressFn, ReleaseAssetDeleteJson, ReleaseAssetJson,
    ReleaseAssetUploadOptions, ReleaseAssetsJson, ReleaseCreateOptions, ReleaseDeleteJson,
    ReleaseDownloadJson, ReleaseDownloadOptions, ReleaseDownloadedFileJson, ReleaseEditOptions,
    ReleaseJson, ReleaseListJson, ReleaseListOptions, ReleaseNotesOptions, ReleaseResultJson,
    ReleaseUploadJson, ReleaseValidateJson, ReleaseValidateOptions, ReleaseValidationCheckJson,
    ReleaseValidationJson, ReleaseViewJson, TagRefJson, UpdateReleaseRequest,
};

/// GitHub release operations (`rtools git release ...`).
#[derive(Debug, Clone)]
pub struct ReleaseService {
    client: GitHubClient,
}

impl ReleaseService {
    pub fn new(client: GitHubClient) -> Self {
        Self { client }
    }

    /// Underlying client (shared with the other GitHub services).
    pub fn client(&self) -> &GitHubClient {
        &self.client
    }
}
