//! Local CI engine for `rtools git ci`.
//!
//! * [`config`] — `.github/ci.toml` parsing and validation (built-in stages,
//!   `[ci]`/`[ci.environment]`/`[stages.<name>]`).
//! * [`engine`] — planning, parallel stage scheduler, per-stage logs, run
//!   history (`.rtools/ci/runs/`) and reports.
//! * [`trust`] — trust checks for `.github/ci.toml` coming from an untrusted
//!   branch (merge of a branch that brings its own config, modified or
//!   untracked config, detached HEAD): commands are not executed without
//!   explicit consent (`--yes`, `--trust`, or an interactive confirmation).
//!
//! Everything is local: no GitHub API, no auto-commit, no push.

pub mod config;
pub mod engine;
pub mod trust;

pub use config::{
    is_safe_stage_name, BuiltinStage, CiConfig, CiEnvironment, CiSettings, StageConfig,
    BUILTIN_STAGES, CI_HISTORY_DIR, CI_TRUST_DIR, CUSTOM_STAGE, DEFAULT_STAGE_TIMEOUT_SECONDS,
    DEFAULT_TARGET_DIR, GITHUB_CI_CONFIG_PATH, MAX_COMMAND_LEN, SUPPORTED_CI_FORMAT_VERSION,
    UNKNOWN_FIELD_WARNING_PREFIX,
};
pub use engine::{
    branch_config_blob, build_plan, compute_levels, config_fingerprint, config_matches_head,
    current_head, default_jobs, history, is_safe_run_id, list_report, load_config, load_run,
    new_run_id, parse_stage_selectors, plan_report, run_ci, run_dir, runs_dir, stage_log_rel_path,
    validate_selection, working_head, CiHistoryReport, CiInitReport, CiListReport, CiPlanReport,
    CiRunReport, HistoryEntry, LoadedCiConfig, PlanStage, RunOptions, RunSummary, StageReport,
    MAX_OUTPUT_BYTES, MAX_TEXT_TAIL_BYTES, RUN_ERROR, RUN_FAILED, RUN_PASSED, STAGE_BLOCKED,
    STAGE_ERROR, STAGE_FAILED, STAGE_PASSED, STAGE_PENDING, STAGE_SKIPPED, TARGET_DIR_ENV,
};
pub use trust::{
    check_trust, ensure_execution_allowed, has_grant, record_grant, remove_grant, TrustCheck,
    TrustGrant, TrustState,
};

use crate::github::format::sanitize_terminal_text;

/// Sanitize terminal text for the CI renderers: keeps newlines and tabs,
/// drops ANSI escape sequences and replaces other control characters.
pub fn sanitize_ci_text(s: &str) -> String {
    sanitize_terminal_text(s)
}

