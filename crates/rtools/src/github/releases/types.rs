//! GitHub Releases payloads and the stable `--json` shapes.
//!
//! Raw API models (`GhRelease`, `GhReleaseAsset`) tolerate unknown and
//! nullable fields. The `Release*Json` types are the stable machine-readable
//! contract.

use serde::{Deserialize, Serialize};

use crate::github::error::GitHubError;

// ---------------------------------------------------------------------------
// Raw API models
// ---------------------------------------------------------------------------

/// Release asset (`GET /releases/{id}/assets`, upload response).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GhReleaseAsset {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub download_count: Option<u64>,
    #[serde(default)]
    pub state: Option<String>,
    /// `sha256:<hex>` when GitHub provides a digest for the asset.
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub browser_download_url: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Release object (`GET /releases/...`, `POST /releases`, `PATCH /releases/{id}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GhRelease {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub target_commitish: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub upload_url: Option<String>,
    #[serde(default)]
    pub assets_url: Option<String>,
    #[serde(default)]
    pub assets: Vec<GhReleaseAsset>,
    #[serde(default)]
    pub tarball_url: Option<String>,
    #[serde(default)]
    pub zipball_url: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub author: Option<crate::github::types::GhUser>,
    #[serde(default)]
    pub make_latest: Option<String>,
}

/// Request body of `POST /releases`.
#[derive(Debug, Clone, Serialize)]
pub struct CreateReleaseRequest {
    pub tag_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_commitish: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generate_release_notes: Option<bool>,
}

/// Request body of `PATCH /releases/{id}`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpdateReleaseRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tag_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_commitish: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prerelease: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub make_latest: Option<String>,
}

// ---------------------------------------------------------------------------
// Stable output shapes (`--json`)
// ---------------------------------------------------------------------------

/// One release asset in `release view` / `release assets` / upload responses.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAssetJson {
    pub id: u64,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub content_type: String,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_download_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl ReleaseAssetJson {
    pub fn from_api(a: &GhReleaseAsset) -> Self {
        Self {
            id: a.id,
            name: a.name.clone(),
            label: a.label.clone().filter(|l| !l.is_empty()),
            content_type: a.content_type.clone(),
            size: a.size,
            download_count: a.download_count,
            state: a.state.clone(),
            digest: a.digest.clone().filter(|d| !d.is_empty()),
            browser_download_url: a.browser_download_url.clone(),
            url: a.url.clone(),
            created_at: a.created_at.clone(),
            updated_at: a.updated_at.clone(),
        }
    }
}

/// Effective state of a release: `draft`, `prerelease` or `published`.
pub fn effective_release_state(r: &GhRelease) -> String {
    if r.draft {
        "draft".to_string()
    } else if r.prerelease {
        "prerelease".to_string()
    } else {
        "published".to_string()
    }
}

/// Stable JSON shape of a release.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseJson {
    pub id: u64,
    pub tag_name: String,
    /// `draft` | `prerelease` | `published`.
    pub state: String,
    pub draft: bool,
    pub prerelease: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_commitish: Option<String>,
    pub body: String,
    pub assets: Vec<ReleaseAssetJson>,
    pub assets_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upload_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
}

impl ReleaseJson {
    pub fn from_api(r: &GhRelease) -> Self {
        let assets: Vec<ReleaseAssetJson> =
            r.assets.iter().map(ReleaseAssetJson::from_api).collect();
        Self {
            id: r.id,
            tag_name: r.tag_name.clone(),
            state: effective_release_state(r),
            draft: r.draft,
            prerelease: r.prerelease,
            title: r.name.clone().filter(|n| !n.is_empty()),
            target_commitish: r.target_commitish.clone().filter(|t| !t.is_empty()),
            body: r.body.clone().unwrap_or_default(),
            assets_count: assets.len(),
            assets,
            url: r.html_url.clone(),
            upload_url: r.upload_url.clone(),
            author: r
                .author
                .as_ref()
                .map(|a| a.login.clone())
                .filter(|l| !l.is_empty()),
            created_at: r.created_at.clone(),
            published_at: r.published_at.clone(),
        }
    }
}

/// Response envelope of `release list`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseListJson {
    pub repository: String,
    pub count: usize,
    pub items: Vec<ReleaseJson>,
}

/// Response envelope of `release view` / `release latest`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseViewJson {
    pub repository: String,
    pub release: ReleaseJson,
}

/// Response envelope of `release create` / `release edit`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseResultJson {
    pub repository: String,
    /// `create` or `edit`.
    pub action: String,
    pub ok: bool,
    pub release: ReleaseJson,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Response envelope of `release delete`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseDeleteJson {
    pub repository: String,
    pub action: String,
    pub ok: bool,
    pub id: u64,
    pub tag_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Options for `release list`.
#[derive(Debug, Clone, Default)]
pub struct ReleaseListOptions {
    /// Maximum releases to return (`0` = all, paginated).
    pub limit: usize,
    /// Fetch a single page.
    pub page: Option<u32>,
    /// Only draft releases.
    pub draft: bool,
    /// Only prereleases.
    pub prerelease: bool,
    /// Only published (non-draft, non-prerelease) releases.
    pub published: bool,
}

/// Options for `release create`.
#[derive(Debug, Clone, Default)]
pub struct ReleaseCreateOptions {
    pub tag_name: String,
    /// Branch or commit the tag is created from when the tag does not exist
    /// yet (GitHub's `target_commitish`).
    pub target: Option<String>,
    pub title: Option<String>,
    /// Release notes body (`--notes` / `--notes-file`).
    pub body: Option<String>,
    pub draft: bool,
    pub prerelease: bool,
    /// Ask GitHub to generate release notes (`--generate-notes`).
    pub generate_notes: bool,
}

/// Options for `release edit`.
#[derive(Debug, Clone, Default)]
pub struct ReleaseEditOptions {
    /// Rename the tag (`--tag`).
    pub tag_name: Option<String>,
    pub target: Option<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    /// `Some(true)` publishes a draft, `Some(false)` turns a release into a
    /// draft.
    pub draft: Option<bool>,
    pub prerelease: Option<bool>,
    /// `latest` | `true` | `false` (`--make-latest`).
    pub make_latest: Option<String>,
    /// Generate notes on edit (not supported by GitHub's PATCH; reserved).
    pub generate_notes: bool,
}

impl ReleaseEditOptions {
    pub fn is_empty(&self) -> bool {
        self.tag_name.is_none()
            && self.target.is_none()
            && self.title.is_none()
            && self.body.is_none()
            && self.draft.is_none()
            && self.prerelease.is_none()
            && self.make_latest.is_none()
            && !self.generate_notes
    }
}

/// `make_latest` accepts `true|false|legacy` (`--make-latest`).
pub fn parse_make_latest(value: &str) -> Result<String, GitHubError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "1" => Ok("true".into()),
        "false" | "no" | "0" => Ok("false".into()),
        "legacy" => Ok("legacy".into()),
        other => Err(GitHubError::Validation {
            status: 0,
            message: format!("invalid --make-latest {other:?}; expected true|false|legacy"),
        }),
    }
}

// ---------------------------------------------------------------------------
// Release assets
// ---------------------------------------------------------------------------

/// Progress callback `(bytes_done, total_bytes)` used by upload/download.
pub type ProgressFn = dyn Fn(u64, u64) + Send + Sync;

/// Options for `release upload`.
pub struct ReleaseAssetUploadOptions {
    /// Local file to upload (streamed from disk).
    pub file: std::path::PathBuf,
    /// Override the asset name (defaults to the file name).
    pub name: Option<String>,
    /// Override the detected MIME type.
    pub content_type: Option<String>,
    /// Replace an existing asset with the same name.
    pub clobber: bool,
    /// Maximum accepted file size in bytes (`None` = 2 GiB default).
    pub max_bytes: Option<u64>,
    /// Optional progress callback.
    pub progress: Option<std::sync::Arc<ProgressFn>>,
}

impl std::fmt::Debug for ReleaseAssetUploadOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReleaseAssetUploadOptions")
            .field("file", &self.file)
            .field("name", &self.name)
            .field("content_type", &self.content_type)
            .field("clobber", &self.clobber)
            .field("max_bytes", &self.max_bytes)
            .field("progress", &self.progress.as_ref().map(|_| "<fn>"))
            .finish()
    }
}

/// Options for `release download`.
pub struct ReleaseDownloadOptions {
    /// Target directory (defaults to the current directory).
    pub output: Option<std::path::PathBuf>,
    /// Download only this asset (by name).
    pub asset: Option<String>,
    /// Overwrite existing files instead of skipping them.
    pub clobber: bool,
    /// Maximum accepted download size in bytes (defaults to
    /// [`DEFAULT_MAX_ASSET_BYTES`]; `0` means "only the reported asset size").
    /// A larger `Content-Length` or streamed body is rejected before it is
    /// moved into place.
    pub max_bytes: Option<u64>,
    /// Optional progress callback.
    pub progress: Option<std::sync::Arc<ProgressFn>>,
}

impl std::fmt::Debug for ReleaseDownloadOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReleaseDownloadOptions")
            .field("output", &self.output)
            .field("asset", &self.asset)
            .field("clobber", &self.clobber)
            .field("max_bytes", &self.max_bytes)
            .field("progress", &self.progress.as_ref().map(|_| "<fn>"))
            .finish()
    }
}

/// Response envelope of `release assets <TAG>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAssetsJson {
    pub repository: String,
    pub tag_name: String,
    pub release_id: u64,
    pub count: usize,
    pub items: Vec<ReleaseAssetJson>,
}

/// Response envelope of `release upload <TAG> <FILE>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseUploadJson {
    pub repository: String,
    pub tag_name: String,
    pub ok: bool,
    pub asset: ReleaseAssetJson,
    /// Bytes sent (local file size).
    pub uploaded_bytes: u64,
    pub content_type: String,
    /// Local SHA-256 of the uploaded file (lowercase hex).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Whether GitHub reports the same size as the uploaded file.
    pub size_verified: bool,
    /// Whether the GitHub-reported `sha256:` digest matches the local file
    /// (`None` when GitHub did not provide a digest).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest_verified: Option<bool>,
    /// Whether an existing same-named asset was replaced (`--clobber`).
    pub replaced: bool,
    pub warnings: Vec<String>,
}

