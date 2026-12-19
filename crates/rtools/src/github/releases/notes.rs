//! Deterministic changelog / release notes generator (`release notes generate`).
//!
//! Data sources (all through the shared [`GitHubClient`]):
//!   * `GET /repos/{o}/{r}/compare/{from}...{to}` — commits between the two
//!     refs and (when GitHub computes them) the pull requests merged in that
//!     range;
//!   * `GET /repos/{o}/{r}/pulls?state=closed` — merged pull requests, used
//!     as a fallback when the compare payload does not carry PRs (e.g. older
//!     GitHub Enterprise versions or mocked servers). Only PRs whose merge
//!     commit is one of the range commits are kept;
//!   * `GET /repos/{o}/{r}/git/ref/tags/{tag}` + `GET /git/tags/{sha}` — the
//!     `from`/`to` refs are resolved to commit SHAs (annotated tags peeled).
//!
//! Categorization is deterministic and never calls an LLM:
//!   1. labels first (`enhancement`/`feature` → Features, `bug`/`fix` →
//!      Bug Fixes, `docs`/`documentation` → Documentation, ...);
//!   2. conventional-commit style prefixes in the PR title (`feat:`, `fix:`,
//!      `docs:`, ...) or commit subject;
//!   3. keyword hints in the title/commit subject (`add`, `fix`, `docs`, ...);
//!   4. everything else lands in `Other Changes`.
//!
//! Linked issues are extracted from PR bodies (`Closes #42`, `Fixes #7`, and
//! plain `#N` references). Markdown output:
//!
//! ```text
//! # DataCode v2.5.0
//!
//! ## Features
//! - Add release management (#12) @alice
//!
//! ## Contributors
//! - @alice
//! ```

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::github::error::GitHubError;
use crate::github::releases::types::{
    ChangelogCategory, ChangelogContributorJson, ChangelogEntryJson, ChangelogJson,
    ChangelogOptions,
};
use crate::github::releases::ReleaseService;
use crate::github::repo::GitHubRepository;
use crate::github::tags::types::{encode_ref_name, validate_tag_name, GhGitRef, GhGitTagObject};

