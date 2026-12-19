//! Release assets: listing, streaming upload, streaming download with
//! verification, and deletion.
//!
//! GitHub API endpoints:
//!   * `GET /repos/{o}/{r}/releases/{id}/assets` — list assets;
//!   * `POST /repos/{o}/{r}/releases/{id}/assets?name=<name>` (body = raw file
//!     bytes, `Content-Type` = detected MIME type) — upload. GitHub returns
//!     `201 Created` with the asset object (or `422` when the name already
//!     exists);
//!   * `GET /repos/{o}/{r}/releases/assets/{asset_id}` with
//!     `Accept: application/octet-stream` — download (redirects are followed
//!     by the HTTP client);
//!   * `DELETE /repos/{o}/{r}/releases/assets/{asset_id}` — delete.
//!
//! Upload streams the file from disk in chunks (no full-file buffering) and,
//! after GitHub returns the asset, re-reads the asset list to verify the size
//! (and SHA-256 digest when GitHub reports one) matches what was uploaded.
//! Download streams the response to a temporary file and verifies the size
//! and `sha256:` digest when GitHub provides one before moving it into place.
//!
//! MIME types are detected from the file extension by a small built-in table
//! (no `mime` crate): binaries (`application/octet-stream`, `application/zip`,
//! ...), archives, documents, images, text formats.

use std::path::{Path, PathBuf};

use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;
use crate::github::releases::types::{
    GhRelease, GhReleaseAsset, ProgressFn, ReleaseAssetDeleteJson, ReleaseAssetJson,
    ReleaseAssetUploadOptions, ReleaseAssetsJson, ReleaseDownloadJson, ReleaseDownloadOptions,
    ReleaseDownloadedFileJson, ReleaseUploadJson,
};
use crate::github::releases::ReleaseService;
use crate::github::repo::GitHubRepository;

/// Default maximum upload size: 2 GiB (GitHub's documented per-asset limit).
pub const DEFAULT_MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Chunk size used when streaming files to/from disk.
const STREAM_CHUNK: usize = 64 * 1024;

/// Guess a MIME type from a file name/extension. Falls back to
/// `application/octet-stream`.
pub fn guess_mime_type(file_name: &str) -> &'static str {
    let name = file_name.trim();
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "tar" | "tgz" | "gz" | "gzip" => "application/gzip",
        "zip" => "application/zip",
        "bz2" => "application/x-bzip2",
        "xz" => "application/x-xz",
        "7z" => "application/x-7z-compressed",
        "zst" => "application/zstd",
        "rar" => "application/vnd.rar",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "xml" => "application/xml",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "csv" => "text/csv",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" | "ini" | "cfg" | "conf" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "sh" | "bash" | "zsh" => "application/x-sh",
        "exe" | "dll" | "so" | "dylib" | "bin" | "dat" | "img" | "iso" | "msi" | "deb" | "rpm"
        | "apk" | "jar" | "class" => "application/octet-stream",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => {
            // Files without an extension that are commonly executables.
            if matches!(
                lower.as_str(),
                "makefile" | "dockerfile" | "license" | "readme" | "changelog"
            ) {
                "text/plain"
            } else {
                "application/octet-stream"
            }
        }
    }
}

/// Parse a GitHub asset digest (`sha256:<64 hex>`) into lowercase hex.
/// Returns `None` for other algorithms or malformed values.
pub fn parse_sha256_digest(digest: &str) -> Option<String> {
    let rest = digest.trim().strip_prefix("sha256:")?;
    let hex = rest.trim().to_ascii_lowercase();
    if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hex)
    } else {
        None
    }
}

