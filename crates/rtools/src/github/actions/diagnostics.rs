//! Deterministic CI diagnostics from workflow run logs.
//!
//! No LLM is involved: the analyzer scans job logs line by line with a fixed
//! set of regular expressions, extracts compile / test / lint / runtime /
//! dependency / permissions errors, groups identical problems, collects the
//! file paths mentioned in errors as "suggested investigation files", and
//! builds a short deterministic diagnosis text.
//!
//! The analysis entry points ([`analyze_logs`], [`detect_problems`],
//! [`extract_log_errors`], [`suggest_files`]) are pure functions so they can
//! be unit-tested and reused independently of GitHub.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{
    ActionsDiagnosisJobJson, ActionsDiagnosisJson, ActionsProblemJson, ActionsRunDetailJson,
    ActionsRunJson, GhJob,
};
use super::{is_failure_state, ActionsService};

/// A single raw error line extracted from a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogError {
    /// `compile` | `test` | `lint` | `runtime` | `dependency` | `permissions`.
    pub category: String,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<u64>,
}

/// Grouped problems plus the files they point at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProblemGroup {
    pub problems: Vec<ActionsProblemJson>,
    pub suggested_files: Vec<String>,
}

// ---------------------------------------------------------------------------
// Regexes (compiled once)
// ---------------------------------------------------------------------------

fn re_rust_error() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^error(\[[A-Za-z0-9_]+\])?:\s*(.+?)\s*$").unwrap())
}

fn re_location() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*-->\s+([^\s:]+):(\d+)(?::(\d+))?").unwrap())
}

fn re_rust_test_failed() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^test\s+(\S+)\s+\.\.\.\s+FAILED\s*$").unwrap())
}

fn re_panic() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // Legacy format: `thread 'main' panicked at 'msg', src/main.rs:10:5`.
        // Current Rust (1.73+): `thread 'main' panicked at src/main.rs:10:5:` with
        // the message on the next line.
        Regex::new(
            r"thread\s+'[^']+'\s+panicked at\s+(?:'([^']+)'(?:,\s*([^\s:]+):(\d+):\d+)?|([^\s:]+):(\d+):\d+)",
        )
        .unwrap()
    })
}

fn re_generic_file_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^([A-Za-z0-9_./@-]+\.(?:rs|ts|tsx|js|jsx|py|go|java|kt|rb|cs|c|cc|cpp|h|hpp|swift|php|vue|svelte|mjs|cjs)):(\d+)(?::\d+)?(?::|\s+error|\s+ERROR)\s*(.*)$").unwrap()
    })
}

/// TypeScript style `file(line,col): error TSxxxx: message`.
fn re_ts_paren() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^([A-Za-z0-9_./@-]+\.(?:ts|tsx|js|jsx|mjs|cjs))[(](\d+),(\d+)[)]:\s*(error\s+.*)$",
        )
        .unwrap()
    })
}

fn re_py_traceback_file() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"^\s*File "([^"]+)", line (\d+)"#).unwrap())
}

fn re_go_file() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z0-9_./-]+\.go):(\d+)(?::\d+)?:\s*(.+)$").unwrap())
}

fn re_jest_fail() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:FAIL|×|✕)\s+(.+?\.(?:test|spec)\.[jt]sx?)(?:\s+›\s+(.+))?\s*$").unwrap()
    })
}

fn re_generic_error() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:error|fatal|exception|fail(?:ed)?|panic)\b[:\s]+(.+)$").unwrap()
    })
}

fn re_permission() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(permission denied|403 forbidden|resource not accessible by integration|access denied|unauthorized|bad credentials)").unwrap()
    })
}

fn re_dependency() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(could not resolve|cannot find module|module not found|failed to resolve|no matching package named|version solving failed|unable to locate package|dependency .* not found|missing dependency|npm ERR! 404|E: Unable to locate package)").unwrap()
    })
}

fn re_lint() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(clippy::|eslint|lint error|warning: unused|is never used|deny\(warnings\))",
        )
        .unwrap()
    })
}

fn re_cargo_summary() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^error: could not compile\b").unwrap())
}

// ---------------------------------------------------------------------------
// Extraction
// ---------------------------------------------------------------------------

