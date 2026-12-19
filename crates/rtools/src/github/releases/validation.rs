//! Release validation (`release validate <TAG>`): read-only readiness checks
//! that never publish anything.
//!
//! Checks performed (in order):
//!   1. `tag_exists` — the git tag exists (`GET /git/ref/tags/<tag>`);
//!   2. `target_commit` — the commit the tag points to exists
//!      (`GET /git/commits/<sha>`);
//!   3. `release_not_published` — no already-published (non-draft) release
//!      exists for the tag (`GET /releases/tags/<tag>`); a draft is fine
//!      (and reported as such);
//!   4. `release_notes` — the release (or draft) has non-empty release notes;
//!   5. `assets` — every `--expect-asset NAME` is attached to the release
//!      (and the release has at least one asset when `--expect-asset` is not
//!      given: a warning when empty, an error for missing expected assets);
//!   6. `ci_checks` — CI checks for the tag commit exist (`--require-ci`
//!      turns a missing check set into an error; otherwise a warning);
//!   7. `required_checks` — no pending/failed checks (`--require-checks`
//!      turns pending/failed checks into errors; otherwise a warning).
//!
//! A check has a `status` of `ok`, `warning` or `error`; the release is
//! `READY` only when there is no `error`.

use crate::github::error::GitHubError;
use crate::github::pr::checks::is_pending;
use crate::github::pr::PullRequestService;
use crate::github::releases::types::{
    GhRelease, ReleaseValidateJson, ReleaseValidateOptions, ReleaseValidationCheckJson,
};
use crate::github::releases::ReleaseService;
use crate::github::repo::GitHubRepository;
use crate::github::tags::types::{encode_ref_name, validate_tag_name, GhGitRef, GhGitTagObject};

fn check(name: &str, status: &str, message: impl Into<String>) -> ReleaseValidationCheckJson {
    ReleaseValidationCheckJson {
        name: name.to_string(),
        status: status.to_string(),
        message: message.into(),
    }
}

