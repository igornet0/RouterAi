//! Release CRUD on top of the shared [`GitHubClient`]:
//!
//! * `GET /repos/{o}/{r}/releases` — list (paginated);
//! * `GET /repos/{o}/{r}/releases/latest` — latest published release;
//! * `GET /repos/{o}/{r}/releases/tags/{tag}` — view by tag;
//! * `POST /repos/{o}/{r}/releases` — create (draft / prerelease / published,
//!   `target_commitish`, `generate_release_notes`);
//! * `PATCH /repos/{o}/{r}/releases/{id}` — edit (title, body, draft,
//!   prerelease, tag, target, make_latest); `--draft=false` publishes a draft;
//! * `DELETE /repos/{o}/{r}/releases/{id}` — delete (a release only, not the
//!   tag).
//!
//! Creating a release for an existing tag attaches to it; when the tag does
//! not exist GitHub creates it from `target_commitish` (or the default
//! branch). Publishing a draft is just `PATCH {draft: false}`.

use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;
use crate::github::releases::types::{
    CreateReleaseRequest, GhRelease, ReleaseCreateOptions, ReleaseDeleteJson, ReleaseEditOptions,
    ReleaseJson, ReleaseListOptions, ReleaseResultJson, ReleaseViewJson, UpdateReleaseRequest,
};
use crate::github::releases::ReleaseService;
use crate::github::repo::GitHubRepository;

impl ReleaseService {
    pub(crate) fn repo_path(&self, repo: &GitHubRepository, suffix: &str) -> String {
        format!(
            "{}/repos/{}/{}{}",
            self.client.api_base(),
            repo.owner,
            repo.name,
            suffix
        )
    }

    fn release_path(&self, repo: &GitHubRepository, id: u64) -> String {
        self.repo_path(repo, &format!("/releases/{id}"))
    }