/// One downloaded file in `release download`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseDownloadedFileJson {
    pub name: String,
    pub asset_id: u64,
    pub path: String,
    /// Bytes written to disk (`0` when skipped and unknown).
    pub size: u64,
    /// Size GitHub reports for the asset.
    pub expected_size: u64,
    /// SHA-256 of the downloaded file (lowercase hex).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Whether the GitHub-provided digest matched (`None` when GitHub did not
    /// provide one or the file was skipped).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest_verified: Option<bool>,
    /// The local file already existed and was left untouched.
    pub skipped: bool,
}

/// Response envelope of `release download <TAG>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseDownloadJson {
    pub repository: String,
    pub tag_name: String,
    pub output_dir: String,
    pub count: usize,
    pub files: Vec<ReleaseDownloadedFileJson>,
}

/// Response envelope of `release asset delete <TAG> <NAME>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAssetDeleteJson {
    pub repository: String,
    pub tag_name: String,
    pub action: String,
    pub ok: bool,
    pub asset_id: u64,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

// ---------------------------------------------------------------------------
// Changelog / release notes generator
// ---------------------------------------------------------------------------

/// Deterministic changelog category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangelogCategory {
    Features,
    BugFixes,
    Documentation,
    Other,
}

impl ChangelogCategory {
    /// Markdown section heading.
    pub fn heading(self) -> &'static str {
        match self {
            ChangelogCategory::Features => "Features",
            ChangelogCategory::BugFixes => "Bug Fixes",
            ChangelogCategory::Documentation => "Documentation",
            ChangelogCategory::Other => "Other Changes",
        }
    }

    /// Stable machine-readable key.
    pub fn key(self) -> &'static str {
        match self {
            ChangelogCategory::Features => "features",
            ChangelogCategory::BugFixes => "bug_fixes",
            ChangelogCategory::Documentation => "documentation",
            ChangelogCategory::Other => "other",
        }
    }
}