/// Stream a file from disk as a `Stream` of byte chunks, reporting progress
/// through `on_progress(bytes_sent, total)`.
fn file_stream(
    path: PathBuf,
    total: u64,
    progress: Option<std::sync::Arc<ProgressFn>>,
) -> impl futures::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static {
    use futures::stream;
    use std::io::Read;

    struct State {
        file: std::fs::File,
        sent: u64,
        total: u64,
        progress: Option<std::sync::Arc<ProgressFn>>,
        done: bool,
    }
    let file = std::fs::File::open(path);
    let init = match file {
        Ok(f) => State {
            file: f,
            sent: 0,
            total,
            progress,
            done: false,
        },
        Err(e) => {
            return stream::once(async move { Err(e) }).boxed();
        }
    };
    stream::unfold(init, |mut st| async move {
        if st.done {
            return None;
        }
        let mut buf = vec![0u8; STREAM_CHUNK];
        match st.file.read(&mut buf) {
            Ok(0) => {
                st.done = true;
                if let Some(cb) = &st.progress {
                    cb(st.total, st.total);
                }
                None
            }
            Ok(n) => {
                buf.truncate(n);
                st.sent += n as u64;
                if let Some(cb) = &st.progress {
                    cb(st.sent, st.total);
                }
                Some((Ok(buf), st))
            }
            Err(e) => {
                st.done = true;
                Some((Err(e), st))
            }
        }
    })
    .boxed()
}

/// Compute the SHA-256 of a file by streaming it in chunks.
pub async fn file_sha256(path: &Path) -> Result<String, std::io::Error> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

impl ReleaseService {
    fn asset_path(&self, repo: &GitHubRepository, asset_id: u64) -> String {
        self.repo_path(repo, &format!("/releases/assets/{asset_id}"))
    }