    fn validate_tag(tag: &str) -> Result<String, GitHubError> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "release tag name is required".into(),
            });
        }
        Ok(tag.to_string())
    }

    fn validate_id(id: u64) -> Result<(), GitHubError> {
        if id == 0 {
            return Err(GitHubError::Validation {
                status: 0,
                message: "release id must be positive".into(),
            });
        }
        Ok(())
    }

    /// List releases (paginated). GitHub returns them newest first.
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        options: &ReleaseListOptions,
    ) -> Result<Vec<ReleaseJson>, GitHubError> {
        let path = self.repo_path(repo, "/releases");
        let query: Vec<(String, String)> = if options.page.is_some() {
            vec![(
                "per_page".into(),
                if options.limit == 0 {
                    100
                } else {
                    options.limit.clamp(1, 100)
                }
                .to_string(),
            )]
        } else {
            vec![]
        };
        let raw: Vec<GhRelease> = if let Some(page) = options.page {
            let mut q = query;
            q.push(("page".into(), page.to_string()));
            let p = self.client.get_page::<GhRelease>(&path, &q).await?;
            p.items
        } else {
            let max = if options.limit == 0 {
                None
            } else {
                Some(options.limit)
            };
            self.client.get_paginated(&path, &query, max).await?
        };
        let mut items: Vec<ReleaseJson> = raw.iter().map(ReleaseJson::from_api).collect();
        if options.draft {
            items.retain(|r| r.draft);
        }
        if options.prerelease {
            items.retain(|r| r.prerelease);
        }
        if options.published {
            items.retain(|r| !r.draft && !r.prerelease);
        }
        if options.page.is_none() && options.limit > 0 {
            items.truncate(options.limit);
        }
        Ok(items)
    }

    /// Latest published release (`GET /releases/latest`). GitHub returns 404
    /// when there is no published (non-draft, non-prerelease) release.
    pub async fn latest(&self, repo: &GitHubRepository) -> Result<ReleaseJson, GitHubError> {
        let r: GhRelease = self
            .client
            .get_json(&self.repo_path(repo, "/releases/latest"), &[])
            .await?;
        Ok(ReleaseJson::from_api(&r))
    }

    /// Raw release by tag (used internally).
    pub async fn release_payload_by_tag(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<GhRelease, GitHubError> {
        let tag = Self::validate_tag(tag)?;
        let path = self.repo_path(
            repo,
            &format!("/releases/tags/{}", urlencode_path_segment(&tag)),
        );
        self.client.get_json(&path, &[]).await
    }

    /// Whether a release exists for `tag`.
    pub async fn release_exists_by_tag(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<bool, GitHubError> {
        match self.release_payload_by_tag(repo, tag).await {
            Ok(_) => Ok(true),
            Err(GitHubError::NotFound { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// View a release by tag (`GET /releases/tags/{tag}`).
    pub async fn view(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<ReleaseViewJson, GitHubError> {
        let tag = Self::validate_tag(tag)?;
        let r = self.release_payload_by_tag(repo, &tag).await?;
        Ok(ReleaseViewJson {
            repository: repo.full_name(),
            release: ReleaseJson::from_api(&r),
        })
    }

    /// Create a release (`POST /releases`).
    ///
    /// Validation happens before the request: a tag name is required, and
    /// `--generate-notes` and an explicit body are mutually exclusive on
    /// GitHub (the API rejects `generate_release_notes: true` together with a
    /// non-empty `body`).
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        options: &ReleaseCreateOptions,
    ) -> Result<ReleaseResultJson, GitHubError> {
        let tag = Self::validate_tag(&options.tag_name)?;
        let body = options
            .body
            .as_deref()
            .map(|b| b.trim())
            .filter(|b| !b.is_empty())
            .map(str::to_string);
        if options.generate_notes && body.is_some() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "--generate-notes cannot be combined with --notes/--notes-file".into(),
            });
        }
        let request = CreateReleaseRequest {
            tag_name: tag.clone(),
            target_commitish: options
                .target
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            name: options
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            body,
            draft: if options.draft { Some(true) } else { None },
            prerelease: if options.prerelease { Some(true) } else { None },
            generate_release_notes: if options.generate_notes {
                Some(true)
            } else {
                None
            },
        };
        let r: GhRelease = self
            .client
            .post_json(&self.repo_path(repo, "/releases"), &request)
            .await?;
        let release = ReleaseJson::from_api(&r);
        let kind = if release.draft {
            "draft release"
        } else if release.prerelease {
            "pre-release"
        } else {
            "release"
        };
        Ok(ReleaseResultJson {
            repository: repo.full_name(),
            action: "create".to_string(),
            ok: true,
            message: Some(format!("created {kind} {}", release.tag_name)),
            release,
        })
    }

    /// Edit a release (`PATCH /releases/{id}`), locating it by tag first.
    ///
    /// `--draft=false` publishes a draft; `--draft=true` turns a release back
    /// into a draft. Setting `--title`, `--notes`, `--prerelease` or
    /// `--make-latest` on an existing release updates only the provided
    /// fields.
    pub async fn edit(
        &self,
        repo: &GitHubRepository,
        tag: &str,
        options: &ReleaseEditOptions,
    ) -> Result<ReleaseResultJson, GitHubError> {
        let tag = Self::validate_tag(tag)?;
        if options.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "nothing to edit: pass at least one of --title, --notes/--notes-file, --draft, --prerelease, --tag, --target, --make-latest"
                    .into(),
            });
        }
        if let Some(t) = options.title.as_deref() {
            if t.trim().is_empty() {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: "release title cannot be empty".into(),
                });
            }
        }
        if let Some(t) = options.tag_name.as_deref() {
            Self::validate_tag(t)?;
        }
        let current = self.release_payload_by_tag(repo, &tag).await?;
        let id = current.id;
        Self::validate_id(id)?;
        let request = UpdateReleaseRequest {
            tag_name: options
                .tag_name
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            target_commitish: options
                .target
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            name: options
                .title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            body: options.body.clone(),
            draft: options.draft,
            prerelease: options.prerelease,
            make_latest: options.make_latest.clone(),
        };
        let r: GhRelease = self
            .client
            .patch_json(&self.release_path(repo, id), &request)
            .await?;
        let release = ReleaseJson::from_api(&r);
        let message = if options.draft == Some(false) && current.draft {
            format!("published release {}", release.tag_name)
        } else if options.draft == Some(true) && !current.draft {
            format!("turned release {} into a draft", release.tag_name)
        } else {
            format!("updated release {}", release.tag_name)
        };
        Ok(ReleaseResultJson {
            repository: repo.full_name(),
            action: "edit".to_string(),
            ok: true,
            message: Some(message),
            release,
        })
    }

    /// Publish a draft release (`PATCH {draft: false}`).
    pub async fn publish(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<ReleaseResultJson, GitHubError> {
        let options = ReleaseEditOptions {
            draft: Some(false),
            ..Default::default()
        };
        self.edit(repo, tag, &options).await
    }

    /// Delete a release (`DELETE /releases/{id}`). The git tag is not
    /// deleted (use `rtools git tag delete` for that).
    pub async fn delete(
        &self,
        repo: &GitHubRepository,
        tag: &str,
    ) -> Result<ReleaseDeleteJson, GitHubError> {
        let tag = Self::validate_tag(tag)?;
        let current = self.release_payload_by_tag(repo, &tag).await?;
        Self::validate_id(current.id)?;
        self.client
            .send_no_content(
                reqwest::Method::DELETE,
                &self.release_path(repo, current.id),
            )
            .await?;
        Ok(ReleaseDeleteJson {
            repository: repo.full_name(),
            action: "delete".to_string(),
            ok: true,
            id: current.id,
            tag_name: current.tag_name,
            message: Some(format!(
                "deleted release {tag} (the git tag was kept; use `rtools git tag delete` to remove it)"
            )),
        })
    }
}