/// Truncate `s` to at most `max` chars (appending `...` when cut).
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// Format a millisecond duration as a compact human string.
fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.2}s", ms as f64 / 1000.0)
    } else {
        let secs = ms / 1000;
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

/// Render `rtools git ci list` as human-readable text.
pub fn list_text(report: &CiListReport, trust: Option<&TrustCheck>) -> String {
    let trust = trust.or(report.trust.as_ref());
    let mut out = String::new();
    out.push_str(&format!(
        "CI stages ({}, {}):\n",
        report.config_path,
        if report.config_present {
            "from configuration"
        } else {
            "built-in defaults"
        }
    ));
    for st in &report.stages {
        let marker = if st.enabled { "on " } else { "off" };
        let state = if st.enabled { "enabled" } else { "disabled" };
        let mut line = format!(
            "  [{marker}] {:<10} {:<8} {}",
            sanitize_ci_text(&st.name),
            state,
            sanitize_ci_text(&st.command)
        );
        if !st.depends_on.is_empty() {
            line.push_str(&format!(
                "  (after: {})",
                st.depends_on
                    .iter()
                    .map(|d| sanitize_ci_text(d))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if st.custom {
            line.push_str("  (custom)");
        }
        out.push_str(&line);
        out.push('\n');
    }
    out.push_str(&format!(
        "fail_fast = {}, offline = {}\n",
        report.fail_fast, report.offline
    ));
    if let Some(t) = trust {
        out.push_str(&format!(
            "trust: {} ({})\n",
            t.state.as_str(),
            sanitize_ci_text(&t.reason)
        ));
    }
    for e in &report.config_errors {
        out.push_str(&format!("error: {}\n", sanitize_ci_text(e)));
    }
    for w in &report.warnings {
        out.push_str(&format!("warning: {}\n", sanitize_ci_text(w)));
    }
    out
}

/// Render `rtools git ci plan` as human-readable text.
pub fn plan_text(report: &CiPlanReport, trust: Option<&TrustCheck>) -> String {
    let mut out = String::new();
    out.push_str(&format!("CI plan ({})", report.config_path));
    if let Some(branch) = &report.branch {
        out.push_str(&format!(" on {}", sanitize_ci_text(branch)));
    }
    if let Some(commit) = &report.commit {
        let short: String = commit.chars().take(12).collect();
        out.push_str(&format!(" @ {short}"));
    }
    out.push('\n');
    out.push_str(&format!(
        "config: {}; fail_fast = {}, offline = {}, jobs = {}\n",
        if report.config_present {
            if report.config_valid {
                "valid"
            } else {
                "invalid"
            }
        } else {
            "not present (built-in defaults)"
        },
        report.fail_fast,
        report.offline,
        report.jobs
    ));
    if let Some(t) = trust {
        out.push_str(&format!(
            "trust: {} ({})\n",
            t.state.as_str(),
            sanitize_ci_text(&t.reason)
        ));
    }
    if !report.order.is_empty() {
        out.push_str(&format!(
            "order: {}\n",
            report
                .order
                .iter()
                .map(|s| sanitize_ci_text(s))
                .collect::<Vec<_>>()
                .join(" -> ")
        ));
    }
    if !report.levels.is_empty() {
        out.push_str("parallel levels:\n");
        for (i, level) in report.levels.iter().enumerate() {
            out.push_str(&format!(
                "  {}. {}\n",
                i + 1,
                level
                    .iter()
                    .map(|s| sanitize_ci_text(s))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    out.push_str("stages:\n");
    for st in &report.stages {
        let status = match st.state.as_str() {
            "run" => "run",
            "disabled" => "disabled",
            "blocked-by-disabled-dependency" => "blocked",
            _ => "not selected",
        };
        let mut line = format!(
            "  {:<10} {:<12} {}",
            sanitize_ci_text(&st.name),
            status,
            sanitize_ci_text(&st.command)
        );
        if let Some(reason) = &st.reason {
            line.push_str(&format!("  ({})", sanitize_ci_text(reason)));
        }
        out.push_str(&line);
        out.push('\n');
    }
    for e in &report.config_errors {
        out.push_str(&format!("error: {}\n", sanitize_ci_text(e)));
    }
    for w in &report.warnings {
        out.push_str(&format!("warning: {}\n", sanitize_ci_text(w)));
    }
    for w in &report.warnings_plan {
        out.push_str(&format!("warning: {}\n", sanitize_ci_text(w)));
    }
    out
}

/// Render `rtools git ci run` (or `rtools git ci`) as human-readable text.
pub fn run_text(report: &CiRunReport, verbose: bool) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "CI run {} — {} (exit {}) in {}\n",
        report.run_id,
        report.status,
        report.exit_code,
        format_duration(report.duration_ms)
    ));
    if let Some(label) = &report.label {
        out.push_str(&format!("label: {}\n", sanitize_ci_text(label)));
    }
    for st in &report.stages {
        let mut line = format!(
            "  {:<10} {:<8} {:>8}",
            sanitize_ci_text(&st.name),
            st.status,
            format_duration(st.duration_ms)
        );
        if let Some(code) = st.exit_code {
            line.push_str(&format!("  exit {code}"));
        }
        if let Some(reason) = &st.skipped_reason {
            line.push_str(&format!("  ({})", sanitize_ci_text(reason)));
        }
        out.push_str(&line);
        out.push('\n');
        if st.status == STAGE_FAILED || st.status == STAGE_ERROR {
            for e in &st.errors {
                out.push_str(&format!("    error: {}\n", sanitize_ci_text(e)));
            }
            if verbose {
                let tail = &st.stderr;
                let trimmed = tail.trim_end();
                if !trimmed.is_empty() {
                    out.push_str("    --- stderr ---\n");
                    for l in trimmed.lines() {
                        out.push_str(&format!("    {}\n", sanitize_ci_text(l)));
                    }
                }
                let tail = &st.stdout;
                let trimmed = tail.trim_end();
                if !trimmed.is_empty() {
                    out.push_str("    --- stdout ---\n");
                    for l in trimmed.lines() {
                        out.push_str(&format!("    {}\n", sanitize_ci_text(l)));
                    }
                }
            }
        }
        if verbose {
            if let Some(log) = &st.log_path {
                out.push_str(&format!("    log: {}\n", sanitize_ci_text(log)));
            }
        }
    }
    out.push_str(&format!(
        "summary: {} total, {} passed, {} failed, {} skipped, {} blocked, {} error, {} pending\n",
        report.summary.total,
        report.summary.passed,
        report.summary.failed,
        report.summary.skipped,
        report.summary.blocked,
        report.summary.error,
        report.summary.pending
    ));
    if let Some(dir) = &report.run_dir {
        out.push_str(&format!("history: {}\n", sanitize_ci_text(dir)));
    }
    for w in &report.warnings {
        out.push_str(&format!("warning: {}\n", sanitize_ci_text(w)));
    }
    out
}

/// Render `rtools git ci report <RUN_ID>` as human-readable text.
pub fn report_text(report: &CiRunReport, verbose: bool) -> String {
    let mut out = run_text(report, verbose);
    if verbose {
        for st in &report.stages {
            if st.stdout.is_empty() && st.stderr.is_empty() {
                continue;
            }
            if st.status == STAGE_PASSED {
                out.push_str(&format!("--- {} output ---\n", sanitize_ci_text(&st.name)));
                if !st.stdout.trim().is_empty() {
                    out.push_str(&format!("stdout:\n{}\n", sanitize_ci_text(&st.stdout)));
                }
                if !st.stderr.trim().is_empty() {
                    out.push_str(&format!("stderr:\n{}\n", sanitize_ci_text(&st.stderr)));
                }
            }
        }
    }
    out
}

/// Render `rtools git ci history` as human-readable text.
pub fn history_text(report: &CiHistoryReport) -> String {
    let mut out = String::new();
    if report.runs.is_empty() {
        out.push_str(&format!(
            "No CI runs recorded yet ({}).\n",
            sanitize_ci_text(&report.runs_dir)
        ));
    } else {
        out.push_str(&format!(
            "CI history ({} runs, newest first):\n",
            report.runs.len()
        ));
        for r in &report.runs {
            let mut line = format!(
                "  {}  {:<6}  {:>8}  {:>6}  passed {} failed {} skipped {} blocked {}",
                sanitize_ci_text(&r.run_id),
                r.status,
                format_duration(r.duration_ms),
                r.exit_code,
                r.summary.passed,
                r.summary.failed,
                r.summary.skipped,
                r.summary.blocked
            );
            if let Some(branch) = &r.branch {
                line.push_str(&format!("  [{}]", sanitize_ci_text(branch)));
            }
            if let Some(label) = &r.label {
                line.push_str(&format!("  {}", sanitize_ci_text(label)));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    for w in &report.warnings {
        out.push_str(&format!("warning: {}\n", sanitize_ci_text(w)));
    }
    out
}

/// Render `rtools git ci init` as human-readable text.
pub fn init_text(report: &CiInitReport) -> String {
    let mut out = String::new();
    if report.written {
        out.push_str(&format!("Wrote {}\n", sanitize_ci_text(&report.path)));
    } else {
        out.push_str(&format!(
            "{} already exists (left unchanged)\n",
            sanitize_ci_text(&report.path)
        ));
    }
    if report.valid {
        out.push_str("configuration is valid\n");
    }
    for e in &report.errors {
        out.push_str(&format!("error: {}\n", sanitize_ci_text(e)));
    }
    for w in &report.warnings {
        out.push_str(&format!("warning: {}\n", sanitize_ci_text(w)));
    }
    let _ = truncate_chars(&report.content, 0);
    out
}