    /// Fetch a release by tag, failing with `NotFound` when missing.
    pub(crate) async fn release_for_tag(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<GhRelease, GitHubError> {
        self.release_payload_by_tag(repo, tag).await
    }

    /// List the assets of a release (`GET /releases/{id}/assets`).
    pub async fn list_assets(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<ReleaseAssetsJson, GitHubError> {
        let release = self.release_for_tag(repo, tag).await?;
        let path = self.repo_path(repo, &format!("/releases/{}/assets", release.id));
        let raw: Vec<GhReleaseAsset> = self
            .client
            .get_paginated(&path, &[("per_page".into(), "100".into())], None)
            .await?;
        let items: Vec<ReleaseAssetJson> = raw.iter().map(ReleaseAssetJson::from_api).collect();
        Ok(ReleaseAssetsJson {
            repository: repo.full_name(),
            tag_name: release.tag_name,
            release_id: release.id,
            count: items.len(),
            items,
        })
    }

    /// Re-read the asset list of a release to find an asset by id.
    async fn find_asset_by_id(
        &self,
        repo: &GitHubRepository,
        release_id: u64,
        asset_id: u64,
    ) -> Result<Option<ReleaseAssetJson>, GitHubError> {
        let path = self.repo_path(repo, &format!("/releases/{release_id}/assets"));
        let raw: Vec<GhReleaseAsset> = self
            .client
            .get_paginated(&path, &[("per_page".into(), "100".into())], None)
            .await?;
        Ok(raw
            .iter()
            .find(|a| a.id == asset_id)
            .map(ReleaseAssetJson::from_api))
    }

    /// Stream a file to a release as an asset.
    ///
    /// Steps:
    ///   1. resolve the release by tag;
    ///   2. validate the local file (exists, is a regular file, size limit);
    ///   3. detect the MIME type (or use `--content-type`);
    ///   4. check for a same-named asset — without `--clobber` this is a
    ///      [`GitHubError::Conflict`] and nothing is uploaded; with
    ///      `--clobber` the existing asset is deleted first;
    ///   5. `POST /releases/{id}/assets?name=<name>` streaming the file;
    ///   6. re-read the asset list and verify size (and SHA-256 digest when
    ///      GitHub reports one); a mismatch is [`GitHubError::Validation`].
    pub async fn upload_asset(
        &self,
        repo: &GitHubRepository,
        tag: &str,
        options: &ReleaseAssetUploadOptions,
    ) -> Result<ReleaseUploadJson, GitHubError> {
        let release = self.release_for_tag(repo, tag).await?;
        let file_path = options.file.clone();
        let meta = tokio::fs::metadata(&file_path)
            .await
            .map_err(|e| GitHubError::Validation {
                status: 0,
                message: format!("cannot read {}: {e}", file_path.display()),
            })?;
        if !meta.is_file() {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("{} is not a regular file", file_path.display()),
            });
        }
        let size = meta.len();
        let max_bytes = options.max_bytes.unwrap_or(DEFAULT_MAX_ASSET_BYTES);
        if max_bytes > 0 && size > max_bytes {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "file {} is {size} bytes, exceeding the limit of {max_bytes} bytes (--max-bytes)",
                    file_path.display()
                ),
            });
        }
        let name = options
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .or_else(|| {
                file_path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
            })
            .ok_or_else(|| GitHubError::Validation {
                status: 0,
                message: format!("cannot determine asset name for {}", file_path.display()),
            })?;
        if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid asset name {name:?}"),
            });
        }
        let content_type = options
            .content_type
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| guess_mime_type(&name))
            .to_string();
        let local_sha = file_sha256(&file_path)
            .await
            .map_err(|e| GitHubError::Validation {
                status: 0,
                message: format!("cannot hash {}: {e}", file_path.display()),
            })?;

        // Existing asset with the same name?
        let existing = release.assets.iter().find(|a| a.name == name).cloned();
        if let Some(asset) = &existing {
            if !options.clobber {
                return Err(GitHubError::Conflict {
                    status: 422,
                    message: format!(
                        "asset {name:?} already exists in release {} (id {}); re-run with --clobber to replace it",
                        release.tag_name, asset.id
                    ),
                });
            }
            self.client
                .send_no_content(reqwest::Method::DELETE, &self.asset_path(repo, asset.id))
                .await?;
        }

        // GitHub hands back a release-specific upload endpoint in `upload_url`
        // (`https://uploads.github.com/repos/.../releases/{id}/assets{?name,label}`
        // on github.com, or the GHE equivalent). The token is only ever sent to
        // a trusted host: the configured API host or `uploads.github.com`. If
        // `upload_url` points anywhere else (or is missing), fall back to the
        // `api_base` endpoint instead of leaking credentials.
        let streaming = self.client.for_streaming()?;
        let query_name = urlencode_path_segment(&name);
        let api_fallback = format!(
            "{}/repos/{}/{}/releases/{}/assets?name={}",
            streaming.api_base(),
            repo.owner,
            repo.name,
            release.id,
            query_name
        );
        let upload_url = release
            .upload_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .and_then(|u| build_upload_url(u, &name))
            .filter(|u| streaming.is_trusted_url(u))
            .unwrap_or(api_fallback);
        let stream = file_stream(file_path.clone(), size, options.progress.clone());
        let uploaded: GhReleaseAsset = streaming
            .post_stream(&upload_url, &content_type, stream, Some(size))
            .await?;

        // Verify what GitHub stored against what we sent. A failure to re-read
        // the asset list is surfaced: without it the size/digest check would
        // silently fall back to the upload response alone.
        let verified_asset = self.find_asset_by_id(repo, release.id, uploaded.id).await?;
        let uploaded_json = ReleaseAssetJson::from_api(&uploaded);
        let reported = verified_asset.as_ref().unwrap_or(&uploaded_json);
        let mut verified = true;
        let mut warnings = Vec::new();
        if reported.size != size {
            verified = false;
            warnings.push(format!(
                "size mismatch after upload: sent {size} bytes, GitHub reports {} bytes",
                reported.size
            ));
        }
        let mut digest_verified: Option<bool> = None;
        if let Some(digest) = &reported.digest {
            match parse_sha256_digest(digest) {
                Some(expected) => {
                    let ok = expected == local_sha;
                    digest_verified = Some(ok);
                    if !ok {
                        verified = false;
                        warnings.push(format!(
                            "digest mismatch after upload: local sha256:{local_sha}, GitHub reports {digest}"
                        ));
                    }
                }
                None => warnings.push(format!(
                    "unsupported asset digest format {digest:?}; digest not verified"
                )),
            }
        }
        if !verified {
            return Err(GitHubError::Validation {
                status: 0,
                message: warnings.join("; "),
            });
        }
        Ok(ReleaseUploadJson {
            repository: repo.full_name(),
            tag_name: release.tag_name,
            ok: true,
            asset: reported.clone(),
            uploaded_bytes: size,
            content_type,
            sha256: Some(local_sha),
            size_verified: true,
            digest_verified,
            replaced: existing.is_some(),
            warnings,
        })
    }

    /// Download one asset (or all assets) of a release to a directory.
    ///
    /// Each file keeps its original asset name inside `output` (created if
    /// missing). The body is streamed to a `.part` temporary file, then the
    /// size and `sha256:` digest (when GitHub provides one) are verified before
    /// the file is moved into place. An existing file is skipped unless
    /// `--clobber` is set. `--asset NAME` selects a single asset.
    pub async fn download_assets(
        &self,
        repo: &GitHubRepository,
        tag: &str,
        options: &ReleaseDownloadOptions,
    ) -> Result<ReleaseDownloadJson, GitHubError> {
        let release = self.release_for_tag(repo, tag).await?;
        let path = self.repo_path(repo, &format!("/releases/{}/assets", release.id));
        let raw: Vec<GhReleaseAsset> = self
            .client
            .get_paginated(&path, &[("per_page".into(), "100".into())], None)
            .await?;
        let selected: Vec<GhReleaseAsset> = if let Some(want) = options
            .asset
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let found: Vec<GhReleaseAsset> =
                raw.iter().filter(|a| a.name == want).cloned().collect();
            if found.is_empty() {
                let available: Vec<&str> = raw.iter().map(|a| a.name.as_str()).collect();
                return Err(GitHubError::NotFound {
                    status: 404,
                    message: format!(
                        "asset {want:?} not found in release {} (available: {})",
                        release.tag_name,
                        if available.is_empty() {
                            "none".to_string()
                        } else {
                            available.join(", ")
                        }
                    ),
                });
            }
            found
        } else {
            raw.clone()
        };
        if selected.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("release {} has no assets to download", release.tag_name),
            });
        }
        let max_bytes = options.max_bytes.unwrap_or(DEFAULT_MAX_ASSET_BYTES);
        let output_dir: PathBuf = options.output.clone().unwrap_or_else(|| PathBuf::from("."));
        tokio::fs::create_dir_all(&output_dir)
            .await
            .map_err(|e| GitHubError::Validation {
                status: 0,
                message: format!(
                    "cannot create output directory {}: {e}",
                    output_dir.display()
                ),
            })?;
        let streaming = self.client.for_streaming()?;
        let mut files = Vec::with_capacity(selected.len());
        for asset in &selected {
            let safe_name = Path::new(&asset.name)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty() && n != "." && n != "..")
                .ok_or_else(|| GitHubError::Validation {
                    status: 0,
                    message: format!("invalid asset name {:?}", asset.name),
                })?;
            let dest = output_dir.join(&safe_name);
            if dest.exists() && !options.clobber {
                files.push(ReleaseDownloadedFileJson {
                    name: asset.name.clone(),
                    asset_id: asset.id,
                    path: dest.to_string_lossy().to_string(),
                    size: tokio::fs::metadata(&dest)
                        .await
                        .map(|m| m.len())
                        .unwrap_or(0),
                    expected_size: asset.size,
                    sha256: None,
                    digest_verified: None,
                    skipped: true,
                });
                continue;
            }
            let part = output_dir.join(format!(".{safe_name}.rtools-part"));
            let resp = streaming
                .get_stream(
                    &self.asset_path(repo, asset.id),
                    Some("application/octet-stream"),
                )
                .await?;
            let written = stream_response_to_file(
                resp,
                &part,
                asset.size,
                max_bytes,
                options.progress.as_ref(),
            )
            .await;
            let written = match written {
                Ok(w) => w,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(e);
                }
            };
            let actual_sha = match file_sha256(&part).await {
                Ok(h) => h,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(GitHubError::Network(format!(
                        "cannot hash downloaded file {}: {e}",
                        part.display()
                    )));
                }
            };
            let mut digest_verified = None;
            if let Some(digest) = asset.digest.as_deref().and_then(parse_sha256_digest) {
                if digest != actual_sha {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(GitHubError::Validation {
                        status: 0,
                        message: format!(
                            "digest mismatch for {}: expected sha256:{digest}, got sha256:{actual_sha}",
                            asset.name
                        ),
                    });
                }
                digest_verified = Some(true);
            }
            if written != asset.size {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!(
                        "size mismatch for {}: GitHub reports {} bytes, downloaded {written} bytes",
                        asset.name, asset.size
                    ),
                });
            }
            if options.clobber && dest.exists() {
                tokio::fs::remove_file(&dest)
                    .await
                    .map_err(|e| GitHubError::Validation {
                        status: 0,
                        message: format!("cannot replace {}: {e}", dest.display()),
                    })?;
            }
            tokio::fs::rename(&part, &dest)
                .await
                .map_err(|e| GitHubError::Validation {
                    status: 0,
                    message: format!("cannot write {}: {e}", dest.display()),
                })?;
            files.push(ReleaseDownloadedFileJson {
                name: asset.name.clone(),
                asset_id: asset.id,
                path: dest.to_string_lossy().to_string(),
                size: written,
                expected_size: asset.size,
                sha256: Some(actual_sha),
                digest_verified,
                skipped: false,
            });
        }
        Ok(ReleaseDownloadJson {
            repository: repo.full_name(),
            tag_name: release.tag_name,
            output_dir: output_dir.to_string_lossy().to_string(),
            count: files.len(),
            files,
        })
    }

    /// Delete one asset of a release by name
    /// (`DELETE /releases/assets/{asset_id}`).
    pub async fn delete_asset(
        &self,
        repo: &GitHubRepository,
        tag: &str,
        asset_name: &str,
    ) -> Result<ReleaseAssetDeleteJson, GitHubError> {
        let name = asset_name.trim();
        if name.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "asset name is required".into(),
            });
        }
        let release = self.release_for_tag(repo, tag).await?;
        let path = self.repo_path(repo, &format!("/releases/{}/assets", release.id));
        let raw: Vec<GhReleaseAsset> = self
            .client
            .get_paginated(&path, &[("per_page".into(), "100".into())], None)
            .await?;
        let Some(asset) = raw.iter().find(|a| a.name == name) else {
            let available: Vec<&str> = raw.iter().map(|a| a.name.as_str()).collect();
            return Err(GitHubError::NotFound {
                status: 404,
                message: format!(
                    "asset {name:?} not found in release {} (available: {})",
                    release.tag_name,
                    if available.is_empty() {
                        "none".to_string()
                    } else {
                        available.join(", ")
                    }
                ),
            });
        };
        self.client
            .send_no_content(reqwest::Method::DELETE, &self.asset_path(repo, asset.id))
            .await?;
        Ok(ReleaseAssetDeleteJson {
            repository: repo.full_name(),
            tag_name: release.tag_name.clone(),
            action: "delete".to_string(),
            ok: true,
            asset_id: asset.id,
            name: asset.name.clone(),
            message: Some(format!(
                "deleted asset {name} from release {}",
                release.tag_name
            )),
        })
    }
}