impl ReleaseService {
    /// Validate that `tag` is ready to be released. Never mutates anything on
    /// GitHub: only GET requests are issued.
    pub async fn validate(
        &self,
        repo: &GitHubRepository,
        tag: &str,
        options: &ReleaseValidateOptions,
    ) -> Result<ReleaseValidateJson, GitHubError> {
        let tag = validate_tag_name(tag)?;
        let base = format!(
            "{}/repos/{}/{}",
            self.client.api_base(),
            repo.owner,
            repo.name
        );
        let mut checks: Vec<ReleaseValidationCheckJson> = Vec::new();

        // 1. Tag exists.
        let ref_path = format!("{base}/git/ref/tags/{}", encode_ref_name(&tag));
        let tag_ref: Option<GhGitRef> = match self.client.get_json(&ref_path, &[]).await {
            Ok(r) => Some(r),
            Err(GitHubError::NotFound { .. }) => None,
            Err(e) => return Err(e),
        };
        let Some(tag_ref) = tag_ref else {
            checks.push(check(
                "tag_exists",
                "error",
                format!("tag {tag} does not exist in {}", repo.full_name()),
            ));
            return Ok(finish(&repo.full_name(), &tag, checks));
        };
        checks.push(check(
            "tag_exists",
            "ok",
            format!("tag {tag} exists ({})", tag_ref.r#ref),
        ));

        // 2. Target commit exists (peel annotated tags).
        let mut commit_sha = tag_ref.object.sha.clone();
        if tag_ref.object.kind == "tag" && !commit_sha.is_empty() {
            let tag_path = format!("{base}/git/tags/{}", commit_sha);
            if let Ok(t) = self.client.get_json::<GhGitTagObject>(&tag_path, &[]).await {
                if !t.object.sha.is_empty() {
                    commit_sha = t.object.sha;
                }
            }
        }
        let commit_path = format!("{base}/git/commits/{commit_sha}");
        let commit_ok = !commit_sha.is_empty()
            && self
                .client
                .get_json::<serde_json::Value>(&commit_path, &[])
                .await
                .is_ok();
        if commit_ok {
            checks.push(check(
                "target_commit",
                "ok",
                format!("target commit {} exists", short_sha(&commit_sha)),
            ));
        } else {
            checks.push(check(
                "target_commit",
                "error",
                format!(
                    "target commit {} could not be found",
                    if commit_sha.is_empty() {
                        "(none)"
                    } else {
                        &commit_sha
                    }
                ),
            ));
        }

        // 3. No already-published release.
        let release_path = format!("{base}/releases/tags/{}", encode_ref_name(&tag));
        let release: Option<GhRelease> = match self.client.get_json(&release_path, &[]).await {
            Ok(r) => Some(r),
            Err(GitHubError::NotFound { .. }) => None,
            Err(e) => return Err(e),
        };
        let published = release.as_ref().map(|r| !r.draft).unwrap_or(false);
        if published {
            checks.push(check(
                "release_not_published",
                "error",
                format!(
                    "a release for {tag} is already published (id {})",
                    release.as_ref().map(|r| r.id).unwrap_or(0)
                ),
            ));
        } else if let Some(r) = &release {
            checks.push(check(
                "release_not_published",
                "ok",
                format!(
                    "release for {tag} is a draft (id {}); not published yet",
                    r.id
                ),
            ));
        } else {
            checks.push(check(
                "release_not_published",
                "ok",
                format!("no published release exists for {tag}"),
            ));
        }

        // 4. Release notes present.
        let body = release
            .as_ref()
            .and_then(|r| r.body.as_deref())
            .map(str::trim)
            .unwrap_or("");
        if !body.is_empty() {
            checks.push(check(
                "release_notes",
                "ok",
                format!("release notes present ({} chars)", body.chars().count()),
            ));
        } else if release.is_some() {
            checks.push(check(
                "release_notes",
                "error",
                format!("release for {tag} has no release notes"),
            ));
        } else {
            checks.push(check(
                "release_notes",
                "error",
                format!("no release (or draft) with release notes exists for {tag}"),
            ));
        }

        // 5. Assets.
        let assets: Vec<String> = release
            .as_ref()
            .map(|r| r.assets.iter().map(|a| a.name.clone()).collect())
            .unwrap_or_default();
        if options.expect_assets.is_empty() {
            if release.is_some() {
                if assets.is_empty() {
                    checks.push(check(
                        "assets",
                        "warning",
                        format!("release {tag} has no assets attached"),
                    ));
                } else {
                    checks.push(check(
                        "assets",
                        "ok",
                        format!("{} asset(s) attached: {}", assets.len(), assets.join(", ")),
                    ));
                }
            } else {
                checks.push(check(
                    "assets",
                    "warning",
                    format!("no release for {tag}; assets cannot be checked"),
                ));
            }
        } else {
            let missing: Vec<&str> = options
                .expect_assets
                .iter()
                .map(|s| s.as_str())
                .filter(|want| !assets.iter().any(|a| a == want))
                .collect();
            if missing.is_empty() {
                checks.push(check(
                    "assets",
                    "ok",
                    format!(
                        "expected asset(s) present: {}",
                        options.expect_assets.join(", ")
                    ),
                ));
            } else {
                checks.push(check(
                    "assets",
                    "error",
                    format!(
                        "missing expected asset(s): {} (attached: {})",
                        missing.join(", "),
                        if assets.is_empty() {
                            "none".to_string()
                        } else {
                            assets.join(", ")
                        }
                    ),
                ));
            }
        }

        // 6/7. CI checks for the tag's target commit.
        if commit_ok {
            let prs = PullRequestService::new(self.client.clone());
            match prs.checks_for_ref(repo, 0, &commit_sha).await {
                Ok(checks_json) => {
                    if checks_json.total == 0 {
                        let status = if options.require_ci {
                            "error"
                        } else {
                            "warning"
                        };
                        checks.push(check(
                            "ci_checks",
                            status,
                            format!("no CI checks found for commit {}", short_sha(&commit_sha)),
                        ));
                    } else {
                        checks.push(check(
                            "ci_checks",
                            "ok",
                            format!(
                                "{} CI check(s) found for commit {} (overall: {})",
                                checks_json.total,
                                short_sha(&commit_sha),
                                checks_json.overall_state
                            ),
                        ));
                        let all: Vec<_> = checks_json
                            .check_runs
                            .iter()
                            .chain(checks_json.statuses.iter())
                            .collect();
                        let pending: Vec<&str> = all
                            .iter()
                            .filter(|c| is_pending(&c.normalized_state))
                            .map(|c| c.name.as_str())
                            .collect();
                        let failed: Vec<&str> = all
                            .iter()
                            .filter(|c| {
                                !is_pending(&c.normalized_state)
                                    && matches!(
                                        c.normalized_state.as_str(),
                                        "failure"
                                            | "error"
                                            | "cancelled"
                                            | "timed_out"
                                            | "action_required"
                                            | "stale"
                                    )
                            })
                            .map(|c| c.name.as_str())
                            .collect();
                        let status = if options.require_checks {
                            "error"
                        } else {
                            "warning"
                        };
                        if pending.is_empty() && failed.is_empty() {
                            checks.push(check(
                                "required_checks",
                                "ok",
                                format!(
                                    "all {} check(s) completed successfully",
                                    checks_json.total
                                ),
                            ));
                        } else if !pending.is_empty() {
                            checks.push(check(
                                "required_checks",
                                status,
                                format!(
                                    "{} pending check(s): {}",
                                    pending.len(),
                                    pending.join(", ")
                                ),
                            ));
                        } else {
                            checks.push(check(
                                "required_checks",
                                status,
                                format!("{} failed check(s): {}", failed.len(), failed.join(", ")),
                            ));
                        }
                    }
                }
                Err(_) => {
                    let status = if options.require_ci {
                        "error"
                    } else {
                        "warning"
                    };
                    checks.push(check(
                        "ci_checks",
                        status,
                        format!(
                            "CI checks could not be read for commit {}",
                            short_sha(&commit_sha)
                        ),
                    ));
                }
            }
        } else {
            let status = if options.require_ci {
                "error"
            } else {
                "warning"
            };
            checks.push(check(
                "ci_checks",
                status,
                "skipped: target commit does not exist",
            ));
        }

        Ok(finish(&repo.full_name(), &tag, checks))
    }
}

fn finish(
    repository: &str,
    tag: &str,
    checks: Vec<ReleaseValidationCheckJson>,
) -> ReleaseValidateJson {
    let ready = !checks.iter().any(|c| c.status == "error");
    ReleaseValidateJson {
        repository: repository.to_string(),
        tag: tag.to_string(),
        checks,
        ready,
        result: if ready { "READY" } else { "NOT READY" }.to_string(),
    }
}

fn short_sha(sha: &str) -> &str {
    if sha.len() > 7 {
        &sha[..7]
    } else {
        sha
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_depends_on_errors() {
        let ok = finish(
            "acme/widgets",
            "v1.0.0",
            vec![
                check("tag_exists", "ok", "x"),
                check("assets", "warning", "y"),
            ],
        );
        assert!(ok.ready);
        assert_eq!(ok.result, "READY");
        let bad = finish(
            "acme/widgets",
            "v1.0.0",
            vec![
                check("tag_exists", "ok", "x"),
                check("release_notes", "error", "z"),
            ],
        );
        assert!(!bad.ready);
        assert_eq!(bad.result, "NOT READY");
    }

    #[test]
    fn short_sha_truncates() {
        assert_eq!(short_sha("0123456789abcdef"), "0123456");
        assert_eq!(short_sha("abc"), "abc");
    }
}