/// Strip common CI log decorations: timestamps, `##[error]` markers, ANSI
/// escapes and trailing `\r`.
fn clean_line(line: &str) -> String {
    let mut s = line.trim_end_matches('\r').trim().to_string();
    // ANSI escapes.
    if s.contains('\u{1b}') {
        static ANSI_RE: OnceLock<Regex> = OnceLock::new();
        let re = ANSI_RE
            .get_or_init(|| Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("valid ANSI escape regex"));
        s = re.replace_all(&s, "").into_owned();
    }
    // `2024-01-01T00:00:00.0000000Z ` prefix.
    if s.len() > 27 && s.as_bytes().get(4) == Some(&b'-') && s.as_bytes().get(10) == Some(&b'T') {
        if let Some(rest) = s.get(28..) {
            s = rest.trim_start().to_string();
        }
    }
    for marker in ["##[error]", "##[warning]", "[ERROR]", "[Error]"] {
        if let Some(rest) = s.strip_prefix(marker) {
            s = rest.trim_start().to_string();
        }
    }
    s
}

fn basename_or_path(path: &str) -> String {
    let p = path.trim().trim_start_matches("./");
    // Python tracebacks print absolute paths; keep the basename so suggested
    // files are repository-relative and deterministic across runners.
    match p.rsplit_once('/') {
        Some((_, base)) if p.starts_with('/') && !base.is_empty() => base.to_string(),
        _ => p.to_string(),
    }
}

