//! Additional git tools: `git.add`, `git.show` and `git.checkout`.
//!
//! - `git.add` stages one or more workspace files (`Permission::GitWrite`).
//! - `git.show` returns a commit or object (`read`).
//! - `git.checkout` switches branches or creates a new one; it refuses to run
//!   on a dirty working tree unless `force=true` (`Permission::GitWrite`).

use std::path::Path;

use git2::{build::CheckoutBuilder, Oid, Repository};
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::GitError;

// ---------------------------------------------------------------------------
// git.add
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitAddOptions {
    pub path: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitAddReport {
    pub staged: Vec<String>,
    pub count: usize,
}

pub fn git_add(ctx: &ToolContext, options: GitAddOptions) -> Result<GitAddReport, GitError> {
    if options.files.is_empty() {
        return Err(GitError::InvalidArgument(
            "files must contain at least one path".into(),
        ));
    }
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    // Resolve all files first (read guard — no secrets or escapes).
    let mut resolved = Vec::with_capacity(options.files.len());
    for file in &options.files {
        let abs = WorkspaceSecurity::resolve_existing(ctx, file)?;
        resolved.push((file.clone(), abs));
    }
    match super::backend::open_backend(ctx, &path, super::backend::Expect::Dir)? {
        super::backend::Backend::Libgit2(repo) => add_libgit2(&repo, &resolved),
        super::backend::Backend::Cli { toplevel } => add_cli(&toplevel, &resolved),
    }
}

fn add_libgit2(
    repo: &Repository,
    resolved: &[(String, std::path::PathBuf)],
) -> Result<GitAddReport, GitError> {
    let wd = std::fs::canonicalize(
        repo.workdir()
            .ok_or_else(|| GitError::NotARepository("bare repository".into()))?,
    )?;
    let mut index = repo.index()?;
    let mut staged = Vec::new();
    for (original, abs) in resolved {
        let rel = abs
            .strip_prefix(&wd)
            .map_err(|_| GitError::InvalidArgument(format!("file outside repository: {original}")))?
            .to_string_lossy()
            .replace('\\', "/");
        index.add_path(Path::new(&rel))?;
        staged.push(rel);
    }
    index.write()?;
    Ok(GitAddReport {
        count: staged.len(),
        staged,
    })
}

fn add_cli(
    toplevel: &Path,
    resolved: &[(String, std::path::PathBuf)],
) -> Result<GitAddReport, GitError> {
    let mut staged = Vec::new();
    for (original, abs) in resolved {
        let rel = abs
            .strip_prefix(toplevel)
            .map_err(|_| GitError::InvalidArgument(format!("file outside repository: {original}")))?
            .to_string_lossy()
            .replace('\\', "/");
        super::cli_backend::run_git(toplevel, &["add", "--", &rel])?;
        staged.push(rel);
    }
    Ok(GitAddReport {
        count: staged.len(),
        staged,
    })
}

// ---------------------------------------------------------------------------
// git.show
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitShowOptions {
    pub path: String,
    /// Commit-ish (commit hash, branch, tag, `HEAD~1`, ...). Defaults to `HEAD`.
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    /// File to show at that revision instead of the commit.
    pub file: Option<String>,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitShowReport {
    #[serde(rename = "ref")]
    pub reference: String,
    pub hash: String,
    pub author: String,
    pub email: String,
    pub timestamp: i64,
    pub message: String,
    pub parents: Vec<String>,
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    pub truncated: bool,
}

const DEFAULT_SHOW_MAX_BYTES: usize = 256 * 1024;

pub fn git_show(ctx: &ToolContext, options: GitShowOptions) -> Result<GitShowReport, GitError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let reference = options
        .reference
        .clone()
        .filter(|r| !r.trim().is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    let max_bytes = options.max_bytes.unwrap_or(DEFAULT_SHOW_MAX_BYTES);
    match super::backend::open_backend(ctx, &path, super::backend::Expect::Dir)? {
        super::backend::Backend::Libgit2(repo) => {
            show_libgit2(ctx, &repo, &reference, &options, max_bytes)
        }
        super::backend::Backend::Cli { toplevel } => {
            show_cli(ctx, &toplevel, &reference, &options, max_bytes)
        }
    }
}

fn truncate_to(mut text: String, max_bytes: usize) -> (String, bool) {
    if max_bytes > 0 && text.len() > max_bytes {
        let mut cut = max_bytes;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        (text, true)
    } else {
        (text, false)
    }
}

fn show_libgit2(
    ctx: &ToolContext,
    repo: &Repository,
    reference: &str,
    options: &GitShowOptions,
    max_bytes: usize,
) -> Result<GitShowReport, GitError> {
    let object = repo
        .revparse_single(reference)
        .map_err(|e| GitError::InvalidArgument(format!("unknown revision {reference}: {e}")))?;

    if let Some(file) = &options.file {
        let abs = workspace_rel(ctx, repo, file)?;
        let tree = object.peel_to_tree()?;
        let entry = tree.get_path(Path::new(&abs)).map_err(|_| {
            GitError::InvalidArgument(format!("file {file} not found at {reference}"))
        })?;
        let blob = repo.find_blob(entry.id())?;
        let raw = String::from_utf8_lossy(blob.content()).into_owned();
        let (content, truncated) = truncate_to(raw, max_bytes);
        let commit = object.peel_to_commit()?;
        let author = commit.author();
        return Ok(GitShowReport {
            reference: reference.to_string(),
            hash: commit.id().to_string(),
            author: author.name().unwrap_or("").to_string(),
            email: author.email().unwrap_or("").to_string(),
            timestamp: commit.time().seconds(),
            message: commit.message().unwrap_or("").to_string(),
            parents: commit.parent_ids().map(|id| id.to_string()).collect(),
            files: Vec::new(),
            patch: None,
            content: Some(content),
            truncated,
        });
    }

    let commit = object
        .peel_to_commit()
        .map_err(|_| GitError::InvalidArgument(format!("{reference} is not a commit")))?;
    let tree = commit.tree()?;
    let parent_tree = match commit.parent(0) {
        Ok(parent) => Some(parent.tree()?),
        Err(_) => None,
    };
    let diff = repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)?;
    let mut files = Vec::new();
    diff.foreach(
        &mut |delta, _| {
            if let Some(p) = delta.new_file().path().or_else(|| delta.old_file().path()) {
                files.push(p.to_string_lossy().replace('\\', "/"));
            }
            true
        },
        None,
        None,
        None,
    )?;
    let mut patch = String::new();
    diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
        if max_bytes == 0 || patch.len() < max_bytes {
            let origin = line.origin();
            if matches!(origin, '+' | '-' | ' ') {
                patch.push(origin);
            }
            patch.push_str(&String::from_utf8_lossy(line.content()));
        }
        true
    })?;
    let (patch, truncated) = truncate_to(patch, max_bytes);
    let author = commit.author();
    Ok(GitShowReport {
        reference: reference.to_string(),
        hash: commit.id().to_string(),
        author: author.name().unwrap_or("").to_string(),
        email: author.email().unwrap_or("").to_string(),
        timestamp: commit.time().seconds(),
        message: commit.message().unwrap_or("").to_string(),
        parents: commit.parent_ids().map(|id| id.to_string()).collect(),
        files,
        patch: Some(patch),
        content: None,
        truncated,
    })
}