/// Stream a response body to `dest`, returning the number of bytes written.
///
/// The download is bounded: `expected` is the asset size reported by the
/// release metadata and `max_bytes` is the hard upper limit (0 = unlimited).
/// A `Content-Length` that already exceeds either bound is rejected before a
/// single byte is written; a body that grows past either bound mid-stream is
/// stopped immediately. The caller removes the partial file on error and never
/// renames it into place.
async fn stream_response_to_file(
    mut resp: reqwest::Response,
    dest: &Path,
    expected: u64,
    max_bytes: u64,
    progress: Option<&std::sync::Arc<ProgressFn>>,
) -> Result<u64, GitHubError> {
    let limit = download_limit(expected, max_bytes);
    let declared = resp.content_length();
    if let Some(len) = declared {
        if len > limit {
            return Err(limit_exceeded_error(dest, len, expected, max_bytes));
        }
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| GitHubError::Validation {
            status: 0,
            message: format!("cannot create {}: {e}", dest.display()),
        })?;
    let mut written: u64 = 0;
    let total = declared.unwrap_or(0);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| GitHubError::Network(e.to_string()))?
    {
        written = written.saturating_add(chunk.len() as u64);
        if written > limit {
            return Err(limit_exceeded_error(dest, written, expected, max_bytes));
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| GitHubError::Validation {
                status: 0,
                message: format!("cannot write {}: {e}", dest.display()),
            })?;
        if let Some(cb) = progress {
            cb(written, total);
        }
    }
    file.flush().await.map_err(|e| GitHubError::Validation {
        status: 0,
        message: format!("cannot flush {}: {e}", dest.display()),
    })?;
    Ok(written)
}

