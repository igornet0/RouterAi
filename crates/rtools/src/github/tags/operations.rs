//! Tag operations on top of the shared [`GitHubClient`] (Git Data API):
//!
//! * `tag list` — `GET /repos/{o}/{r}/tags` (name + commit SHA), enriched per
//!   tag with ref / annotated tag object / commit metadata;
//! * `tag view <TAG>` — resolve `refs/tags/<tag>`, peel annotated tag objects
//!   to their target commit;
//! * `tag create <TAG> [--ref <TARGET>] [--message <MSG>]`:
//!   * lightweight — `POST /git/refs` `{ref: "refs/tags/<tag>", sha: <commit>}`;
//!   * annotated — `POST /git/tags` `{tag, message, object: <commit>, type:
//!     "commit"}` followed by `POST /git/refs` pointing to the new tag object;
//!   * the target is resolved (branch, tag, full ref or commit SHA) and the
//!     tag is checked for existence first — an existing tag is a
//!     [`GitHubError::Conflict`] and nothing is created;
//! * `tag delete <TAG>` — `DELETE /git/refs/tags/<tag>`.
//!
//! Deletion confirmation lives in the CLI; this layer never deletes without
//! being asked to.

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;
use crate::github::tags::types::{
    encode_ref_name, is_commit_sha, validate_tag_name, CreateRefRequest, CreateTagObjectRequest,
    GhGitCommit, GhGitRef, GhGitTagObject, TagActionJson, TagCreateOptions, TagJson, TagViewJson,
};
use crate::github::tags::TagService;

/// A resolved ref: its full name and the SHA it points to.
#[derive(Debug, Clone)]
struct ResolvedRef {
    /// Full ref name (`refs/tags/v1`, `refs/heads/main`) or the commit SHA.
    name: String,
    /// SHA the ref points to (commit SHA, or tag object SHA for annotated
    /// tags).
    sha: String,
}

impl TagService {
    fn repo_path(&self, repo: &GitHubRepository, suffix: &str) -> String {
        format!(
            "{}/repos/{}/{}{}",
            self.client.api_base(),
            repo.owner,
            repo.name,
            suffix
        )
    }

    /// Web URL of a tag ref on GitHub.
    fn web_tag_url(&self, repo: &GitHubRepository, name: &str) -> String {
        format!(
            "{}/releases/tag/{}",
            repo.html_url.trim_end_matches('/'),
            encode_ref_name(name)
        )
    }

