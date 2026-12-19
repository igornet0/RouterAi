//! Job log download with size limits, paging, search and expired-archive
//! handling.
//!
//! GitHub serves the raw log at `GET /repos/{o}/{r}/actions/jobs/{job_id}/logs`
//! as a `302` redirect to a short-lived archive URL (≈1 minute). The shared
//! [`GitHubClient`] follows redirects, so a 2xx response is the log text. An
//! expired or unavailable archive yields `404`/`410` — handled here as
//! `available: false, expired: true` instead of a hard error, so callers can
//! still inspect the job's steps.

use std::io::Write;

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::ActionsJobLogsJson;
use super::ActionsService;

/// Default cap on the log bytes returned to the caller (2 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Options for `job logs`.
#[derive(Debug, Clone)]
pub struct LogOptions {
    /// Maximum bytes of log text to return (`0` = unlimited).
    pub max_bytes: u64,
    /// First line to return (1-based; `0`/`1` = from the start).
    pub line: usize,
    /// Maximum number of lines to return (`0` = all).
    pub lines: usize,
    /// Case-insensitive substring filter (`--grep`).
    pub grep: Option<String>,
    /// Write the returned slice to this file.
    pub output: Option<std::path::PathBuf>,
    /// Include line numbers in text output (not used by the service; kept in
    /// JSON for the CLI).
    pub line_numbers: bool,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            line: 1,
            lines: 0,
            grep: None,
            output: None,
            line_numbers: false,
        }
    }
}

/// A sliced view of a full log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogSlice {
    pub content: String,
    pub total_lines: usize,
    pub line_start: usize,
    pub line_end: usize,
    pub byte_start: usize,
    pub matches: usize,
    pub truncated: bool,
}

/// Split full log text into lines (keeping no trailing newline per line).
fn log_lines(text: &str) -> Vec<&str> {
    text.lines().collect()
}

/// Slice a full log according to [`LogOptions`].
///
/// Order: `--grep` filters lines (case-insensitive), then `--line`/`--lines`
/// select a window (1-based), then `--max-bytes` truncates on a line boundary
/// (or UTF-8 char boundary when a single line is too large).
pub fn slice_log(full: &str, options: &LogOptions) -> LogSlice {
    let lines = log_lines(full);
    let total_lines = lines.len();
    let grep = options
        .grep
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(str::to_lowercase);

    // Collect (1-based line number, line text, byte offset) candidates.
    let mut offset = 0usize;
    let mut indexed: Vec<(usize, &str, usize)> = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let matches = match &grep {
            Some(g) => line.to_lowercase().contains(g.as_str()),
            None => true,
        };
        if matches {
            indexed.push((i + 1, *line, offset));
        }
        offset += line.len() + 1; // + newline
    }
    let matches = indexed.len();

    let start_idx = if options.line > 1 {
        indexed
            .iter()
            .position(|(n, _, _)| *n >= options.line)
            .unwrap_or(indexed.len())
    } else {
        0
    };
    let end_idx = if options.lines > 0 {
        (start_idx + options.lines).min(indexed.len())
    } else {
        indexed.len()
    };
    let window = if start_idx < end_idx {
        &indexed[start_idx..end_idx]
    } else {
        &[]
    };

    let byte_start = window.first().map(|(_, _, b)| *b).unwrap_or(0);

    // Build content, enforcing `max_bytes` on a line/char boundary.
    let mut content = String::new();
    let mut truncated = false;
    let max_bytes = options.max_bytes as usize;
    let mut last_emitted = 0usize;
    for (idx, (_, line, _)) in window.iter().enumerate() {
        let sep = usize::from(idx > 0);
        if max_bytes > 0 && content.len() + sep + line.len() > max_bytes {
            if content.is_empty() {
                // Even the first line is larger than the cap: cut on a char
                // boundary.
                let mut end = max_bytes.min(line.len());
                while end > 0 && !line.is_char_boundary(end) {
                    end -= 1;
                }
                content.push_str(&line[..end]);
            }
            truncated = true;
            break;
        }
        if sep == 1 {
            content.push('\n');
        }
        content.push_str(line);
        last_emitted = idx + 1;
    }
    let line_start = if last_emitted == 0 {
        0
    } else {
        window.first().map(|(n, _, _)| *n).unwrap_or(0)
    };
    let line_end = if last_emitted == 0 {
        0
    } else {
        window[last_emitted - 1].0
    };
    LogSlice {
        content,
        total_lines,
        line_start,
        line_end,
        byte_start,
        matches,
        truncated,
    }
}