/// Extract raw error entries from one job log.
pub fn extract_log_errors(log: &str) -> Vec<LogError> {
    let lines: Vec<String> = log.lines().map(clean_line).collect();
    let mut out: Vec<LogError> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = &lines[i];
        if line.is_empty() {
            i += 1;
            continue;
        }
        // Rust compiler error: `error[E0425]: ...` or `error: ...` followed
        // (possibly after a blank line) by `--> file:line`.
        if let Some(cap) = re_rust_error().captures(line) {
            let code = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let message = cap.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
            // Skip cargo's summary line; the real error was already captured.
            if message.starts_with("could not compile")
                || message.starts_with("test failed")
                || message.starts_with("aborting due to")
            {
                i += 1;
                continue;
            }
            let mut file = None;
            let mut ln = None;
            let mut j = i + 1;
            while j < lines.len() && j <= i + 4 {
                if let Some(loc) = re_location().captures(&lines[j]) {
                    file = Some(basename_or_path(loc.get(1).unwrap().as_str()));
                    ln = loc.get(2).and_then(|m| m.as_str().parse::<u64>().ok());
                    break;
                }
                if re_rust_error().is_match(&lines[j]) {
                    break;
                }
                j += 1;
            }
            let full = if code.is_empty() {
                format!("error: {message}")
            } else {
                format!("error{code}: {message}")
            };
            let category = if re_dependency().is_match(&message) {
                "dependency"
            } else {
                "compile"
            };
            out.push(LogError {
                category: category.into(),
                message: full,
                file,
                line: ln,
            });
            i += 1;
            continue;
        }
        // Rust test failure: `test foo::bar ... FAILED`.
        if let Some(cap) = re_rust_test_failed().captures(line) {
            let name = cap.get(1).unwrap().as_str();
            out.push(LogError {
                category: "test".into(),
                message: format!("test {name} FAILED"),
                file: None,
                line: None,
            });
            i += 1;
            continue;
        }
        // Panic: `thread 'main' panicked at 'msg', src/main.rs:10:5`.
        if let Some(cap) = re_panic().captures(line) {
            let (msg, file, ln) = if let Some(m) = cap.get(1) {
                (
                    m.as_str().to_string(),
                    cap.get(2).map(|m| basename_or_path(m.as_str())),
                    cap.get(3).and_then(|m| m.as_str().parse::<u64>().ok()),
                )
            } else {
                // Current Rust: the location is in the header and the panic
                // message is on the following line(s).
                let file = cap.get(4).map(|m| basename_or_path(m.as_str()));
                let ln = cap.get(5).and_then(|m| m.as_str().parse::<u64>().ok());
                let mut msg = String::new();
                let mut j = i + 1;
                while j < lines.len() && j <= i + 3 && msg.is_empty() {
                    let t = lines[j].trim();
                    if !t.is_empty()
                        && !re_rust_test_failed().is_match(t)
                        && !re_panic().is_match(t)
                    {
                        msg = t.to_string();
                    }
                    j += 1;
                }
                if msg.is_empty() {
                    msg = "panicked".to_string();
                }
                (msg, file, ln)
            };
            out.push(LogError {
                category: "runtime".into(),
                message: format!("panic: {msg}"),
                file,
                line: ln,
            });
            i += 1;
            continue;
        }
        // Python traceback file line.
        if let Some(cap) = re_py_traceback_file().captures(line) {
            let file = basename_or_path(cap.get(1).unwrap().as_str());
            let ln = cap.get(2).and_then(|m| m.as_str().parse::<u64>().ok());
            // The actual exception is the next non-empty line.
            let mut msg = String::from("python traceback");
            let mut j = i + 1;
            while j < lines.len() && j <= i + 4 {
                if !lines[j].trim().is_empty() && !lines[j].trim_start().starts_with("File \"") {
                    msg = lines[j].trim().to_string();
                    break;
                }
                j += 1;
            }
            out.push(LogError {
                category: "runtime".into(),
                message: msg,
                file: Some(file),
                line: ln,
            });
            i += 1;
            continue;
        }
        // Go compile error: `pkg/file.go:12:5: message`.
        if let Some(cap) = re_go_file().captures(line) {
            let file = basename_or_path(cap.get(1).unwrap().as_str());
            let ln = cap.get(2).and_then(|m| m.as_str().parse::<u64>().ok());
            let msg = cap.get(3).map(|m| m.as_str().trim()).unwrap_or("");
            out.push(LogError {
                category: "compile".into(),
                message: format!(
                    "{}:{}: {msg}",
                    cap.get(1).unwrap().as_str(),
                    cap.get(2).unwrap().as_str()
                ),
                file: Some(file),
                line: ln,
            });
            i += 1;
            continue;
        }
        // Jest / Vitest failure line.
        if let Some(cap) = re_jest_fail().captures(line) {
            let file = basename_or_path(cap.get(1).unwrap().as_str());
            let name = cap.get(2).map(|m| m.as_str().trim().to_string());
            let message = match name {
                Some(n) if !n.is_empty() => format!("FAIL {file} › {n}"),
                _ => format!("FAIL {file}"),
            };
            out.push(LogError {
                category: "test".into(),
                message,
                file: Some(file),
                line: None,
            });
            i += 1;
            continue;
        }
        // TypeScript `file(line,col): error TSxxxx: message`.
        if let Some(cap) = re_ts_paren().captures(line) {
            let file = basename_or_path(cap.get(1).unwrap().as_str());
            let ln = cap.get(2).and_then(|m| m.as_str().parse::<u64>().ok());
            let rest = cap.get(4).map(|m| m.as_str().trim()).unwrap_or("");
            out.push(LogError {
                category: "compile".into(),
                message: format!("{file}:{}: {rest}", cap.get(2).unwrap().as_str()),
                file: Some(file),
                line: ln,
            });
            i += 1;
            continue;
        }
        // Generic `file:line: message` (TypeScript, ESLint, gcc, ...).
        if let Some(cap) = re_generic_file_line().captures(line) {
            let file = basename_or_path(cap.get(1).unwrap().as_str());
            let ln = cap.get(2).and_then(|m| m.as_str().parse::<u64>().ok());
            let rest = cap.get(3).map(|m| m.as_str().trim()).unwrap_or("");
            let lower = rest.to_ascii_lowercase();
            let is_lint = re_lint().is_match(line);
            if is_lint
                || lower.starts_with("error")
                || lower.contains("error ts")
                || lower.starts_with("warning")
            {
                out.push(LogError {
                    category: if is_lint {
                        "lint".into()
                    } else {
                        "compile".into()
                    },
                    message: if rest.is_empty() {
                        format!("{file}:{}", cap.get(2).unwrap().as_str())
                    } else {
                        format!("{file}:{}: {rest}", cap.get(2).unwrap().as_str())
                    },
                    file: Some(file),
                    line: ln,
                });
                i += 1;
                continue;
            }
        }
        // `##[error]Process completed with exit code 1.` is noise.
        if line.contains("Process completed with exit code") {
            i += 1;
            continue;
        }
        // Permission problems (case-insensitive).
        if re_permission().is_match(line) && !line.starts_with("warning") {
            out.push(LogError {
                category: "permissions".into(),
                message: line.trim().to_string(),
                file: None,
                line: None,
            });
            i += 1;
            continue;
        }
        // Dependency problems.
        if re_dependency().is_match(line) {
            out.push(LogError {
                category: "dependency".into(),
                message: line.trim().to_string(),
                file: None,
                line: None,
            });
            i += 1;
            continue;
        }
        // Generic error line (only when clearly an error, not a test summary).
        if let Some(cap) = re_generic_error().captures(line) {
            let msg = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            if !msg.is_empty()
                && !msg.starts_with("could not compile")
                && !msg.to_ascii_lowercase().starts_with("test result")
            {
                let category = if re_lint().is_match(line) {
                    "lint"
                } else if re_cargo_summary().is_match(line) {
                    "compile"
                } else {
                    "runtime"
                };
                out.push(LogError {
                    category: category.into(),
                    message: line.trim().to_string(),
                    file: None,
                    line: None,
                });
            }
        }
        i += 1;
    }
    out
}