    async fn get_ref(
        &self,
        repo: &GitHubRepository,
        kind: &str,
        name: &str,
    ) -> Result<Option<GhGitRef>, GitHubError> {
        let encoded = encode_ref_name(name);
        let path = self.repo_path(repo, &format!("/git/ref/{kind}/{encoded}"));
        match self.client.get_json::<GhGitRef>(&path, &[]).await {
            Ok(r) => Ok(Some(r)),
            Err(GitHubError::NotFound { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn get_tag_object(
        &self,
        repo: &GitHubRepository,
        sha: &str,
    ) -> Result<Option<GhGitTagObject>, GitHubError> {
        let path = self.repo_path(repo, &format!("/git/tags/{sha}"));
        match self.client.get_json::<GhGitTagObject>(&path, &[]).await {
            Ok(t) => Ok(Some(t)),
            Err(GitHubError::NotFound { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn get_commit(
        &self,
        repo: &GitHubRepository,
        sha: &str,
    ) -> Result<Option<GhGitCommit>, GitHubError> {
        let path = self.repo_path(repo, &format!("/git/commits/{sha}"));
        match self.client.get_json::<GhGitCommit>(&path, &[]).await {
            Ok(c) => Ok(Some(c)),
            Err(GitHubError::NotFound { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Resolve `refs/tags/<name>` and build the full [`TagJson`].
    async fn resolve_tag(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<Option<TagJson>, GitHubError> {
        let Some(git_ref) = self.get_ref(repo, "tags", name).await? else {
            return Ok(None);
        };
        let ref_name = if git_ref.r#ref.is_empty() {
            format!("refs/tags/{name}")
        } else {
            git_ref.r#ref.clone()
        };
        let obj = &git_ref.object;
        let mut tag_sha = None;
        let mut message = None;
        let mut tagger_name = None;
        let mut tagger_email = None;
        let mut tag_created_at = None;
        let mut commit_sha = obj.sha.clone();
        let mut kind = "lightweight".to_string();
        if obj.kind == "tag" {
            kind = "annotated".to_string();
            tag_sha = Some(obj.sha.clone());
            if let Some(t) = self.get_tag_object(repo, &obj.sha).await? {
                message = Some(t.message.clone());
                if let Some(tagger) = &t.tagger {
                    tagger_name = tagger.name.clone();
                    tagger_email = tagger.email.clone();
                    tag_created_at = tagger.date.clone();
                }
                if !t.object.sha.is_empty() {
                    commit_sha = t.object.sha.clone();
                }
            }
        }
        let commit = self.get_commit(repo, &commit_sha).await?;
        let commit_subject = commit.as_ref().and_then(|c| {
            c.message
                .as_deref()
                .and_then(|m| m.lines().next())
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
        });
        let commit_author = commit
            .as_ref()
            .and_then(|c| c.author.as_ref())
            .and_then(|a| a.name.clone());
        let commit_date = commit
            .as_ref()
            .and_then(|c| c.author.as_ref())
            .and_then(|a| a.date.clone());
        let created_at = tag_created_at.or(commit_date);
        Ok(Some(TagJson {
            name: name.to_string(),
            r#ref: ref_name,
            kind,
            commit_sha,
            tag_sha,
            message,
            tagger_name,
            tagger_email,
            created_at,
            commit_subject,
            commit_author,
            url: Some(self.web_tag_url(repo, name)),
        }))
    }

    /// List repository tags (newest first as returned by GitHub), enriched
    /// with annotated tag metadata and target commit info.
    pub async fn list(
        &self,
        repo: &GitHubRepository,
        limit: usize,
    ) -> Result<Vec<TagJson>, GitHubError> {
        #[derive(Debug, Clone, serde::Deserialize)]
        struct GhTagEntry {
            #[serde(default)]
            name: String,
            #[serde(default)]
            commit: Option<GhGitCommit>,
        }
        let path = self.repo_path(repo, "/tags");
        let max = if limit == 0 { None } else { Some(limit) };
        let entries: Vec<GhTagEntry> = self.client.get_paginated(&path, &[], max).await?;
        let mut out = Vec::with_capacity(entries.len());
        for e in entries {
            if e.name.is_empty() {
                continue;
            }
            match self.resolve_tag(repo, &e.name).await {
                Ok(Some(tag)) => out.push(tag),
                // The tag vanished between the list and the lookup — skip it.
                Ok(None) => continue,
                // Enrichment is best effort: a failed ref lookup (e.g. a
                // restricted token) still yields a lightweight entry with the
                // commit SHA from the list endpoint.
                Err(_) => {
                    let commit = e.commit.unwrap_or_default();
                    out.push(TagJson {
                        name: e.name.clone(),
                        r#ref: format!("refs/tags/{}", e.name),
                        kind: "lightweight".to_string(),
                        commit_sha: commit.sha.clone(),
                        tag_sha: None,
                        message: None,
                        tagger_name: None,
                        tagger_email: None,
                        created_at: commit.author.as_ref().and_then(|a| a.date.clone()),
                        commit_subject: commit
                            .message
                            .as_deref()
                            .and_then(|m| m.lines().next())
                            .map(|l| l.trim().to_string())
                            .filter(|l| !l.is_empty()),
                        commit_author: commit.author.as_ref().and_then(|a| a.name.clone()),
                        url: Some(self.web_tag_url(repo, &e.name)),
                    });
                }
            }
        }
        Ok(out)
    }

    /// View one tag. A missing tag is [`GitHubError::NotFound`].
    pub async fn view(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<TagViewJson, GitHubError> {
        let name = validate_tag_name(name)?;
        let Some(tag) = self.resolve_tag(repo, &name).await? else {
            return Err(GitHubError::NotFound {
                status: 404,
                message: format!("tag {name:?} not found in {}", repo.full_name()),
            });
        };
        Ok(TagViewJson {
            repository: repo.full_name(),
            tag,
        })
    }

    /// Whether a tag exists (`GET /git/ref/tags/<name>`).
    pub async fn exists(&self, repo: &GitHubRepository, name: &str) -> Result<bool, GitHubError> {
        let name = validate_tag_name(name)?;
        Ok(self.get_ref(repo, "tags", &name).await?.is_some())
    }

    /// Resolve the target of `tag create` to a commit SHA.
    ///
    /// Accepted: `main`/`dev` (branch), `v1.0` (tag), `refs/heads/x`,
    /// `refs/tags/x`, or a 7–40 char commit SHA. A missing target is
    /// [`GitHubError::NotFound`].
    async fn resolve_target(
        &self,
        repo: &GitHubRepository,
        target: &str,
    ) -> Result<ResolvedRef, GitHubError> {
        let target = target.trim();
        if target.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "tag target ref is required (--ref <branch|tag|sha>)".into(),
            });
        }
        // 1. Explicit full refs.
        if let Some(rest) = target.strip_prefix("refs/heads/") {
            if let Some(r) = self.get_ref(repo, "heads", rest).await? {
                return Ok(ResolvedRef {
                    name: r.r#ref,
                    sha: r.object.sha,
                });
            }
            return Err(self.missing_target(repo, target));
        }
        if let Some(rest) = target.strip_prefix("refs/tags/") {
            if let Some(r) = self.get_ref(repo, "tags", rest).await? {
                let sha = if r.object.kind == "tag" {
                    self.peel_tag(repo, &r.object.sha).await
                } else {
                    r.object.sha
                };
                return Ok(ResolvedRef { name: r.r#ref, sha });
            }
            return Err(self.missing_target(repo, target));
        }
        // 2. A commit SHA (7–40 hex chars).
        if is_commit_sha(target) {
            if let Some(c) = self.get_commit(repo, target).await? {
                return Ok(ResolvedRef {
                    name: c.sha.clone(),
                    sha: c.sha,
                });
            }
            return Err(self.missing_target(repo, target));
        }
        // 3. Branch first, then tag.
        if let Some(r) = self.get_ref(repo, "heads", target).await? {
            return Ok(ResolvedRef {
                name: r.r#ref,
                sha: r.object.sha,
            });
        }
        if let Some(r) = self.get_ref(repo, "tags", target).await? {
            let sha = if r.object.kind == "tag" {
                self.peel_tag(repo, &r.object.sha).await
            } else {
                r.object.sha
            };
            return Ok(ResolvedRef { name: r.r#ref, sha });
        }
        Err(self.missing_target(repo, target))
    }

    fn missing_target(&self, repo: &GitHubRepository, target: &str) -> GitHubError {
        GitHubError::NotFound {
            status: 404,
            message: format!(
                "target ref {target:?} not found in {} (expected a branch, tag or commit SHA)",
                repo.full_name()
            ),
        }
    }

    /// Peel an annotated tag object to the commit SHA it points to.
    async fn peel_tag(&self, repo: &GitHubRepository, tag_sha: &str) -> String {
        let mut sha = tag_sha.to_string();
        for _ in 0..4 {
            match self.get_tag_object(repo, &sha).await {
                Ok(Some(t)) if !t.object.sha.is_empty() && t.object.kind == "commit" => {
                    return t.object.sha;
                }
                Ok(Some(t)) if !t.object.sha.is_empty() && t.object.kind == "tag" => {
                    sha = t.object.sha;
                }
                Ok(Some(t)) if !t.object.sha.is_empty() => return t.object.sha,
                _ => break,
            }
        }
        sha
    }

    /// Create a tag at `options.target`.
    ///
    /// Lightweight tags send `POST /git/refs` only; annotated tags (when
    /// `options.message` is present) first create the tag object with
    /// `POST /git/tags` and then point `refs/tags/<name>` at it. An existing
    /// tag is rejected with [`GitHubError::Conflict`] before any write.
    pub async fn create(
        &self,
        repo: &GitHubRepository,
        options: &TagCreateOptions,
    ) -> Result<TagActionJson, GitHubError> {
        let name = validate_tag_name(&options.name)?;
        if self.get_ref(repo, "tags", &name).await?.is_some() {
            return Err(GitHubError::Conflict {
                status: 409,
                message: format!(
                    "tag {name:?} already exists in {} (nothing was created)",
                    repo.full_name()
                ),
            });
        }
        let target = self.resolve_target(repo, &options.target).await?;
        let message = options
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string);
        let mut annotated_tag_sha: Option<String> = None;
        if let Some(message) = message.clone() {
            let body = CreateTagObjectRequest {
                tag: name.clone(),
                message: message.clone(),
                object: target.sha.clone(),
                kind: "commit".to_string(),
            };
            let tag_obj: GhGitTagObject = self
                .client
                .post_json(&self.repo_path(repo, "/git/tags"), &body)
                .await?;
            let sha = tag_obj.sha.unwrap_or_default();
            if sha.is_empty() {
                return Err(GitHubError::Decode(
                    "POST /git/tags response did not include the tag object sha".into(),
                ));
            }
            annotated_tag_sha = Some(sha);
        }
        let ref_sha = annotated_tag_sha
            .clone()
            .unwrap_or_else(|| target.sha.clone());
        let ref_body = CreateRefRequest {
            r#ref: format!("refs/tags/{name}"),
            sha: ref_sha.clone(),
        };
        // GitHub returns 422 for an already-existing ref even when the
        // existence check above raced; map it to a clear conflict.
        match self
            .client
            .post_json::<_, GhGitRef>(&self.repo_path(repo, "/git/refs"), &ref_body)
            .await
        {
            Ok(_) => {}
            Err(GitHubError::Validation { status, message })
                if message.to_ascii_lowercase().contains("already exists") =>
            {
                return Err(GitHubError::Conflict { status, message });
            }
            Err(e) => return Err(e),
        }
        // Read the tag back so the response reflects the created object.
        let tag = match self.resolve_tag(repo, &name).await? {
            Some(t) => t,
            None => TagJson {
                name: name.clone(),
                r#ref: format!("refs/tags/{name}"),
                kind: if annotated_tag_sha.is_some() {
                    "annotated".to_string()
                } else {
                    "lightweight".to_string()
                },
                commit_sha: target.sha.clone(),
                tag_sha: annotated_tag_sha,
                message,
                tagger_name: None,
                tagger_email: None,
                created_at: None,
                commit_subject: None,
                commit_author: None,
                url: Some(self.web_tag_url(repo, &name)),
            },
        };
        Ok(TagActionJson {
            repository: repo.full_name(),
            action: "create".to_string(),
            ok: true,
            tag,
            message: Some(format!(
                "created {} tag {name} at {}",
                if ref_sha != target.sha {
                    "annotated"
                } else {
                    "lightweight"
                },
                target.name
            )),
        })
    }

    /// Delete a tag (`DELETE /git/refs/tags/<name>`).
    ///
    /// The tag is read first: a missing tag is [`GitHubError::NotFound`] and
    /// the deleted entry in the result describes what was removed. Deleting
    /// an annotated tag removes the ref; the tag object is left to GitHub's
    /// garbage collection.
    pub async fn delete(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<TagActionJson, GitHubError> {
        let name = validate_tag_name(name)?;
        let Some(tag) = self.resolve_tag(repo, &name).await? else {
            return Err(GitHubError::NotFound {
                status: 404,
                message: format!("tag {name:?} not found in {}", repo.full_name()),
            });
        };
        let path = self.repo_path(repo, &format!("/git/refs/tags/{}", encode_ref_name(&name)));
        self.client
            .send_no_content(reqwest::Method::DELETE, &path)
            .await?;
        Ok(TagActionJson {
            repository: repo.full_name(),
            action: "delete".to_string(),
            ok: true,
            message: Some(format!("deleted tag {name}")),
            tag,
        })
    }

    /// Whether a branch/tag/commit reference exists (used by `release` and
    /// `notes generate`). Returns the resolved commit SHA when found.
    pub async fn resolve_ref(
        &self,
        repo: &GitHubRepository,
        target: &str,
    ) -> Result<Option<String>, GitHubError> {
        match self.resolve_target(repo, target).await {
            Ok(r) => Ok(Some(r.sha)),
            Err(GitHubError::NotFound { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