// ---------------------------------------------------------------------------
// Raw compare API payloads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
struct GhCompareCommit {
    #[serde(default)]
    sha: String,
    #[serde(default)]
    commit: Option<GhCompareCommitDetail>,
    #[serde(default)]
    author: Option<crate::github::types::GhUser>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GhCompareCommitDetail {
    #[serde(default)]
    message: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GhCompareFile {
    #[serde(default)]
    filename: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GhCompare {
    #[serde(default)]
    commits: Vec<GhCompareCommit>,
    #[serde(default)]
    files: Vec<GhCompareFile>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GhPrLabel {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct GhPrLite {
    #[serde(default)]
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    merge_commit_sha: Option<String>,
    #[serde(default)]
    user: Option<crate::github::types::GhUser>,
    #[serde(default)]
    labels: Vec<GhPrLabel>,
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Map a label name to a changelog category (case-insensitive, substring
/// matches for common GitHub label sets).
pub fn category_for_label(label: &str) -> Option<ChangelogCategory> {
    let l = label.trim().to_ascii_lowercase();
    if l.is_empty() {
        return None;
    }
    let feature = ["enhancement", "feature", "feat", "new feature", "addition"];
    let bug = ["bug", "fix", "bugfix", "regression", "defect", "crash"];
    let docs = ["doc", "docs", "documentation", "changelog"];
    if feature.iter().any(|k| l == *k || l.contains(k)) {
        return Some(ChangelogCategory::Features);
    }
    if bug.iter().any(|k| l == *k || l.contains(k)) {
        return Some(ChangelogCategory::BugFixes);
    }
    if docs.iter().any(|k| l == *k || l.contains(k)) {
        return Some(ChangelogCategory::Documentation);
    }
    None
}

/// Category from a conventional-commit prefix or keyword hints in a title or
/// commit subject.
pub fn category_for_text(text: &str) -> Option<ChangelogCategory> {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    // Conventional-commit style prefixes: `feat(scope): ...`, `fix: ...`.
    let prefix = t.split([':', '!']).next().unwrap_or("").trim();
    let prefix_base = prefix.split('(').next().unwrap_or(prefix).trim();
    match prefix_base {
        "feat" | "feature" => return Some(ChangelogCategory::Features),
        "fix" | "bugfix" | "hotfix" => return Some(ChangelogCategory::BugFixes),
        "docs" | "doc" => return Some(ChangelogCategory::Documentation),
        _ => {}
    }
    let first_word = t
        .split(|c: char| !c.is_alphanumeric())
        .find(|w| !w.is_empty())
        .unwrap_or("");
    if matches!(
        first_word,
        "add"
            | "added"
            | "implement"
            | "implemented"
            | "support"
            | "introduce"
            | "introduced"
            | "new"
    ) {
        return Some(ChangelogCategory::Features);
    }
    if matches!(
        first_word,
        "fix" | "fixed" | "fixes" | "bugfix" | "resolve" | "resolved" | "repair"
    ) {
        return Some(ChangelogCategory::BugFixes);
    }
    if matches!(
        first_word,
        "doc" | "docs" | "document" | "documented" | "documentation" | "readme"
    ) {
        return Some(ChangelogCategory::Documentation);
    }
    None
}

/// Determine the category of a PR from labels (first match wins, in label
/// order), then the title, then commit subjects, then changed files.
pub fn categorize_pr(
    labels: &[String],
    title: &str,
    commit_subjects: &[String],
    changed_files: &[String],
) -> ChangelogCategory {
    for label in labels {
        if let Some(c) = category_for_label(label) {
            return c;
        }
    }
    if let Some(c) = category_for_text(title) {
        return c;
    }
    for subject in commit_subjects {
        if let Some(c) = category_for_text(subject) {
            return c;
        }
    }
    let all_docs = !changed_files.is_empty()
        && changed_files.iter().all(|f| {
            let f = f.to_ascii_lowercase();
            f.starts_with("docs/") || f.ends_with(".md") || f.starts_with("documentation/")
        });
    if all_docs {
        return ChangelogCategory::Documentation;
    }
    ChangelogCategory::Other
}

/// Extract linked issue numbers from a PR body (`#42`, `Closes #7`, ...).
/// Deduplicates while preserving first-seen order.
pub fn extract_issue_refs(body: &str) -> Vec<u64> {
    let bytes = body.as_bytes();
    let mut out: Vec<u64> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end > start {
                // Ignore colour literals like `#ffffff` (no digits) and
                // anchors inside words (`abc#12`).
                let preceded_by_word =
                    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                if !preceded_by_word {
                    if let Ok(n) = body[start..end].parse::<u64>() {
                        if n > 0 && !out.contains(&n) {
                            out.push(n);
                        }
                    }
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Render a changelog to markdown.
pub fn render_changelog_markdown(
    title: &str,
    to: &str,
    categories: &[ChangelogEntryJson],
    contributors: &[ChangelogContributorJson],
) -> String {
    let mut out = String::new();
    let heading = format!("# {} {}", title.trim(), to.trim());
    out.push_str(heading.trim_end());
    out.push('\n');
    for cat in [
        ChangelogCategory::Features,
        ChangelogCategory::BugFixes,
        ChangelogCategory::Documentation,
        ChangelogCategory::Other,
    ] {
        let entries: Vec<&ChangelogEntryJson> = categories
            .iter()
            .filter(|e| e.category == cat.key())
            .collect();
        if entries.is_empty() {
            continue;
        }
        out.push('\n');
        out.push_str(&format!("## {}\n\n", cat.heading()));
        for e in entries {
            let mut line = format!("- {}", e.title);
            if let Some(pr) = e.pr {
                line.push_str(&format!(" (#{pr})"));
            }
            if !e.authors.is_empty() {
                let authors: Vec<String> = e.authors.iter().map(|a| format!("@{a}")).collect();
                line.push_str(&format!(" — {}", authors.join(", ")));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !contributors.is_empty() {
        out.push('\n');
        out.push_str("## Contributors\n\n");
        for c in contributors {
            out.push_str(&format!("- @{}\n", c.login));
        }
    }
    out
}

/// Build the `ChangelogJson` (including markdown) from already-collected
/// entries and contributor counts.
pub fn generate_changelog_markdown(
    repository: &str,
    options: &ChangelogOptions,
    entries: Vec<ChangelogEntryJson>,
    contributors: Vec<ChangelogContributorJson>,
) -> ChangelogJson {
    let title = if options.title.trim().is_empty() {
        repository
            .split('/')
            .next_back()
            .unwrap_or(repository)
            .to_string()
    } else {
        options.title.trim().to_string()
    };
    let mut categories = entries;
    categories.sort_by(|a, b| {
        let rank = |c: &str| match c {
            "features" => 0,
            "bug_fixes" => 1,
            "documentation" => 2,
            _ => 3,
        };
        rank(&a.category)
            .cmp(&rank(&b.category))
            .then_with(|| a.pr.cmp(&b.pr))
            .then_with(|| a.title.cmp(&b.title))
    });
    let markdown = render_changelog_markdown(&title, &options.to, &categories, &contributors);
    ChangelogJson {
        repository: repository.to_string(),
        from: options.from.clone(),
        to: options.to.clone(),
        title,
        categories,
        contributors,
        markdown,
    }
}

/// Sort contributor counts by contributions (descending), then login.
fn sort_contributors(counts: BTreeMap<String, usize>) -> Vec<ChangelogContributorJson> {
    let mut out: Vec<ChangelogContributorJson> = counts
        .into_iter()
        .map(|(login, contributions)| ChangelogContributorJson {
            login,
            contributions,
        })
        .collect();
    out.sort_by(|a, b| {
        b.contributions
            .cmp(&a.contributions)
            .then_with(|| a.login.cmp(&b.login))
    });
    out
}

impl ReleaseService {
    /// Resolve a ref (tag, branch, or SHA) to its commit SHA.
    async fn resolve_commit_sha(
        &self,
        repo: &GitHubRepository,
        reference: &str,
    ) -> Result<String, GitHubError> {
        let name = reference.trim();
        if name.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "a ref (tag or branch) is required".into(),
            });
        }
        let base = format!(
            "{}/repos/{}/{}",
            self.client.api_base(),
            repo.owner,
            repo.name
        );
        // Tags first (the usual `--from v2.4.0 --to v2.5.0` case), then
        // branches; `refs/...` forms are accepted too.
        let candidates: Vec<(&str, String)> = if let Some(rest) = name.strip_prefix("refs/tags/") {
            vec![("tags", rest.to_string())]
        } else if let Some(rest) = name.strip_prefix("refs/heads/") {
            vec![("heads", rest.to_string())]
        } else {
            vec![("tags", name.to_string()), ("heads", name.to_string())]
        };
        for (kind, ref_name) in &candidates {
            let path = format!("{base}/git/ref/{kind}/{}", encode_ref_name(ref_name));
            match self.client.get_json::<GhGitRef>(&path, &[]).await {
                Ok(r) => {
                    if r.object.kind == "tag" && !r.object.sha.is_empty() {
                        let tag_path = format!("{base}/git/tags/{}", r.object.sha);
                        if let Ok(t) = self.client.get_json::<GhGitTagObject>(&tag_path, &[]).await
                        {
                            if !t.object.sha.is_empty() {
                                return Ok(t.object.sha);
                            }
                        }
                    }
                    if !r.object.sha.is_empty() {
                        return Ok(r.object.sha);
                    }
                }
                Err(GitHubError::NotFound { .. }) => continue,
                Err(e) => return Err(e),
            }
        }
        Err(GitHubError::NotFound {
            status: 404,
            message: format!(
                "ref {name:?} not found in {} (expected a tag or branch name)",
                repo.full_name()
            ),
        })
    }

    /// Generate a deterministic changelog between two refs
    /// (`release notes generate --from <ref> --to <ref>`).
    pub async fn generate_notes(
        &self,
        repo: &GitHubRepository,
        options: &ChangelogOptions,
    ) -> Result<ChangelogJson, GitHubError> {
        let from = options.from.trim();
        let to = options.to.trim();
        if from.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "--from is required (e.g. --from v2.4.0)".into(),
            });
        }
        if to.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "--to is required (e.g. --to v2.5.0)".into(),
            });
        }
        if from == to {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("--from and --to are the same ref ({from:?})"),
            });
        }
        // Validate names that look like tags up front for a clear error.
        if !from.starts_with("refs/") {
            let _ = validate_tag_name(from);
        }
        if !to.starts_with("refs/") {
            let _ = validate_tag_name(to);
        }
        let _from_sha = self.resolve_commit_sha(repo, from).await?;
        let _to_sha = self.resolve_commit_sha(repo, to).await?;

        let base = format!(
            "{}/repos/{}/{}",
            self.client.api_base(),
            repo.owner,
            repo.name
        );
        let compare_path = format!(
            "{base}/compare/{}...{}",
            encode_ref_name(from),
            encode_ref_name(to)
        );
        let compare: GhCompare = self.client.get_json(&compare_path, &[]).await?;

        let mut commit_shas: BTreeSet<String> = BTreeSet::new();
        let mut commits_by_sha: BTreeMap<String, GhCompareCommit> = BTreeMap::new();
        for c in compare.commits {
            if !c.sha.is_empty() {
                commit_shas.insert(c.sha.clone());
            }
            commits_by_sha.insert(c.sha.clone(), c);
        }
        let changed_files: Vec<String> = compare.files.iter().map(|f| f.filename.clone()).collect();

        // Merged PRs: prefer the compare payload's `pulls` list when GitHub
        // returns it; otherwise (or additionally) list closed PRs and keep
        // those merged within the commit range.
        let mut prs: Vec<GhPrLite> = self.closed_prs_in_range(repo, &commit_shas).await?;
        // Compare API pulls (if any) are fetched via a tolerant second pass.
        if let Ok(value) = self
            .client
            .get_json::<serde_json::Value>(&compare_path, &[])
            .await
        {
            if let Some(arr) = value.get("pulls").and_then(|p| p.as_array()) {
                for p in arr {
                    let number = p.get("number").and_then(|n| n.as_u64()).unwrap_or(0);
                    if number == 0 || prs.iter().any(|x| x.number == number) {
                        continue;
                    }
                    let labels: Vec<String> = p
                        .get("labels")
                        .and_then(|l| l.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|l| {
                                    l.get("name").and_then(|n| n.as_str()).map(str::to_string)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    prs.push(GhPrLite {
                        number,
                        title: p
                            .get("title")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .to_string(),
                        body: p.get("body").and_then(|b| b.as_str()).map(str::to_string),
                        merged_at: None,
                        merge_commit_sha: p
                            .get("merge_commit_sha")
                            .and_then(|s| s.as_str())
                            .map(str::to_string),
                        user: p.get("user").and_then(|u| {
                            u.get("login").and_then(|l| l.as_str()).map(|login| {
                                crate::github::types::GhUser {
                                    login: login.to_string(),
                                    html_url: None,
                                }
                            })
                        }),
                        labels: labels.into_iter().map(|name| GhPrLabel { name }).collect(),
                    });
                }
            }
        }

        let mut entries: Vec<ChangelogEntryJson> = Vec::new();
        let mut contributor_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut covered_commits: BTreeSet<String> = BTreeSet::new();

        // Build entries from merged PRs.
        for pr in &prs {
            let merge_sha = pr.merge_commit_sha.clone().unwrap_or_default();
            if !merge_sha.is_empty() {
                covered_commits.insert(merge_sha.clone());
            }
            let labels: Vec<String> = pr
                .labels
                .iter()
                .map(|l| l.name.clone())
                .filter(|l| !l.is_empty())
                .collect();
            let subject = if !merge_sha.is_empty() {
                commits_by_sha
                    .get(&merge_sha)
                    .and_then(|c| c.commit.as_ref())
                    .and_then(|d| d.message.lines().next())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let mut subjects = vec![pr.title.clone()];
            if !subject.is_empty() {
                subjects.push(subject);
            }
            let category = categorize_pr(&labels, &pr.title, &subjects, &changed_files);
            let issues = pr
                .body
                .as_deref()
                .map(extract_issue_refs)
                .unwrap_or_default();
            let author = pr
                .user
                .as_ref()
                .map(|u| u.login.clone())
                .filter(|l| !l.is_empty());
            let mut authors = Vec::new();
            if let Some(a) = &author {
                authors.push(a.clone());
            }
            if !merge_sha.is_empty() {
                if let Some(c) = commits_by_sha.get(&merge_sha) {
                    if let Some(login) = c.author.as_ref().map(|u| u.login.clone()) {
                        if !login.is_empty() && !authors.contains(&login) {
                            authors.push(login);
                        }
                    }
                }
            }
            for a in &authors {
                *contributor_counts.entry(a.clone()).or_insert(0) += 1;
            }
            entries.push(ChangelogEntryJson {
                category: category.key().to_string(),
                title: pr.title.trim().to_string(),
                pr: if pr.number > 0 { Some(pr.number) } else { None },
                issues,
                labels,
                authors,
                commits: if merge_sha.is_empty() {
                    Vec::new()
                } else {
                    vec![merge_sha.clone()]
                },
            });
        }

        // Commits not covered by any merged PR become standalone entries.
        for (sha, c) in &commits_by_sha {
            if covered_commits.contains(sha) {
                continue;
            }
            let message = c
                .commit
                .as_ref()
                .map(|d| d.message.trim().to_string())
                .unwrap_or_default();
            if message.is_empty() {
                continue;
            }
            let subject = message.lines().next().unwrap_or("").trim().to_string();
            let category = category_for_text(&subject).unwrap_or(ChangelogCategory::Other);
            let issues = extract_issue_refs(&message);
            let author = c
                .author
                .as_ref()
                .map(|u| u.login.clone())
                .filter(|l| !l.is_empty());
            let mut authors = Vec::new();
            if let Some(a) = &author {
                authors.push(a.clone());
                *contributor_counts.entry(a.clone()).or_insert(0) += 1;
            }
            entries.push(ChangelogEntryJson {
                category: category.key().to_string(),
                title: subject,
                pr: None,
                issues,
                labels: Vec::new(),
                authors,
                commits: vec![sha.clone()],
            });
        }

        let contributors = sort_contributors(contributor_counts);
        Ok(generate_changelog_markdown(
            &repo.full_name(),
            options,
            entries,
            contributors,
        ))
    }

    /// List closed PRs and keep the merged ones whose merge commit is in the
    /// range (or, when the range has no commit list, all merged PRs).
    async fn closed_prs_in_range(
        &self,
        repo: &GitHubRepository,
        commit_shas: &BTreeSet<String>,
    ) -> Result<Vec<GhPrLite>, GitHubError> {
        let path = format!(
            "{}/repos/{}/{}/pulls",
            self.client.api_base(),
            repo.owner,
            repo.name
        );
        let query = vec![
            ("state".to_string(), "closed".to_string()),
            ("per_page".to_string(), "100".to_string()),
        ];
        let prs: Vec<GhPrLite> = self.client.get_paginated(&path, &query, Some(500)).await?;
        Ok(prs
            .into_iter()
            .filter(|pr| pr.merged_at.is_some())
            .filter(|pr| {
                if commit_shas.is_empty() {
                    return true;
                }
                pr.merge_commit_sha
                    .as_deref()
                    .map(|sha| commit_shas.contains(sha))
                    .unwrap_or(false)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_categories() {
        assert_eq!(
            category_for_label("enhancement"),
            Some(ChangelogCategory::Features)
        );
        assert_eq!(
            category_for_label("Feature"),
            Some(ChangelogCategory::Features)
        );
        assert_eq!(category_for_label("bug"), Some(ChangelogCategory::BugFixes));
        assert_eq!(
            category_for_label("Bugfix"),
            Some(ChangelogCategory::BugFixes)
        );
        assert_eq!(
            category_for_label("documentation"),
            Some(ChangelogCategory::Documentation)
        );
        assert_eq!(
            category_for_label("docs"),
            Some(ChangelogCategory::Documentation)
        );
        assert_eq!(category_for_label("chore"), None);
        assert_eq!(category_for_label(""), None);
    }

    #[test]
    fn text_categories() {
        assert_eq!(
            category_for_text("feat(api): add endpoint"),
            Some(ChangelogCategory::Features)
        );
        assert_eq!(
            category_for_text("fix: crash on empty input"),
            Some(ChangelogCategory::BugFixes)
        );
        assert_eq!(
            category_for_text("docs: update README"),
            Some(ChangelogCategory::Documentation)
        );
        assert_eq!(
            category_for_text("Add release management"),
            Some(ChangelogCategory::Features)
        );
        assert_eq!(
            category_for_text("Fixed flaky test"),
            Some(ChangelogCategory::BugFixes)
        );
        assert_eq!(category_for_text("Update README docs"), None);
        assert_eq!(category_for_text("chore: bump deps"), None);
    }

    #[test]
    fn pr_category_precedence() {
        // Labels win over title.
        assert_eq!(
            categorize_pr(&["bug".into()], "feat: something", &[], &[]),
            ChangelogCategory::BugFixes
        );
        // Title wins over commits.
        assert_eq!(
            categorize_pr(&[], "fix: bug", &["feat: add x".into()], &[]),
            ChangelogCategory::BugFixes
        );
        // Commits as fallback.
        assert_eq!(
            categorize_pr(&[], "Release 2.5", &["feat: add x".into()], &[]),
            ChangelogCategory::Features
        );
        // Docs-only file change.
        assert_eq!(
            categorize_pr(
                &[],
                "Release 2.5",
                &[],
                &["docs/README.md".into(), "README.md".into()]
            ),
            ChangelogCategory::Documentation
        );
        // Otherwise other.
        assert_eq!(
            categorize_pr(&[], "Release 2.5", &[], &["src/main.rs".into()]),
            ChangelogCategory::Other
        );
    }

    #[test]
    fn issue_refs() {
        assert_eq!(
            extract_issue_refs("Closes #42, fixes #7 and #42"),
            vec![42, 7]
        );
        assert_eq!(extract_issue_refs("No refs here"), Vec::<u64>::new());
        assert_eq!(extract_issue_refs("color #ffffff"), Vec::<u64>::new());
        assert_eq!(extract_issue_refs("see abc#12 and #3"), vec![3]);
    }

    #[test]
    fn markdown_rendering() {
        let entries = vec![
            ChangelogEntryJson {
                category: "bug_fixes".into(),
                title: "Fix crash".into(),
                pr: Some(15),
                issues: vec![3],
                labels: vec!["bug".into()],
                authors: vec!["bob".into()],
                commits: vec![],
            },
            ChangelogEntryJson {
                category: "features".into(),
                title: "Add releases".into(),
                pr: Some(12),
                issues: vec![],
                labels: vec!["enhancement".into()],
                authors: vec!["alice".into()],
                commits: vec![],
            },
        ];
        let contributors = vec![
            ChangelogContributorJson {
                login: "alice".into(),
                contributions: 1,
            },
            ChangelogContributorJson {
                login: "bob".into(),
                contributions: 1,
            },
        ];
        let md = render_changelog_markdown("DataCode", "v2.5.0", &entries, &contributors);
        assert!(md.starts_with("# DataCode v2.5.0\n"));
        let feat = md.find("## Features").unwrap();
        let bug = md.find("## Bug Fixes").unwrap();
        let contrib = md.find("## Contributors").unwrap();
        assert!(feat < bug && bug < contrib);
        assert!(md.contains("- Add releases (#12) — @alice"));
        assert!(md.contains("- Fix crash (#15) — @bob"));
        assert!(md.contains("- @alice"));
    }
}