/// One category section of the generated changelog.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangelogEntryJson {
    pub category: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    pub issues: Vec<u64>,
    pub labels: Vec<String>,
    pub authors: Vec<String>,
    pub commits: Vec<String>,
}

/// One contributor entry in the generated changelog.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangelogContributorJson {
    pub login: String,
    pub contributions: usize,
}

/// Options for `release notes generate`.
#[derive(Debug, Clone, Default)]
pub struct ChangelogOptions {
    /// Start ref (exclusive), e.g. `v2.4.0`.
    pub from: String,
    /// End ref (inclusive), e.g. `v2.5.0` (or a branch name).
    pub to: String,
    /// Title used in the `# <title> <to>` heading (e.g. the repository name).
    pub title: String,
}

/// Alias kept for callers that name the options after the CLI family.
pub type ReleaseNotesOptions = ChangelogOptions;

/// Response envelope of `release notes generate`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangelogJson {
    pub repository: String,
    pub from: String,
    pub to: String,
    pub title: String,
    pub categories: Vec<ChangelogEntryJson>,
    pub contributors: Vec<ChangelogContributorJson>,
    /// Rendered markdown changelog.
    pub markdown: String,
}

/// A git ref resolved to a commit SHA (`release notes generate` refs).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TagRefJson {
    pub name: String,
    pub commit_sha: String,
}