fn workspace_rel(ctx: &ToolContext, repo: &Repository, file: &str) -> Result<String, GitError> {
    let abs = WorkspaceSecurity::resolve_existing(ctx, file)?;
    let wd = std::fs::canonicalize(
        repo.workdir()
            .ok_or_else(|| GitError::NotARepository("bare repository".into()))?,
    )?;
    Ok(abs
        .strip_prefix(&wd)
        .map_err(|_| GitError::InvalidArgument(format!("file outside repository: {file}")))?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn show_cli(
    ctx: &ToolContext,
    toplevel: &Path,
    reference: &str,
    options: &GitShowOptions,
    max_bytes: usize,
) -> Result<GitShowReport, GitError> {
    let verify = super::cli_backend::run_git(
        toplevel,
        &["rev-parse", "--verify", &format!("{reference}^{{commit}}")],
    )
    .map_err(|e| GitError::InvalidArgument(format!("unknown revision {reference}: {e}")))?;
    let hash = String::from_utf8_lossy(&verify).trim().to_string();
    let meta = super::cli_backend::run_git(
        toplevel,
        &[
            "show",
            "-s",
            "--format=%an%x00%ae%x00%at%x00%P%x00%B",
            &hash,
        ],
    )?;
    let text = String::from_utf8_lossy(&meta).into_owned();
    let fields: Vec<&str> = text.splitn(5, '\0').collect();
    if fields.len() < 5 {
        return Err(GitError::Cli("unexpected git show output".into()));
    }
    let parents: Vec<String> = fields[3].split_whitespace().map(str::to_string).collect();

    if let Some(file) = &options.file {
        let rel = {
            let abs = WorkspaceSecurity::resolve_existing(ctx, file)?;
            abs.strip_prefix(toplevel)
                .map_err(|_| GitError::InvalidArgument(format!("file outside repository: {file}")))?
                .to_string_lossy()
                .replace('\\', "/")
        };
        let out = super::cli_backend::run_git(toplevel, &["show", &format!("{hash}:{rel}")])
            .map_err(|_| {
                GitError::InvalidArgument(format!("file {file} not found at {reference}"))
            })?;
        let raw = String::from_utf8_lossy(&out).into_owned();
        let (content, truncated) = truncate_to(raw, max_bytes);
        return Ok(GitShowReport {
            reference: reference.to_string(),
            hash,
            author: fields[0].to_string(),
            email: fields[1].to_string(),
            timestamp: fields[2].trim().parse().unwrap_or(0),
            message: fields[4].to_string(),
            parents,
            files: Vec::new(),
            patch: None,
            content: Some(content),
            truncated,
        });
    }

    let names_out =
        super::cli_backend::run_git(toplevel, &["show", "--name-only", "--format=", &hash])?;
    let files: Vec<String> = String::from_utf8_lossy(&names_out)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let patch_out = super::cli_backend::run_git(
        toplevel,
        &["show", "--no-color", "--patch", "--format=", &hash],
    )?;
    let (patch, truncated) =
        truncate_to(String::from_utf8_lossy(&patch_out).into_owned(), max_bytes);
    Ok(GitShowReport {
        reference: reference.to_string(),
        hash,
        author: fields[0].to_string(),
        email: fields[1].to_string(),
        timestamp: fields[2].trim().parse().unwrap_or(0),
        message: fields[4].to_string(),
        parents,
        files,
        patch: Some(patch),
        content: None,
        truncated,
    })
}

// ---------------------------------------------------------------------------
// git.checkout
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GitCheckoutOptions {
    pub path: String,
    /// Branch (or commit-ish) to check out.
    pub branch: String,
    /// Create a new branch from the current `HEAD` (or `start_point`) and
    /// switch to it.
    pub create: Option<bool>,
    /// Start point for `create=true`.
    pub start_point: Option<String>,
    /// Allow switching when the working tree has local changes.
    pub force: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitCheckoutReport {
    pub previous_branch: Option<String>,
    pub branch: String,
    pub created: bool,
    pub hash: String,
}

fn validate_branch_name(name: &str) -> Result<(), GitError> {
    if name.trim().is_empty() {
        return Err(GitError::InvalidArgument("branch is required".into()));
    }
    if name.starts_with('-')
        || name.contains("..")
        || name.contains('~')
        || name.contains('^')
        || name.contains(':')
        || name.contains(' ')
        || name.contains('\\')
        || name.chars().any(|c| c.is_control())
    {
        return Err(GitError::InvalidArgument(format!(
            "invalid branch name: {name}"
        )));
    }
    Ok(())
}

pub fn git_checkout(
    ctx: &ToolContext,
    options: GitCheckoutOptions,
) -> Result<GitCheckoutReport, GitError> {
    validate_branch_name(&options.branch)?;
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let create = options.create.unwrap_or(false);
    let force = options.force.unwrap_or(false);
    match super::backend::open_backend(ctx, &path, super::backend::Expect::Dir)? {
        super::backend::Backend::Libgit2(repo) => checkout_libgit2(&repo, &options, create, force),
        super::backend::Backend::Cli { toplevel } => {
            checkout_cli(&toplevel, &options, create, force)
        }
    }
}

fn ensure_clean_libgit2(repo: &Repository) -> Result<(), GitError> {
    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true).include_ignored(false);
    let statuses = repo.statuses(Some(&mut opts))?;
    let dirty: Vec<String> = statuses
        .iter()
        .filter_map(|e| e.path().ok().map(str::to_string))
        .collect();
    if !dirty.is_empty() {
        return Err(GitError::InvalidArgument(format!(
            "working tree has uncommitted changes ({} file(s)); commit or stash them, or pass force=true",
            dirty.len()
        )));
    }
    Ok(())
}

fn checkout_libgit2(
    repo: &Repository,
    options: &GitCheckoutOptions,
    create: bool,
    force: bool,
) -> Result<GitCheckoutReport, GitError> {
    let previous_branch = repo
        .head()
        .ok()
        .and_then(|h| h.shorthand().ok().map(str::to_string));
    if !force {
        ensure_clean_libgit2(repo)?;
    }
    let mut builder = CheckoutBuilder::new();
    builder.force();
    let mut created = false;
    if create {
        let start = options
            .start_point
            .clone()
            .unwrap_or_else(|| "HEAD".to_string());
        let object = repo
            .revparse_single(&start)
            .map_err(|e| GitError::InvalidArgument(format!("unknown start point {start}: {e}")))?;
        let commit = object
            .peel_to_commit()
            .map_err(|_| GitError::InvalidArgument(format!("{start} is not a commit")))?;
        let branch = repo.branch(&options.branch, &commit, false).map_err(|e| {
            GitError::InvalidArgument(format!("cannot create branch {}: {e}", options.branch))
        })?;
        let refname = branch
            .get()
            .name()
            .map_err(|e| GitError::Cli(format!("branch has no name: {e}")))?
            .to_string()
            .to_string();
        repo.set_head(&refname)?;
        repo.checkout_head(Some(&mut builder))?;
        created = true;
    } else {
        // Resolve local branch, then remote branch (`origin/<name>`), then commit.
        let refname = if let Ok(branch) = repo.find_branch(&options.branch, git2::BranchType::Local)
        {
            branch
                .get()
                .name()
                .map_err(|e| GitError::Cli(format!("branch has no name: {e}")))?
                .to_string()
                .to_string()
        } else if let Ok(remote) = repo.find_branch(
            &format!("origin/{}", options.branch),
            git2::BranchType::Remote,
        ) {
            let target = remote.get().peel_to_commit()?;
            let local = repo.branch(&options.branch, &target, false)?;
            local
                .get()
                .name()
                .map_err(|e| GitError::Cli(format!("branch has no name: {e}")))?
                .to_string()
                .to_string()
        } else {
            let object = repo.revparse_single(&options.branch).map_err(|e| {
                GitError::InvalidArgument(format!("unknown branch {}: {e}", options.branch))
            })?;
            object.peel_to_commit().map_err(|_| {
                GitError::InvalidArgument(format!("{} is not a commit", options.branch))
            })?;
            // Detached checkout.
            let oid: Oid = object.id();
            repo.set_head_detached(oid)?;
            repo.checkout_head(Some(&mut builder))?;
            return Ok(GitCheckoutReport {
                previous_branch,
                branch: options.branch.clone(),
                created: false,
                hash: oid.to_string(),
            });
        };
        repo.set_head(&refname)?;
        repo.checkout_head(Some(&mut builder))?;
    }
    let hash = repo.head()?.peel_to_commit()?.id().to_string();
    Ok(GitCheckoutReport {
        previous_branch,
        branch: options.branch.clone(),
        created,
        hash,
    })
}

fn checkout_cli(
    toplevel: &Path,
    options: &GitCheckoutOptions,
    create: bool,
    force: bool,
) -> Result<GitCheckoutReport, GitError> {
    let previous_branch =
        super::cli_backend::run_git(toplevel, &["symbolic-ref", "--short", "-q", "HEAD"])
            .ok()
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .filter(|s| !s.is_empty());
    if !force {
        let status = super::cli_backend::run_git(toplevel, &["status", "--porcelain"])?;
        let status_text = String::from_utf8_lossy(&status).into_owned();
        let dirty: Vec<&str> = status_text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect();
        if !dirty.is_empty() {
            return Err(GitError::InvalidArgument(format!(
                "working tree has uncommitted changes ({} file(s)); commit or stash them, or pass force=true",
                dirty.len()
            )));
        }
    }
    let mut args: Vec<&str> = vec!["checkout"];
    if create {
        args.push("-b");
    }
    args.push(&options.branch);
    if let (true, Some(start)) = (create, options.start_point.as_deref()) {
        args.push(start);
    }
    super::cli_backend::run_git(toplevel, &args)?;
    let hash = String::from_utf8_lossy(&super::cli_backend::run_git(
        toplevel,
        &["rev-parse", "HEAD"],
    )?)
    .trim()
    .to_string();
    Ok(GitCheckoutReport {
        previous_branch,
        branch: options.branch.clone(),
        created: create,
        hash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        {
            let mut cfg = repo.config().unwrap();
            cfg.set_str("user.name", "Test").unwrap();
            cfg.set_str("user.email", "test@example.com").unwrap();
        }
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let ctx = ToolContext::new(dir.path()).unwrap();
        git_add(
            &ctx,
            GitAddOptions {
                path: ".".into(),
                files: vec!["a.txt".into()],
            },
        )
        .unwrap();
        super::super::commit::git_commit(
            &ctx,
            super::super::commit::GitCommitOptions {
                path: ".".into(),
                message: "initial".into(),
                files: vec![],
                dry_run: false,
            },
        )
        .unwrap();
        dir
    }

    #[test]
    fn add_show_checkout_roundtrip() {
        let dir = init_repo();
        let ctx = ToolContext::new(dir.path()).unwrap();
        let show = git_show(
            &ctx,
            GitShowOptions {
                path: ".".into(),
                reference: Some("HEAD".into()),
                file: Some("a.txt".into()),
                max_bytes: None,
            },
        )
        .unwrap();
        assert_eq!(show.content.as_deref(), Some("one\n"));
        assert_eq!(show.author, "Test");

        let full = git_show(
            &ctx,
            GitShowOptions {
                path: ".".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(full.patch.is_some());
        assert!(full.files.contains(&"a.txt".to_string()));

        // Create and switch to a feature branch.
        let created = git_checkout(
            &ctx,
            GitCheckoutOptions {
                path: ".".into(),
                branch: "feature".into(),
                create: Some(true),
                start_point: None,
                force: None,
            },
        )
        .unwrap();
        assert!(created.created);
        assert_eq!(created.branch, "feature");

        // Dirty tree blocks switching back.
        std::fs::write(dir.path().join("a.txt"), "dirty\n").unwrap();
        let err = git_checkout(
            &ctx,
            GitCheckoutOptions {
                path: ".".into(),
                branch: "master".into(),
                create: None,
                start_point: None,
                force: None,
            },
        )
        .unwrap_err();
        assert!(matches!(err, GitError::InvalidArgument(_)), "{err}");
    }

    #[test]
    fn rejects_invalid_branch_names() {
        let dir = init_repo();
        let ctx = ToolContext::new(dir.path()).unwrap();
        for bad in ["-x", "a..b", "a b", ""] {
            let err = git_checkout(
                &ctx,
                GitCheckoutOptions {
                    path: ".".into(),
                    branch: bad.into(),
                    create: Some(true),
                    start_point: None,
                    force: None,
                },
            )
            .unwrap_err();
            assert!(matches!(err, GitError::InvalidArgument(_)), "{bad}: {err}");
        }
    }
}
