//! Repository backend selection.
//!
//! libgit2 (bundled by `git2` 0.21 / `libgit2-sys` 0.18) cannot open SHA-256
//! repositories in any current release — `GIT_EXPERIMENTAL_SHA256` compiles the
//! flag but does not implement repository support. To provide transparent
//! SHA-1 + SHA-256 support without forking libgit2, we dispatch:
//!
//!   * SHA-1 repositories → `Backend::Libgit2` (existing in-process code path,
//!     zero behavioural change, no external dependency).
//!   * SHA-256 repositories → `Backend::Cli` (system `git` CLI, which has full
//!     SHA-256 support since 2.29).
//!
//! Detection reads `[extensions] objectformat` from the repo config, walking
//! through `commondir` for linked worktrees and `gitdir:` indirection for
//! submodules.

use std::path::{Path, PathBuf};

use git2::Repository;

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::GitError;
use super::status::ensure_repo_in_workspace;

pub(crate) enum Backend {
    Libgit2(Repository),
    Cli { toplevel: PathBuf },
}

pub(crate) enum Expect {
    Dir,
    File,
}

pub(crate) fn open_backend(
    ctx: &ToolContext,
    path: &str,
    expect: Expect,
) -> Result<Backend, GitError> {
    let resolved = WorkspaceSecurity::resolve_existing(ctx, path)?;
    match expect {
        Expect::Dir if !resolved.is_dir() => {
            return Err(GitError::NotADirectory(path.to_string()));
        }
        Expect::File if !resolved.is_file() => {
            return Err(GitError::NotAFile(path.to_string()));
        }
        _ => {}
    }
    let start = if resolved.is_file() {
        resolved
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| resolved.clone())
    } else {
        resolved.clone()
    };
    match Repository::discover(&start) {
        Ok(repo) => {
            ensure_repo_in_workspace(ctx, &repo)?;
            Ok(Backend::Libgit2(repo))
        }
        Err(err) => {
            let Some(gitdir) = find_gitdir(&start) else {
                return Err(GitError::NotARepository(path.to_string()));
            };
            if read_object_format(&gitdir).as_deref() != Some("sha256") {
                return Err(GitError::RepositoryOpen {
                    path: resolved.to_string_lossy().into_owned(),
                    message: err.message().to_string(),
                });
            }
            // SHA-256: use the system `git` CLI backend.
            let toplevel = match cli_toplevel(&start) {
                Ok(t) => t,
                Err(GitError::Cli(msg)) if msg.contains("work tree") => {
                    return Err(GitError::NotARepository(format!(
                        "{path}: bare repository"
                    )));
                }
                Err(e) => {
                    return Err(GitError::UnsupportedObjectFormat {
                        path: resolved.to_string_lossy().into_owned(),
                        format: "sha256".to_string(),
                        detail: format!("system git CLI unavailable or failed: {e}"),
                    });
                }
            };
            if !toplevel.starts_with(ctx.workspace()) {
                return Err(GitError::OutsideWorkspace(
                    toplevel.to_string_lossy().into_owned(),
                ));
            }
            Ok(Backend::Cli { toplevel })
        }
    }
}

fn cli_toplevel(start: &Path) -> Result<PathBuf, GitError> {
    let out = super::cli_backend::run_git(start, &["rev-parse", "--show-toplevel"])?;
    let s = String::from_utf8_lossy(&out).trim().to_string();
    if s.is_empty() {
        return Err(GitError::Cli("git rev-parse --show-toplevel: empty output".into()));
    }
    std::fs::canonicalize(&s).map_err(GitError::Io)
}

fn find_gitdir(start: &Path) -> Option<PathBuf> {
    for ancestor in start.ancestors() {
        let dotgit = ancestor.join(".git");
        if dotgit.is_dir() {
            return Some(dotgit);
        }
        if dotgit.is_file() {
            if let Ok(content) = std::fs::read_to_string(&dotgit) {
                if let Some(rest) = content.trim_start().strip_prefix("gitdir:") {
                    let rel = rest.trim();
                    let abs = if Path::new(rel).is_absolute() {
                        PathBuf::from(rel)
                    } else {
                        ancestor.join(rel)
                    };
                    return Some(abs);
                }
            }
        }
        if ancestor.join("HEAD").is_file() && ancestor.join("objects").is_dir() {
            return Some(ancestor.to_path_buf());
        }
    }
    None
}

fn read_object_format(gitdir: &Path) -> Option<String> {
    // For linked worktrees, `config` lives in the common dir.
    let common = std::fs::read_to_string(gitdir.join("commondir"))
        .ok()
        .map(|s| {
            let p = Path::new(s.trim());
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                gitdir.join(p)
            }
        })
        .unwrap_or_else(|| gitdir.to_path_buf());
    let content = std::fs::read_to_string(common.join("config")).ok()?;
    let mut in_extensions = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_extensions = trimmed.eq_ignore_ascii_case("[extensions]");
            continue;
        }
        if !in_extensions {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("objectformat") {
                return Some(v.trim().to_ascii_lowercase());
            }
        }
    }
    None
}