fn severity_for(category: &str) -> &'static str {
    match category {
        "compile" | "test" | "runtime" | "dependency" | "permissions" => "error",
        "lint" => "warning",
        _ => "error",
    }
}

fn short_title(category: &str, message: &str) -> String {
    let label = match category {
        "compile" => "Compile error",
        "test" => "Test failure",
        "lint" => "Lint error",
        "runtime" => "Runtime error",
        "dependency" => "Dependency error",
        "permissions" => "Permission error",
        _ => "Error",
    };
    let clean: String = message
        .trim()
        .trim_start_matches("error: ")
        .chars()
        .take(80)
        .collect();
    if clean.is_empty() {
        label.to_string()
    } else {
        format!("{label}: {clean}")
    }
}

/// Group extracted errors (deduplicating by category + message) and collect
/// suggested files in a deterministic order (most frequently referenced
/// first, then alphabetical).
pub fn group_errors(entries: &[(&str, Option<&str>, &LogError)]) -> ProblemGroup {
    // key: (category, message, file, line) → (count, job, step)
    type Key = (String, String, Option<String>, Option<u64>);
    let mut grouped: BTreeMap<Key, (usize, String, Option<String>)> = BTreeMap::new();
    let mut file_counts: BTreeMap<String, usize> = BTreeMap::new();
    for (job, step, e) in entries {
        let key: Key = (
            e.category.clone(),
            e.message.clone(),
            e.file.clone(),
            e.line,
        );
        let entry = grouped
            .entry(key)
            .or_insert_with(|| (0, (*job).to_string(), step.map(str::to_string)));
        entry.0 += 1;
        if let Some(file) = &e.file {
            *file_counts.entry(file.clone()).or_insert(0) += 1;
        }
    }
    let mut problems: Vec<ActionsProblemJson> = Vec::new();
    for ((category, message, file, line), (count, job, step)) in grouped {
        let title = short_title(&category, &message);
        problems.push(ActionsProblemJson {
            severity: severity_for(&category).into(),
            category,
            title,
            message,
            count,
            job,
            step,
            file,
            line,
        });
    }
    // Deterministic ordering: errors before warnings, then category, message.
    problems.sort_by(|a, b| {
        let sev = |s: &str| if s == "error" { 0 } else { 1 };
        sev(&a.severity)
            .cmp(&sev(&b.severity))
            .then(a.category.cmp(&b.category))
            .then(a.message.cmp(&b.message))
            .then(a.job.cmp(&b.job))
            .then(a.line.cmp(&b.line))
    });
    let mut files: Vec<(String, usize)> = file_counts.into_iter().collect();
    files.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let suggested_files = files.into_iter().map(|(f, _)| f).collect();
    ProblemGroup {
        problems,
        suggested_files,
    }
}

/// Extract the files that should be investigated from a set of problems.
pub fn suggest_files(problems: &[ActionsProblemJson]) -> Vec<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for p in problems {
        if let Some(f) = &p.file {
            *counts.entry(f.clone()).or_insert(0) += p.count.max(1);
        }
    }
    let mut files: Vec<(String, usize)> = counts.into_iter().collect();
    files.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    files.into_iter().map(|(f, _)| f).collect()
}