impl ActionsService {
    /// Fetch the raw log text for a job.
    ///
    /// Returns `Ok(None)` when GitHub reports the archive as unavailable
    /// (`404`/`410` — expired redirect target or logs not yet ready); other
    /// errors (auth, rate limit, network) are propagated.
    pub async fn fetch_job_log_text(
        &self,
        repo: &GitHubRepository,
        job_id: u64,
    ) -> Result<Option<String>, GitHubError> {
        Self::validate_job_id(job_id)?;
        let path = self.repo_path(repo, &format!("/actions/jobs/{job_id}/logs"));
        match self.client.get_bytes(&path).await {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(GitHubError::NotFound { .. }) => Ok(None),
            Err(GitHubError::Api { status: 410, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `job logs <job_id>`: download, slice and optionally save the log.
    pub async fn job_logs(
        &self,
        repo: &GitHubRepository,
        job_id: u64,
        options: &LogOptions,
    ) -> Result<ActionsJobLogsJson, GitHubError> {
        let job = self.job_payload(repo, job_id).await?;
        let state = super::normalize_run_state(&job.status, job.conclusion.as_deref());
        let full = self.fetch_job_log_text(repo, job_id).await?;
        let Some(full) = full else {
            return Ok(ActionsJobLogsJson {
                repository: repo.full_name(),
                job_id,
                job_name: job.name,
                job_state: state,
                available: false,
                expired: true,
                saved_to: None,
                total_lines: 0,
                line_start: 0,
                line_end: 0,
                byte_start: 0,
                truncated: false,
                max_bytes: options.max_bytes,
                grep: options.grep.clone(),
                matches: 0,
                content: String::new(),
            });
        };
        let sliced = slice_log(&full, options);
        let mut saved_to = None;
        if let Some(path) = &options.output {
            let mut file = std::fs::File::create(path).map_err(|e| GitHubError::Validation {
                status: 0,
                message: format!("cannot write log file {}: {e}", path.display()),
            })?;
            file.write_all(sliced.content.as_bytes())
                .and_then(|_| file.flush())
                .map_err(|e| GitHubError::Validation {
                    status: 0,
                    message: format!("cannot write log file {}: {e}", path.display()),
                })?;
            saved_to = Some(path.display().to_string());
        }
        Ok(ActionsJobLogsJson {
            repository: repo.full_name(),
            job_id,
            job_name: job.name,
            job_state: state,
            available: true,
            expired: false,
            saved_to,
            total_lines: sliced.total_lines,
            line_start: sliced.line_start,
            line_end: sliced.line_end,
            byte_start: sliced.byte_start,
            truncated: sliced.truncated,
            max_bytes: options.max_bytes,
            grep: options.grep.clone(),
            matches: sliced.matches,
            content: sliced.content,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str =
        "line one\nline two ERROR here\nline three\nline four error again\nline five\n";

    #[test]
    fn full_slice_reports_all_lines() {
        let s = slice_log(LOG, &LogOptions::default());
        assert_eq!(s.total_lines, 5);
        assert_eq!(s.line_start, 1);
        assert_eq!(s.line_end, 5);
        assert_eq!(s.matches, 5);
        assert!(!s.truncated);
        assert_eq!(s.content, LOG.trim_end_matches('\n'));
    }

    #[test]
    fn grep_is_case_insensitive_and_reports_matches() {
        let opts = LogOptions {
            grep: Some("error".into()),
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert_eq!(s.matches, 2);
        assert_eq!(s.total_lines, 5);
        assert_eq!(s.line_start, 2);
        assert_eq!(s.line_end, 4);
        assert_eq!(s.content, "line two ERROR here\nline four error again");
    }

    #[test]
    fn paging_with_line_and_lines() {
        let opts = LogOptions {
            line: 2,
            lines: 2,
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert_eq!(s.line_start, 2);
        assert_eq!(s.line_end, 3);
        assert_eq!(s.content, "line two ERROR here\nline three");
        let opts = LogOptions {
            line: 4,
            lines: 10,
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert_eq!(s.line_start, 4);
        assert_eq!(s.line_end, 5);
        let opts = LogOptions {
            line: 99,
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert_eq!(s.content, "");
        assert_eq!(s.line_start, 0);
    }

    #[test]
    fn max_bytes_truncates_on_line_boundary() {
        let opts = LogOptions {
            max_bytes: 14,
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert!(s.truncated);
        // "line one\nline two ERROR here" is 28 bytes, so only the first line
        // fits.
        assert_eq!(s.content, "line one");
        assert_eq!(s.line_end, 1);
        let opts = LogOptions {
            max_bytes: 30,
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert!(s.truncated);
        assert_eq!(s.content, "line one\nline two ERROR here");
        assert_eq!(s.line_end, 2);
    }

    #[test]
    fn huge_first_line_is_cut_on_char_boundary() {
        let full = "ééééé\nnext\n";
        let opts = LogOptions {
            max_bytes: 5,
            ..Default::default()
        };
        let s = slice_log(full, &opts);
        assert!(s.truncated);
        assert_eq!(s.content, "éé"); // 4 bytes, 5 would split the 2-byte char
        assert!(s.content.is_char_boundary(s.content.len()));
    }

    #[test]
    fn unlimited_max_bytes_returns_everything() {
        let opts = LogOptions {
            max_bytes: 0,
            ..Default::default()
        };
        let s = slice_log(LOG, &opts);
        assert!(!s.truncated);
        assert_eq!(s.content.lines().count(), 5);
    }
}