// ---------------------------------------------------------------------------
// Release validation
// ---------------------------------------------------------------------------

/// One validation check (`[OK] ...`, `[WARN] ...`, `[FAIL] ...`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseValidationCheckJson {
    /// Check identifier: `tag_exists`, `target_commit`, `release_not_published`,
    /// `release_notes`, `assets`, `ci_checks`, `required_checks`.
    pub name: String,
    /// `ok` | `warning` | `error`.
    pub status: String,
    pub message: String,
}

/// Response envelope of `release validate <TAG>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseValidateJson {
    pub repository: String,
    pub tag: String,
    pub checks: Vec<ReleaseValidationCheckJson>,
    pub ready: bool,
    /// `READY` or `NOT READY`.
    pub result: String,
}

/// Alias kept for callers that name the result after the validation module.
pub type ReleaseValidationJson = ReleaseValidateJson;

/// Options for `release validate`.
#[derive(Debug, Clone, Default)]
pub struct ReleaseValidateOptions {
    /// Assets the release is expected to have (`--expect-asset`).
    pub expect_assets: Vec<String>,
    /// Require at least one CI check to exist for the tag commit.
    pub require_ci: bool,
    /// Require a successful CI verdict (no pending/failed checks).
    pub require_checks: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_state_and_parsing() {
        let mut r = GhRelease::default();
        assert_eq!(effective_release_state(&r), "published");
        r.draft = true;
        assert_eq!(effective_release_state(&r), "draft");
        r.draft = false;
        r.prerelease = true;
        assert_eq!(effective_release_state(&r), "prerelease");
    }

    #[test]
    fn make_latest_parsing() {
        assert_eq!(parse_make_latest("true").unwrap(), "true");
        assert_eq!(parse_make_latest("FALSE").unwrap(), "false");
        assert_eq!(parse_make_latest("legacy").unwrap(), "legacy");
        assert!(parse_make_latest("bogus").is_err());
    }
}