/// Analyze a single job log in isolation.
pub fn analyze_logs(log: &str) -> Vec<ActionsProblemJson> {
    let errors = extract_log_errors(log);
    let refs: Vec<(&str, Option<&str>, &LogError)> =
        errors.iter().map(|e| ("job", None, e)).collect();
    group_errors(&refs).problems
}

/// A job's log text paired with the job's name and failed step (if any).
#[derive(Debug, Clone, Default)]
pub struct JobLogInput {
    pub job: String,
    pub step: Option<String>,
    pub log: String,
}

/// Detect grouped problems across several job logs (deterministic).
pub fn detect_problems(logs: &[JobLogInput]) -> ProblemGroup {
    let mut per_job: Vec<(Vec<LogError>, &JobLogInput)> = Vec::new();
    for input in logs {
        per_job.push((extract_log_errors(&input.log), input));
    }
    let mut refs: Vec<(&str, Option<&str>, &LogError)> = Vec::new();
    for (errors, input) in &per_job {
        for e in errors {
            refs.push((input.job.as_str(), input.step.as_deref(), e));
        }
    }
    group_errors(&refs)
}

/// Build the deterministic diagnosis text from the run and its problems.
pub fn build_diagnosis(
    run: &ActionsRunJson,
    jobs: &[ActionsDiagnosisJobJson],
    problems: &[ActionsProblemJson],
    suggested_files: &[String],
    logs_available: bool,
) -> (String, String) {
    let failed_jobs: Vec<&str> = jobs
        .iter()
        .filter(|j| is_failure_state(&j.state) || !j.failed_steps.is_empty())
        .map(|j| j.name.as_str())
        .collect();
    let mut lines: Vec<String> = Vec::new();
    if problems.is_empty() {
        if is_failure_state(&run.state) {
            if !logs_available {
                lines.push(format!(
                    "Run {} finished with state `{}` but no job logs were available for analysis (logs may be expired, not yet ready, or restricted).",
                    run.id, run.state
                ));
                if failed_jobs.is_empty() {
                    lines.push(
                        "No failed job was reported by GitHub; the run may have been cancelled, timed out before any job started, or failed at workflow setup.".into(),
                    );
                } else {
                    lines.push(format!(
                        "Failed jobs: {}. Open the run in GitHub to inspect the logs.",
                        failed_jobs.join(", ")
                    ));
                }
            } else {
                lines.push(format!(
                    "Run {} finished with state `{}` but no recognizable error lines were found in the logs.",
                    run.id, run.state
                ));
                lines.push(
                    "Inspect the failing step output manually; the error may be in a non-standard format."
                        .into(),
                );
            }
        } else if is_pending_or_neutral(&run.state) {
            lines.push(format!(
                "Run {} is `{}` — no failure to diagnose.",
                run.id, run.state
            ));
        } else {
            lines.push(format!(
                "Run {} is `{}` — no problems detected.",
                run.id, run.state
            ));
        }
    } else {
        let mut by_cat: BTreeMap<&str, usize> = BTreeMap::new();
        for p in problems {
            *by_cat.entry(p.category.as_str()).or_insert(0) += 1;
        }
        let summary_parts: Vec<String> =
            by_cat.iter().map(|(cat, n)| format!("{n} {cat}")).collect();
        lines.push(format!(
            "Run {} (`{}`) failed in {} job(s): {}.",
            run.id,
            run.state,
            failed_jobs.len().max(1),
            if failed_jobs.is_empty() {
                "unknown".to_string()
            } else {
                failed_jobs.join(", ")
            }
        ));
        lines.push(format!(
            "Detected {} grouped problem(s): {}.",
            problems.len(),
            summary_parts.join(", ")
        ));
        // Most likely root cause: the first error-severity problem.
        if let Some(first) = problems.iter().find(|p| p.severity == "error") {
            let where_ = match (&first.file, first.line) {
                (Some(f), Some(l)) => format!(" at {f}:{l}"),
                (Some(f), None) => format!(" in {f}"),
                _ => String::new(),
            };
            lines.push(format!(
                "Most likely root cause: {} in job `{}`{} — {}",
                first.category, first.job, where_, first.message
            ));
        }
        if !suggested_files.is_empty() {
            lines.push(format!(
                "Start by checking: {}.",
                suggested_files
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let failed_only: Vec<&str> = failed_jobs.to_vec();
        if failed_only.len() > 1 {
            lines.push(format!(
                "Failed jobs: {} — compare their logs; the first failing job often causes the rest.",
                failed_only.join(", ")
            ));
        }
    }
    let summary = if problems.is_empty() {
        if is_failure_state(&run.state) {
            format!(
                "run {}: {} (no recognizable errors{})",
                run.id,
                run.state,
                if logs_available {
                    ""
                } else {
                    ", logs unavailable"
                }
            )
        } else {
            format!("run {}: {}", run.id, run.state)
        }
    } else {
        format!(
            "run {}: {} — {} problem(s) in {} job(s)",
            run.id,
            run.state,
            problems.len(),
            failed_jobs.len().max(1)
        )
    };
    (lines.join("\n"), summary)
}

fn is_pending_or_neutral(state: &str) -> bool {
    super::is_pending_state(state)
        || matches!(state, "success" | "skipped" | "neutral" | "cancelled")
}

fn failed_steps(job: &GhJob) -> Vec<String> {
    job.steps
        .iter()
        .filter(|s| {
            s.conclusion
                .as_deref()
                .map(|c| matches!(c, "failure" | "timed_out" | "startup_failure" | "cancelled"))
                .unwrap_or(false)
        })
        .map(|s| s.name.clone())
        .collect()
}

impl ActionsService {
    /// `diagnose <run_id>`: deterministic failure analysis of a run.
    pub async fn diagnose(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<ActionsDiagnosisJson, GitHubError> {
        let detail: ActionsRunDetailJson = self.view_run(repo, run_id).await?;
        let jobs = self.list_jobs(repo, run_id).await?;
        let raw_jobs: Vec<GhJob> = self.job_payloads(repo, run_id).await?;
        let mut diagnosis_jobs: Vec<ActionsDiagnosisJobJson> = Vec::new();
        let mut log_inputs: Vec<JobLogInput> = Vec::new();
        let mut any_logs = false;
        let failing = |state: &str| is_failure_state(state);
        for job in &jobs {
            let raw = raw_jobs.iter().find(|j| j.id == job.id);
            let failed = failed_steps(raw.unwrap_or(&GhJob::default()));
            let step = failed.first().cloned();
            let log_available = if failing(&job.state) || jobs.len() == 1 {
                match self.fetch_job_log_text(repo, job.id).await {
                    Ok(Some(text)) => {
                        any_logs = true;
                        log_inputs.push(JobLogInput {
                            job: job.name.clone(),
                            step: step.clone(),
                            log: text,
                        });
                        true
                    }
                    Ok(None) => false,
                    Err(e) => {
                        // Auth / rate-limit errors are real; others are
                        // treated as "log unavailable" for diagnostics.
                        match &e {
                            GitHubError::Unauthorized { .. } | GitHubError::RateLimited { .. } => {
                                return Err(e)
                            }
                            _ => false,
                        }
                    }
                }
            } else {
                false
            };
            diagnosis_jobs.push(ActionsDiagnosisJobJson {
                id: job.id,
                name: job.name.clone(),
                conclusion: job.conclusion.clone(),
                state: job.state.clone(),
                log_available,
                failed_steps: failed,
            });
        }
        let group = detect_problems(&log_inputs);
        let (diagnosis, summary) = build_diagnosis(
            &detail.run,
            &diagnosis_jobs,
            &group.problems,
            &group.suggested_files,
            any_logs,
        );
        Ok(ActionsDiagnosisJson {
            repository: repo.full_name(),
            run: detail.run,
            jobs: diagnosis_jobs,
            logs_available: any_logs,
            problems: group.problems,
            suggested_files: group.suggested_files,
            diagnosis,
            summary,
        })
    }

    /// Raw job payloads for a run (used by `diagnose` to read failed steps).
    async fn job_payloads(
        &self,
        repo: &GitHubRepository,
        run_id: u64,
    ) -> Result<Vec<GhJob>, GitHubError> {
        let path = self.repo_path(repo, &format!("/actions/runs/{run_id}/jobs"));
        let query = vec![("per_page".to_string(), "100".to_string())];
        self.client
            .get_paginated_objects::<super::types::GhJobsResponse, GhJob>(
                &path,
                &query,
                None,
                |p| p.jobs,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST_LOG: &str = "\
2024-01-01T00:00:00.0000000Z    Compiling demo v0.1.0
2024-01-01T00:00:01.0000000Z error[E0425]: cannot find value `foo` in this scope
2024-01-01T00:00:01.0000000Z  --> src/main.rs:12:5
2024-01-01T00:00:01.0000000Z   |
2024-01-01T00:00:02.0000000Z error: expected `;`, found `}`
2024-01-01T00:00:02.0000000Z  --> src/lib.rs:3:10
2024-01-01T00:00:03.0000000Z error: could not compile `demo` (bin \"demo\") due to 2 previous errors
2024-01-01T00:00:04.0000000Z ##[error]Process completed with exit code 101.
";

    #[test]
    fn extracts_rust_compile_errors_with_locations() {
        let errors = extract_log_errors(RUST_LOG);
        assert_eq!(errors.len(), 2, "{errors:#?}");
        assert_eq!(errors[0].category, "compile");
        assert_eq!(errors[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(errors[0].line, Some(12));
        assert!(errors[0].message.contains("E0425"));
        assert_eq!(errors[1].file.as_deref(), Some("src/lib.rs"));
        assert_eq!(errors[1].line, Some(3));
    }

    #[test]
    fn extracts_rust_test_failures_and_panics() {
        let log = "\
running 3 tests
test tests::ok ... ok
test tests::breaks ... FAILED
test tests::other ... FAILED
thread 'tests::breaks' panicked at 'assertion failed: left == right', src/math.rs:42:9
failures:
test result: FAILED. 1 passed; 2 failed
";
        let errors = extract_log_errors(log);
        let tests: Vec<_> = errors.iter().filter(|e| e.category == "test").collect();
        assert_eq!(tests.len(), 2);
        assert!(tests[0].message.contains("tests::breaks"));
        let panics: Vec<_> = errors.iter().filter(|e| e.category == "runtime").collect();
        assert_eq!(panics.len(), 1);
        assert_eq!(panics[0].file.as_deref(), Some("src/math.rs"));
        assert_eq!(panics[0].line, Some(42));
    }

    #[test]
    fn extracts_typescript_python_go_and_jest_errors() {
        let ts =
            "src/app.ts(10,5): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let ts2 =
            "src/app.ts:10:5 - error TS2322: Type 'string' is not assignable to type 'number'.\n";
        assert!(!extract_log_errors(ts).is_empty(), "parenthesised TS error");
        let e = extract_log_errors(ts2);
        assert_eq!(e[0].category, "compile");
        assert_eq!(e[0].file.as_deref(), Some("src/app.ts"));

        let py = "Traceback (most recent call last):\n  File \"/app/main.py\", line 7, in <module>\n    raise ValueError(\"bad\")\nValueError: bad\n";
        let e = extract_log_errors(py);
        assert_eq!(e[0].category, "runtime");
        assert_eq!(e[0].file.as_deref(), Some("main.py"));
        assert_eq!(e[0].line, Some(7));
        assert!(e[0].message.contains("ValueError"));

        let go = "main.go:15:2: undefined: foo\n";
        let e = extract_log_errors(go);
        assert_eq!(e[0].category, "compile");
        assert_eq!(e[0].file.as_deref(), Some("main.go"));
        assert_eq!(e[0].line, Some(15));

        let jest = "FAIL src/utils.test.ts › adds numbers\n  ● adds numbers\n";
        let e = extract_log_errors(jest);
        assert_eq!(e[0].category, "test");
        assert_eq!(e[0].file.as_deref(), Some("src/utils.test.ts"));
    }

    #[test]
    fn extracts_dependency_and_permission_errors() {
        let log = "\
error: failed to select a version for the requirement `serde = \"^99\"`
npm ERR! 404 Not Found - GET https://registry.npmjs.org/left-pad
fatal: could not read Username for 'https://github.com': terminal prompts disabled
remote: Permission to org/repo.git denied to user.
Error: Resource not accessible by integration
";
        let errors = extract_log_errors(log);
        let deps: Vec<_> = errors
            .iter()
            .filter(|e| e.category == "dependency")
            .collect();
        assert!(!deps.is_empty(), "{errors:#?}");
        let perms: Vec<_> = errors
            .iter()
            .filter(|e| e.category == "permissions")
            .collect();
        assert!(!perms.is_empty(), "{errors:#?}");
    }

    #[test]
    fn groups_duplicates_and_suggests_files() {
        let inputs = vec![
            JobLogInput {
                job: "build".into(),
                step: Some("cargo build".into()),
                log: RUST_LOG.to_string(),
            },
            JobLogInput {
                job: "test".into(),
                step: Some("cargo test".into()),
                log: "error[E0425]: cannot find value `foo` in this scope\n --> src/main.rs:12:5\n"
                    .into(),
            },
        ];
        let group = detect_problems(&inputs);
        let e0425: Vec<_> = group
            .problems
            .iter()
            .filter(|p| p.message.contains("E0425"))
            .collect();
        assert_eq!(e0425.len(), 1);
        assert_eq!(e0425[0].count, 2);
        assert_eq!(e0425[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(e0425[0].line, Some(12));
        assert_eq!(group.suggested_files[0], "src/main.rs");
        assert!(group.suggested_files.contains(&"src/lib.rs".to_string()));
        // Deterministic: same input → same output.
        let again = detect_problems(&inputs);
        assert_eq!(group, again);
    }

    #[test]
    fn clean_log_yields_no_problems() {
        let log = "Compiling demo\nFinished `dev` profile\nrunning 3 tests\ntest result: ok. 3 passed; 0 failed\n";
        assert!(extract_log_errors(log).is_empty());
        let inputs = vec![JobLogInput {
            job: "build".into(),
            step: None,
            log: log.into(),
        }];
        assert!(detect_problems(&inputs).problems.is_empty());
    }

    #[test]
    fn diagnosis_text_for_failed_and_green_runs() {
        let run = ActionsRunJson {
            id: 42,
            run_number: Some(7),
            run_attempt: Some(1),
            workflow_id: Some(1),
            workflow_name: Some("CI".into()),
            workflow_path: None,
            title: "fix".into(),
            event: "push".into(),
            status: "completed".into(),
            conclusion: Some("failure".into()),
            state: "failure".into(),
            head_branch: Some("main".into()),
            head_sha: None,
            actor: None,
            triggering_actor: None,
            pr_number: None,
            started_at: None,
            created_at: None,
            updated_at: None,
            duration_seconds: None,
            url: String::new(),
            next_page: None,
        };
        let jobs = vec![ActionsDiagnosisJobJson {
            id: 1,
            name: "build".into(),
            conclusion: Some("failure".into()),
            state: "failure".into(),
            log_available: true,
            failed_steps: vec!["cargo build".into()],
        }];
        let problems = analyze_logs(RUST_LOG);
        let files = suggest_files(&problems);
        // `analyze_logs` groups a single log without job metadata; re-attribute
        // the problems to the failed job for the diagnosis text.
        let problems: Vec<ActionsProblemJson> = problems
            .into_iter()
            .map(|p| ActionsProblemJson {
                job: "build".into(),
                step: Some("cargo build".into()),
                ..p
            })
            .collect();
        let (text, summary) = build_diagnosis(&run, &jobs, &problems, &files, true);
        assert!(text.contains("failed in 1 job(s): build"), "{text}");
        // `problems` is sorted by message; the root cause is the first error
        // (here `error: expected ...` at src/lib.rs:3).
        assert!(
            text.contains("Most likely root cause: compile in job `build` at src/lib.rs:3"),
            "{text}"
        );
        assert!(
            text.contains("Start by checking: src/lib.rs, src/main.rs"),
            "{text}"
        );
        assert!(summary.contains("2 problem(s)"), "{summary}");

        let mut green = run.clone();
        green.state = "success".into();
        green.conclusion = Some("success".into());
        let (text, summary) = build_diagnosis(&green, &[], &[], &[], true);
        // A green run gets a neutral "nothing to diagnose" line.
        assert!(text.contains("no failure to diagnose"), "{text}");
        assert!(!text.contains("failed in"), "{text}");
        assert_eq!(summary, "run 42: success");
    }
}
