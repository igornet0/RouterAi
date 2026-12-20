//! System `git` CLI backend used for SHA-256 repositories.
//!
//! All commands are invoked via `git -C <toplevel>` with `stdin` closed and
//! deterministic output settings. No shell is used, so there is no injection
//! surface: arguments are passed as `Vec<&str>` directly to `Command::arg`.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::blame::{GitBlameLine, GitBlameOptions, GitBlameReport};
use super::branch::{GitBranchEntry, GitBranchOptions, GitBranchReport};
use super::commit::{GitCommitOptions, GitCommitReport};
use super::diff::{GitDiffFile, GitDiffOptions, GitDiffReport};
use super::error::GitError;
use super::log::{GitLogCommit, GitLogOptions, GitLogReport};
use super::status::{GitStatusEntry, GitStatusReport};

fn git_cmd(toplevel: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(toplevel);
    cmd.arg("-c").arg("core.quotepath=false");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd.env("GIT_PAGER", "cat");
    cmd.env("PAGER", "cat");
    cmd.stdin(Stdio::null());
    cmd
}

pub(crate) fn run_git(toplevel: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
    let out = git_cmd(toplevel).args(args).output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(GitError::Cli(format!("git {}: {stderr}", args.join(" "))));
    }
    Ok(out.stdout)
}

// ---------------------------------------------------------------------------
// status
// ---------------------------------------------------------------------------

pub(crate) fn status_cli(toplevel: &Path) -> Result<GitStatusReport, GitError> {
    let out = run_git(toplevel, &["status", "--porcelain=v2", "--branch", "-z"])?;
    parse_status_v2_z(&out)
}