/// Upper bound for a single asset download: never more than the reported
/// asset size, and never more than `max_bytes` when a limit is configured.
fn download_limit(expected: u64, max_bytes: u64) -> u64 {
    if max_bytes == 0 {
        expected
    } else {
        expected.min(max_bytes)
    }
}

fn limit_exceeded_error(dest: &Path, received: u64, expected: u64, max_bytes: u64) -> GitHubError {
    let why = if max_bytes > 0 && max_bytes < expected {
        format!("download limit of {max_bytes} bytes (--max-bytes)")
    } else {
        format!("reported asset size of {expected} bytes")
    };
    GitHubError::Validation {
        status: 0,
        message: format!(
            "download of {} exceeds the {why}: received at least {received} bytes; partial file removed",
            dest.display()
        ),
    }
}

/// Build the upload URL from a release's `upload_url` template: strip the
/// RFC 6570 `{?name,label}` (or similar) template suffix, drop any existing
/// `name` query parameter, and append `name=<urlencoded>`.
fn build_upload_url(upload_url: &str, name: &str) -> Option<String> {
    let template = upload_url.trim();
    let (base, _) = template.split_once('{').unwrap_or((template, ""));
    let base = base.trim();
    if base.is_empty() {
        return None;
    }
    let mut url = reqwest::Url::parse(base).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "name")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (k, v) in &kept {
            pairs.append_pair(k, v);
        }
        pairs.append_pair("name", name);
    }
    Some(url.into())
}