fn parse_status_v2_z(bytes: &[u8]) -> Result<GitStatusReport, GitError> {
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut untracked = Vec::new();
    let mut branch: Option<String> = None;
    let mut ahead: Option<usize> = None;
    let mut behind: Option<usize> = None;
    let mut unborn = false;
    let mut skip_next_for_rename = false;

    for chunk in bytes.split(|&b| b == 0) {
        if chunk.is_empty() {
            continue;
        }
        let line = match std::str::from_utf8(chunk) {
            Ok(s) => s,
            Err(_) => continue,
        };
        if skip_next_for_rename {
            skip_next_for_rename = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            if rest.trim() == "(initial)" {
                unborn = true;
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            branch = Some(rest.to_string());
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.ab ") {
            let mut parts = rest.split_whitespace();
            if let Some(p) = parts.next() {
                ahead = p.trim_start_matches('+').parse::<usize>().ok();
            }
            if let Some(p) = parts.next() {
                behind = p.trim_start_matches('-').parse::<usize>().ok();
            }
            continue;
        }
        if line.starts_with("# branch.upstream ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("? ") {
            untracked.push(GitStatusEntry {
                path: rest.to_string(),
                status: "added".to_string(),
            });
            continue;
        }
        if line.starts_with("! ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("1 ") {
            let parts: Vec<&str> = rest.splitn(8, ' ').collect();
            if parts.len() < 8 {
                continue;
            }
            let xy = parts[0].as_bytes();
            if xy.is_empty() {
                continue;
            }
            let path = parts[7].to_string();
            if xy[0] != b'.' {
                staged.push(GitStatusEntry {
                    path: path.clone(),
                    status: map_status_letter(xy[0]),
                });
            }
            if xy.len() >= 2 && xy[1] != b'.' {
                unstaged.push(GitStatusEntry {
                    path,
                    status: map_status_letter(xy[1]),
                });
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("2 ") {
            let parts: Vec<&str> = rest.splitn(9, ' ').collect();
            if parts.len() < 9 {
                skip_next_for_rename = true;
                continue;
            }
            let xy = parts[0].as_bytes();
            if xy.is_empty() {
                skip_next_for_rename = true;
                continue;
            }
            let path = parts[8].to_string();
            if xy[0] != b'.' {
                staged.push(GitStatusEntry {
                    path: path.clone(),
                    status: map_status_letter(xy[0]),
                });
            }
            if xy.len() >= 2 && xy[1] != b'.' {
                unstaged.push(GitStatusEntry {
                    path,
                    status: map_status_letter(xy[1]),
                });
            }
            skip_next_for_rename = true;
            continue;
        }
        // `u` (unmerged) — ignored by design (matches libgit2 path).
    }

    if unborn {
        branch = None;
    }
    let clean = staged.is_empty() && unstaged.is_empty() && untracked.is_empty();
    Ok(GitStatusReport {
        branch,
        ahead,
        behind,
        clean,
        staged,
        unstaged,
        untracked,
    })
}

fn map_status_letter(b: u8) -> String {
    match b {
        b'M' => "modified",
        b'A' => "added",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "renamed",
        _ => "modified",
    }
    .to_string()
}

// ---------------------------------------------------------------------------
// diff
// ---------------------------------------------------------------------------

pub(crate) fn diff_cli(
    toplevel: &Path,
    options: &GitDiffOptions,
) -> Result<GitDiffReport, GitError> {
    let patch = diff_patch(toplevel, options)?;
    let files = diff_files(toplevel, options)?;
    let truncated = patch.len() as u64 > options.max_bytes;
    let mut patch = patch;
    if truncated {
        patch.truncate(options.max_bytes as usize);
    }
    Ok(GitDiffReport {
        patch,
        truncated,
        files,
    })
}

fn diff_mode_args(options: &GitDiffOptions) -> Vec<&str> {
    let mut v: Vec<&str> = Vec::new();
    if let (Some(b), Some(h)) = (options.base.as_deref(), options.head.as_deref()) {
        v.push(b);
        v.push(h);
    } else if let Some(b) = options.base.as_deref() {
        v.push(b);
    } else if options.staged {
        v.push("--cached");
    }
    if let Some(f) = options.file.as_deref() {
        v.push("--");
        v.push(f);
    }
    v
}

fn diff_patch(toplevel: &Path, options: &GitDiffOptions) -> Result<String, GitError> {
    let mut args: Vec<&str> = vec!["diff", "--no-color"];
    args.extend(diff_mode_args(options));
    let out = run_git(toplevel, &args)?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn diff_files(toplevel: &Path, options: &GitDiffOptions) -> Result<Vec<GitDiffFile>, GitError> {
    let mut ns_args: Vec<&str> = vec!["diff", "--name-status", "-z"];
    ns_args.extend(diff_mode_args(options));
    let ns = run_git(toplevel, &ns_args)?;
    let entries = parse_name_status_z(&ns);

    let mut num_args: Vec<&str> = vec!["diff", "--numstat", "-z"];
    num_args.extend(diff_mode_args(options));
    let num = run_git(toplevel, &num_args)?;
    let counts = parse_numstat_z(&num);

    let mut files = Vec::with_capacity(entries.len());
    for (status, path) in entries {
        let (add, del) = counts.get(&path).copied().unwrap_or((0, 0));
        files.push(GitDiffFile {
            path,
            additions: add,
            deletions: del,
            status,
        });
    }
    Ok(files)
}

fn parse_name_status_z(bytes: &[u8]) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let chunks: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();
    let mut i = 0;
    while i < chunks.len() {
        let c = chunks[i];
        if c.is_empty() {
            i += 1;
            continue;
        }
        let status = String::from_utf8_lossy(c).to_string();
        let first = status.chars().next().unwrap_or('?');
        if first == 'R' || first == 'C' {
            if i + 2 < chunks.len() {
                let new_path = String::from_utf8_lossy(chunks[i + 2]).to_string();
                result.push((first.to_string(), new_path));
                i += 3;
                continue;
            }
        } else if i + 1 < chunks.len() {
            let path = String::from_utf8_lossy(chunks[i + 1]).to_string();
            result.push((first.to_string(), path));
            i += 2;
            continue;
        }
        i += 1;
    }
    result
}

fn parse_numstat_z(bytes: &[u8]) -> HashMap<String, (u32, u32)> {
    let mut map = HashMap::new();
    let chunks: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();
    let mut i = 0;
    while i < chunks.len() {
        let chunk = chunks[i];
        if chunk.is_empty() {
            i += 1;
            continue;
        }
        let text = String::from_utf8_lossy(chunk);
        let mut parts = text.splitn(3, '\t');
        let add_s = parts.next().unwrap_or("0");
        let del_s = parts.next().unwrap_or("0");
        let rest = parts.next().unwrap_or("");
        let add = add_s.parse::<u32>().unwrap_or(0);
        let del = del_s.parse::<u32>().unwrap_or(0);
        if rest.is_empty() && i + 2 < chunks.len() {
            let new_path = String::from_utf8_lossy(chunks[i + 2]).to_string();
            map.insert(new_path, (add, del));
            i += 3;
        } else {
            map.insert(rest.to_string(), (add, del));
            i += 1;
        }
    }
    map
}

// ---------------------------------------------------------------------------
// log
// ---------------------------------------------------------------------------

const LOG_FORMAT: &str = "--format=%H%x00%an%x00%ae%x00%at%x00%P%x00%B%x00%x00%x00";

pub(crate) fn log_cli(toplevel: &Path, options: &GitLogOptions) -> Result<GitLogReport, GitError> {
    let mut args: Vec<String> = vec!["log".into(), "--no-color".into(), LOG_FORMAT.into()];
    let can_bound_early = options.limit > 0
        && options.since.is_none()
        && options.until.is_none()
        && options.author.is_none()
        && options.message_pattern.is_none();
    if can_bound_early {
        args.push(format!("-n{}", options.limit));
    }
    if let Some(a) = &options.author {
        args.push(format!("--author={a}"));
    }
    if let Some(p) = &options.message_pattern {
        // Validate before handing the pattern to git so invalid regexes fail
        // with the same error as the libgit2 backend instead of a git CLI
        // diagnostic. An empty pattern is ignored, matching `log_libgit2`.
        if !p.is_empty() {
            if let Err(e) = regex::Regex::new(p) {
                return Err(GitError::Regex(e));
            }
            args.push("--extended-regexp".into());
            args.push(format!("--grep={p}"));
        }
    }
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = match run_git(toplevel, &refs) {
        Ok(o) => o,
        Err(GitError::Cli(msg))
            if msg.contains("does not have any commits")
                || msg.contains("bad default revision")
                || msg.contains("unknown revision") =>
        {
            return Ok(GitLogReport {
                commits: Vec::new(),
                count: 0,
            });
        }
        Err(e) => return Err(e),
    };

    let mut commits = Vec::new();
    for chunk in split_on_triple_null(&out) {
        let chunk = trim_leading_newlines(chunk);
        if chunk.is_empty() {
            continue;
        }
        let fields: Vec<&[u8]> = chunk.split(|&b| b == 0).collect();
        if fields.len() < 6 {
            continue;
        }
        let hash = String::from_utf8_lossy(fields[0]).to_string();
        let author = String::from_utf8_lossy(fields[1]).to_string();
        let email = String::from_utf8_lossy(fields[2]).to_string();
        let ts = String::from_utf8_lossy(fields[3])
            .trim()
            .parse::<i64>()
            .unwrap_or(0);
        let parents_str = String::from_utf8_lossy(fields[4]).to_string();
        let message = String::from_utf8_lossy(fields[5]).to_string();
        if let Some(s) = options.since {
            if ts < s {
                continue;
            }
        }
        if let Some(u) = options.until {
            if ts > u {
                continue;
            }
        }
        let parents: Vec<String> = parents_str.split_whitespace().map(String::from).collect();
        commits.push(GitLogCommit {
            hash,
            author,
            email,
            timestamp: ts,
            message,
            parents,
        });
    }
    if options.limit > 0 && commits.len() as u64 > options.limit {
        commits.truncate(options.limit as usize);
    }
    let count = commits.len() as u64;
    Ok(GitLogReport { commits, count })
}

fn split_on_triple_null(data: &[u8]) -> Vec<&[u8]> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i + 2 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 0 {
            result.push(&data[start..i]);
            i += 3;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < data.len() {
        result.push(&data[start..]);
    }
    result
}

fn trim_leading_newlines(mut data: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = data.split_first() {
        if b == b'\n' || b == b'\r' {
            data = rest;
        } else {
            break;
        }
    }
    data
}

// ---------------------------------------------------------------------------
// blame
// ---------------------------------------------------------------------------

pub(crate) fn blame_cli(
    ctx: &ToolContext,
    toplevel: &Path,
    options: &GitBlameOptions,
) -> Result<GitBlameReport, GitError> {
    if let (Some(s), Some(e)) = (options.start_line, options.end_line) {
        if s > e {
            return Ok(GitBlameReport { lines: Vec::new() });
        }
    }
    let abs = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    let rel = abs
        .strip_prefix(toplevel)
        .map_err(|_| GitError::InvalidArgument("file outside repository".into()))?
        .to_string_lossy()
        .replace('\\', "/");
    let mut args: Vec<String> = vec!["blame".into(), "--porcelain".into()];
    match (options.start_line, options.end_line) {
        (Some(s), Some(e)) => args.push(format!("-L{s},{e}")),
        (Some(s), None) => args.push(format!("-L{s},")),
        (None, Some(e)) => args.push(format!("-L,{e}")),
        (None, None) => {}
    }
    args.push("--".into());
    args.push(rel);
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let out = run_git(toplevel, &refs)?;
    Ok(parse_blame_porcelain(&out))
}

fn parse_blame_porcelain(bytes: &[u8]) -> GitBlameReport {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = Vec::new();
    let mut current_hash = String::new();
    let mut current_author = String::new();
    let mut current_email = String::new();
    let mut current_ts = 0i64;
    let mut last_final = 0u64;
    for line in text.lines() {
        if let Some(content) = line.strip_prefix('\t') {
            lines.push(GitBlameLine {
                line: last_final,
                content: content.to_string(),
                hash: current_hash.clone(),
                author: current_author.clone(),
                email: current_email.clone(),
                timestamp: current_ts,
            });
            continue;
        }
        if let Some(rest) = line.strip_prefix("author ") {
            current_author = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("author-mail ") {
            current_email = rest
                .trim_start_matches('<')
                .trim_end_matches('>')
                .to_string();
        } else if let Some(rest) = line.strip_prefix("author-time ") {
            current_ts = rest.trim().parse().unwrap_or(0);
        } else {
            let parts: Vec<&str> = line.splitn(4, ' ').collect();
            if parts.len() >= 3
                && parts[0].len() >= 7
                && parts[0].chars().all(|c| c.is_ascii_hexdigit())
            {
                current_hash = parts[0].to_string();
                last_final = parts[2].parse().unwrap_or(0);
            }
        }
    }
    GitBlameReport { lines }
}

// ---------------------------------------------------------------------------
// branch
// ---------------------------------------------------------------------------

pub(crate) fn branch_cli(
    toplevel: &Path,
    options: &GitBranchOptions,
) -> Result<GitBranchReport, GitError> {
    let current = run_git(toplevel, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let filter = options.name.as_deref().filter(|s| !s.is_empty());
    let mut branches = Vec::new();

    for (prefix, is_remote) in [("refs/heads/", false), ("refs/remotes/", true)] {
        let fmt = "--format=%(refname:short)%00%(upstream:short)%00%(upstream:track)";
        let out = run_git(toplevel, &["for-each-ref", fmt, prefix])?;
        for line in String::from_utf8_lossy(&out).lines() {
            let parts: Vec<&str> = line.split('\0').collect();
            if parts.is_empty() {
                continue;
            }
            let name = parts[0].to_string();
            if name.is_empty() || name.ends_with("/HEAD") {
                continue;
            }
            if let Some(f) = filter {
                if name != f {
                    continue;
                }
            }
            let track = parts.get(2).copied().unwrap_or("");
            let (ahead, behind) = if is_remote {
                (None, None)
            } else {
                parse_track(track)
            };
            branches.push(GitBranchEntry {
                current: Some(&name) == current.as_ref(),
                name,
                ahead,
                behind,
                is_remote,
            });
        }
    }
    Ok(GitBranchReport { current, branches })
}

fn parse_track(s: &str) -> (Option<usize>, Option<usize>) {
    let mut ahead = None;
    let mut behind = None;
    if let Some(rest) = s.strip_prefix('[') {
        let rest = rest.trim_end_matches(']');
        for part in rest.split(',') {
            let part = part.trim();
            if let Some(n) = part.strip_prefix("ahead ") {
                ahead = n.trim().parse::<usize>().ok();
            } else if let Some(n) = part.strip_prefix("behind ") {
                behind = n.trim().parse::<usize>().ok();
            }
        }
    }
    (ahead, behind)
}

// ---------------------------------------------------------------------------
// commit
// ---------------------------------------------------------------------------

pub(crate) fn commit_cli(
    ctx: &ToolContext,
    toplevel: &Path,
    options: &GitCommitOptions,
) -> Result<GitCommitReport, GitError> {
    let trimmed = options.message.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidArgument("message is required".into()));
    }

    if !options.files.is_empty() {
        let staged = staged_paths(toplevel)?;
        for file in &options.files {
            let abs = WorkspaceSecurity::resolve_existing(ctx, file)?;
            let rel = abs
                .strip_prefix(toplevel)
                .map_err(|_| GitError::InvalidArgument(format!("file outside repository: {file}")))?
                .to_string_lossy()
                .replace('\\', "/");
            if !staged.iter().any(|p| p == &rel) {
                return Err(GitError::InvalidArgument(format!(
                    "file not staged: {file}"
                )));
            }
        }
    }

    let files_committed: Vec<String> = if options.files.is_empty() {
        staged_paths(toplevel)?
    } else {
        options.files.clone()
    };

    let ident = run_git(toplevel, &["var", "GIT_AUTHOR_IDENT"]).map_err(|e| {
        GitError::InvalidArgument(format!("git user.name/user.email not configured: {e}"))
    })?;
    let timestamp = parse_ident_ts(&String::from_utf8_lossy(&ident));

    if options.dry_run {
        return Ok(GitCommitReport {
            hash: None,
            message: trimmed.to_string(),
            files_committed,
            timestamp,
            dry_run: true,
        });
    }

    let mut args: Vec<String> = vec![
        "commit".into(),
        "-m".into(),
        trimmed.to_string(),
        "--allow-empty".into(),
    ];
    if !options.files.is_empty() {
        args.push("--".into());
        for f in &options.files {
            args.push(f.clone());
        }
    }
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    run_git(toplevel, &refs)?;

    let hash_out = run_git(toplevel, &["rev-parse", "HEAD"])?;
    let hash = String::from_utf8_lossy(&hash_out).trim().to_string();

    Ok(GitCommitReport {
        hash: Some(hash),
        message: trimmed.to_string(),
        files_committed,
        timestamp,
        dry_run: false,
    })
}

fn staged_paths(toplevel: &Path) -> Result<Vec<String>, GitError> {
    let out = run_git(toplevel, &["diff", "--cached", "--name-only", "-z"])?;
    Ok(out
        .split(|&b| b == 0)
        .filter(|c| !c.is_empty())
        .map(|c| String::from_utf8_lossy(c).to_string())
        .collect())
}

fn parse_ident_ts(s: &str) -> i64 {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 4 {
        if let Ok(ts) = parts[parts.len() - 2].parse::<i64>() {
            return ts;
        }
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