/// Format a byte count for progress output (`1.2 MiB`, `512 B`).
pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KIB {
        format!("{bytes} B")
    } else if b < KIB * KIB {
        format!("{:.1} KiB", b / KIB)
    } else if b < KIB * KIB * KIB {
        format!("{:.1} MiB", b / (KIB * KIB))
    } else {
        format!("{:.2} GiB", b / (KIB * KIB * KIB))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_guess_from_extension() {
        assert_eq!(guess_mime_type("datacode"), "application/octet-stream");
        assert_eq!(guess_mime_type("datacode.exe"), "application/octet-stream");
        assert_eq!(guess_mime_type("bundle.tar.gz"), "application/gzip");
        assert_eq!(guess_mime_type("bundle.zip"), "application/zip");
        assert_eq!(guess_mime_type("CHANGELOG.md"), "text/markdown");
        assert_eq!(guess_mime_type("notes.txt"), "text/plain");
        assert_eq!(guess_mime_type("logo.png"), "image/png");
        assert_eq!(guess_mime_type("data.json"), "application/json");
    }

    #[test]
    fn sha256_digest_parsing() {
        let hex = "a".repeat(64);
        assert_eq!(
            parse_sha256_digest(&format!("sha256:{hex}")),
            Some(hex.clone())
        );
        assert_eq!(
            parse_sha256_digest(&format!("sha256:{}", hex.to_uppercase())),
            Some(hex)
        );
        assert_eq!(parse_sha256_digest("md5:abcd"), None);
        assert_eq!(parse_sha256_digest("sha256:short"), None);
        assert_eq!(parse_sha256_digest(""), None);
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    fn build_upload_url_strips_template_and_sets_name() {
        assert_eq!(
            build_upload_url(
                "https://uploads.github.com/repos/a/b/releases/7/assets{?name,label}",
                "datacode"
            )
            .as_deref(),
            Some("https://uploads.github.com/repos/a/b/releases/7/assets?name=datacode")
        );
        // Existing `name` is replaced, other query pairs are preserved.
        assert_eq!(
            build_upload_url(
                "https://uploads.github.com/repos/a/b/releases/7/assets?name=old&label=x",
                "new name"
            )
            .as_deref(),
            Some("https://uploads.github.com/repos/a/b/releases/7/assets?label=x&name=new+name")
        );
        // Non-http(s) or empty templates are rejected.
        assert_eq!(build_upload_url("", "x"), None);
        assert_eq!(build_upload_url("file:///tmp/upload", "x"), None);
        assert_eq!(build_upload_url("{?name}", "x"), None);
    }

    #[test]
    fn download_limit_never_exceeds_reported_size_or_cap() {
        assert_eq!(download_limit(100, 0), 100);
        assert_eq!(download_limit(100, 16), 16);
        assert_eq!(download_limit(100, 500), 100);
    }
}
