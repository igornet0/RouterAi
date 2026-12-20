//! Local CI engine — stage execution, dependency graph, parallel scheduling,
//! fail-fast, per-stage logs and run history.
//!
//! Everything is local: the engine spawns the stage commands in the
//! repository work tree (no GitHub API, no network unless a stage command
//! itself uses it; `--offline`/`[ci.environment].offline` sets
//! `CARGO_NET_OFFLINE=true`). Nothing is committed or pushed.
//!
//! * Each stage gets its own status, log (`<run dir>/<stage>.log`) and
//!   report entry (duration, exit code, stdout/stderr tails, errors).
//! * Dependencies (`depends_on`, e.g. `clippy` after `check`) are honoured:
//!   a stage starts only after all its dependencies finished; a failed or
//!   skipped dependency makes the stage `blocked` (never executed).
//! * Independent stages run in parallel up to `--jobs` (default: number of
//!   CPUs, capped at 8).
//! * `fail_fast` stops scheduling new stages after the first failure; the
//!   remaining stages are marked `skipped` (reason `fail-fast`).
//! * Cargo caching: `CARGO_TARGET_DIR` is set to the repository `target/`
//!   when it exists, otherwise `.rtools/ci/target` (unless the caller set
//!   `CARGO_TARGET_DIR`), so the existing Cargo cache and target directory
//!   are reused and `target/` never pollutes a repository that ignores it.
//! * History: every run is stored in `.rtools/ci/runs/<run_id>/run.json`
//!   with per-stage logs; `history` lists runs, `report <RUN_ID>` shows one.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::branch::manifest::load_manifest;
use crate::git::branch::RepoHandle;
use crate::git::cli_backend::run_git;
use crate::git::error::GitError;
use crate::github::format::sanitize_terminal_text;

use super::config::{
    CiConfig, StageConfig, CI_HISTORY_DIR, DEFAULT_STAGE_TIMEOUT_SECONDS, GITHUB_CI_CONFIG_PATH,
    MAX_COMMAND_LEN,
};

/// Run status values.
pub const RUN_PASSED: &str = "passed";
pub const RUN_FAILED: &str = "failed";
pub const RUN_ERROR: &str = "error";

/// Stage status values.
pub const STAGE_PASSED: &str = "passed";
pub const STAGE_FAILED: &str = "failed";
pub const STAGE_SKIPPED: &str = "skipped";
pub const STAGE_BLOCKED: &str = "blocked";
pub const STAGE_ERROR: &str = "error";
/// Stage not executed (plan / dry-run).
pub const STAGE_PENDING: &str = "pending";

/// Maximum bytes of captured stdout/stderr kept per stage in the report.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;

/// Maximum bytes of captured stdout/stderr shown inline in text output.
pub const MAX_TEXT_TAIL_BYTES: usize = 4096;

/// Environment variable used to disable the forced Cargo target directory
/// (e.g. when the caller wants Cargo's default `target/`).
pub const TARGET_DIR_ENV: &str = "CARGO_TARGET_DIR";

/// Resolve the number of worker threads for the scheduler.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 8)
}

/// Options that control one CI run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunOptions {
    /// Only these stages (and their dependencies); `None`/empty — every
    /// enabled stage of the configuration.
    pub stages: Option<Vec<String>>,
    /// Stop scheduling new stages after the first failure.
    pub fail_fast: Option<bool>,
    /// Force offline mode (Cargo: `CARGO_NET_OFFLINE=true`).
    pub offline: Option<bool>,
    /// Maximum number of stages running concurrently.
    pub jobs: usize,
    /// Compute the plan only — execute nothing, write no history.
    pub dry_run: bool,
    /// Verbose diagnostics (streamed stage progress, full output tails).
    pub verbose: bool,
    /// Optional label stored with the run (e.g. `merge dev->main`).
    pub label: Option<String>,
    /// Branch recorded in the run history (`None` — current branch).
    pub branch: Option<String>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            stages: None,
            fail_fast: None,
            offline: None,
            jobs: default_jobs(),
            dry_run: false,
            verbose: false,
            label: None,
            branch: None,
        }
    }
}

/// One stage entry of the plan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStage {
    pub name: String,
    pub title: String,
    pub command: String,
    pub enabled: bool,
    pub depends_on: Vec<String>,
    pub custom: bool,
    /// Selected for this run (explicitly, as a dependency, or because it is
    /// enabled and the run covers every stage).
    pub selected: bool,
    /// `run` | `disabled` | `not-selected` | `blocked-by-disabled-dependency`
    pub state: String,
    pub reason: Option<String>,
}

/// The read-only plan of a CI run (`rtools git ci plan`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiPlanReport {
    pub repository: String,
    pub config_path: String,
    pub config_present: bool,
    pub config_valid: bool,
    pub config_errors: Vec<String>,
    pub warnings: Vec<String>,
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub stages: Vec<PlanStage>,
    /// Stage names that would be executed, in configuration order.
    pub order: Vec<String>,
    /// Stages running in parallel groups (levels of the dependency DAG).
    pub levels: Vec<Vec<String>>,
    pub jobs: usize,
    pub fail_fast: bool,
    pub offline: bool,
    pub dry_run: bool,
    pub warnings_plan: Vec<String>,
}

/// Outcome of one stage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageReport {
    pub name: String,
    pub title: String,
    pub command: String,
    /// `passed` | `failed` | `skipped` | `blocked` | `error` | `pending`
    pub status: String,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub log_path: Option<String>,
    pub errors: Vec<String>,
    pub skipped_reason: Option<String>,
    pub depends_on: Vec<String>,
    /// True when the stage was killed after exceeding the configured
    /// per-stage timeout (BUG-08). Omitted from JSON when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
}

impl StageReport {
    fn pending(stage: &StageConfig) -> Self {
        Self {
            name: stage.name.clone(),
            title: stage.title(),
            command: stage.command.clone(),
            status: STAGE_PENDING.to_string(),
            exit_code: None,
            duration_ms: 0,
            started_at: None,
            finished_at: None,
            stdout: String::new(),
            stderr: String::new(),
            stdout_bytes: 0,
            stderr_bytes: 0,
            stdout_truncated: false,
            stderr_truncated: false,
            log_path: None,
            errors: Vec::new(),
            skipped_reason: None,
            depends_on: stage.depends_on.clone(),
            timed_out: false,
        }
    }

    fn skipped(stage: &StageConfig, status: &str, reason: &str) -> Self {
        let mut r = Self::pending(stage);
        r.status = status.to_string();
        r.skipped_reason = Some(reason.to_string());
        r
    }
}

/// A complete CI run (also the `report <RUN_ID>` output).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiRunReport {
    pub run_id: String,
    /// `passed` | `failed` | `error`
    pub status: String,
    pub exit_code: i32,
    pub started_at: String,
    pub finished_at: String,
    pub duration_ms: u64,
    pub repository: String,
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub config_path: String,
    pub config_present: bool,
    pub fail_fast: bool,
    pub offline: bool,
    pub jobs: usize,
    pub verbose: bool,
    pub label: Option<String>,
    /// Stage names selected for this run (configuration order).
    pub selected: Vec<String>,
    pub stages: Vec<StageReport>,
    pub warnings: Vec<String>,
    /// Directory with the run history (`<repo>/.rtools/ci/runs/<run_id>`).
    pub run_dir: Option<String>,
    pub summary: RunSummary,
}

/// Counts per stage status.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunSummary {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub blocked: usize,
    pub error: usize,
    pub pending: usize,
}

impl RunSummary {
    fn from_stages(stages: &[StageReport]) -> Self {
        let mut s = Self::default();
        for st in stages {
            s.total += 1;
            match st.status.as_str() {
                STAGE_PASSED => s.passed += 1,
                STAGE_FAILED => s.failed += 1,
                STAGE_SKIPPED => s.skipped += 1,
                STAGE_BLOCKED => s.blocked += 1,
                STAGE_ERROR => s.error += 1,
                _ => s.pending += 1,
            }
        }
        s
    }
}

/// One entry of `rtools git ci history`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub run_id: String,
    pub status: String,
    pub exit_code: i32,
    pub started_at: String,
    pub duration_ms: u64,
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub label: Option<String>,
    pub summary: RunSummary,
}

/// Output of `rtools git ci history`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiHistoryReport {
    pub repository: String,
    pub runs_dir: String,
    pub runs: Vec<HistoryEntry>,
    pub limit: usize,
    pub warnings: Vec<String>,
}

/// Output of `rtools git ci list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiListReport {
    pub repository: String,
    pub config_path: String,
    pub config_present: bool,
    pub config_valid: bool,
    pub config_errors: Vec<String>,
    pub warnings: Vec<String>,
    pub fail_fast: bool,
    pub offline: bool,
    pub stages: Vec<PlanStage>,
    /// Trust state of `.github/ci.toml` (read-only, never executes anything).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust: Option<super::trust::TrustCheck>,
}

/// Output of `rtools git ci init`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiInitReport {
    pub path: String,
    pub written: bool,
    pub content: String,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl StageConfig {
    /// Human title of the stage (`Format`, `Check`, ..., or the stage name
    /// for custom stages).
    pub fn title(&self) -> String {
        super::config::BUILTIN_STAGES
            .iter()
            .find(|b| b.name == self.name)
            .map(|b| b.title.to_string())
            .unwrap_or_else(|| self.name.clone())
    }
}

/// The loaded `.github/ci.toml` of a repository.
#[derive(Debug, Clone)]
pub struct LoadedCiConfig {
    pub config: CiConfig,
    /// `None` when `.github/ci.toml` does not exist (built-in defaults).
    pub raw_text: Option<String>,
    pub present: bool,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Load `.github/ci.toml` from the working tree of the repository.
pub fn load_config(repo: &RepoHandle) -> LoadedCiConfig {
    let path = repo.toplevel.join(GITHUB_CI_CONFIG_PATH);
    let raw = match std::fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return LoadedCiConfig {
                config: CiConfig::builtin(),
                raw_text: None,
                present: true,
                valid: false,
                errors: vec![format!("cannot read {GITHUB_CI_CONFIG_PATH}: {e}")],
                warnings: Vec::new(),
            }
        }
    };
    let Some(text) = raw else {
        return LoadedCiConfig {
            config: CiConfig::builtin(),
            raw_text: None,
            present: false,
            valid: true,
            errors: Vec::new(),
            warnings: Vec::new(),
        };
    };
    match CiConfig::parse_with_warnings(&text) {
        Ok((cfg, warnings)) => LoadedCiConfig {
            config: cfg,
            raw_text: Some(text),
            present: true,
            valid: true,
            errors: Vec::new(),
            warnings,
        },
        Err(e) => LoadedCiConfig {
            config: CiConfig::builtin(),
            raw_text: Some(text),
            present: true,
            valid: false,
            errors: vec![e.to_string()],
            warnings: Vec::new(),
        },
    }
}

/// Resolve the branch and commit the working tree is on.
pub fn current_head(repo: &RepoHandle) -> (Option<String>, Option<String>) {
    match &repo.backend {
        Backend::Libgit2(r) => {
            let branch = r
                .head()
                .ok()
                .filter(|h| h.is_branch())
                .and_then(|h| h.shorthand().ok().map(|s| s.to_string()));
            let commit = r
                .head()
                .ok()
                .and_then(|h| h.peel_to_commit().ok())
                .map(|c| c.id().to_string());
            (branch, commit)
        }
        Backend::Cli { toplevel } => {
            let branch = run_git(toplevel, &["symbolic-ref", "--short", "HEAD"])
                .ok()
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                .filter(|s| !s.is_empty());
            let commit = run_git(toplevel, &["rev-parse", "--verify", "HEAD"])
                .ok()
                .map(|b| String::from_utf8_lossy(&b).trim().to_string())
                .filter(|s| !s.is_empty());
            (branch, commit)
        }
    }
}

/// Expand `--stage` selectors: comma-separated names, repeated flags.
pub fn parse_stage_selectors(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        for part in item.split(',') {
            let p = part.trim();
            if !p.is_empty() && !out.iter().any(|s| s == p) {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// Validate the requested stage names against the configuration.
pub fn validate_selection(config: &CiConfig, requested: &[String]) -> Result<(), GitError> {
    for name in requested {
        if config.stage(name).is_none() {
            return Err(GitError::InvalidArgument(format!(
                "unknown CI stage {name:?}; available stages: {}",
                config.stage_names().join(", ")
            )));
        }
    }
    Ok(())
}

/// Result of [`build_plan`]: the per-stage plan, the runnable stages in
/// dependency order and the parallel execution levels.
#[derive(Debug, Clone)]
pub struct CiExecutionPlan {
    pub stages: Vec<PlanStage>,
    pub order: Vec<String>,
    pub levels: Vec<Vec<String>>,
}

/// Select the stages of a run and compute the execution plan.
///
/// * `requested` empty → every enabled stage (plus disabled stages reported
///   as `disabled`); dependencies of a selected stage are added even when
///   they are disabled → the dependent stage becomes
///   `blocked-by-disabled-dependency`.
/// * `requested` non-empty → those stages plus their transitive dependencies;
///   other stages are `not-selected`.
pub fn build_plan(
    config: &CiConfig,
    requested: &[String],
    jobs: usize,
) -> Result<CiExecutionPlan, GitError> {
    validate_selection(config, requested)?;
    let all = requested.is_empty();
    let mut selected: BTreeSet<String> = BTreeSet::new();
    if all {
        for st in &config.stages {
            if st.enabled {
                selected.insert(st.name.clone());
            }
        }
    } else {
        for name in config.dependency_closure(requested)? {
            selected.insert(name);
        }
    }

    let mut plan_stages = Vec::new();
    for st in &config.stages {
        let (state, reason) = if !selected.contains(&st.name) {
            if all && !st.enabled {
                (
                    "disabled".to_string(),
                    Some("disabled in configuration".to_string()),
                )
            } else {
                (
                    "not-selected".to_string(),
                    Some("not selected for this run".to_string()),
                )
            }
        } else if !st.enabled && !all {
            // Explicitly requested (directly or as a dependency) but disabled.
            (
                "disabled".to_string(),
                Some("disabled in configuration".to_string()),
            )
        } else if !st.enabled {
            (
                "disabled".to_string(),
                Some("disabled in configuration".to_string()),
            )
        } else {
            ("run".to_string(), None)
        };
        plan_stages.push(PlanStage {
            name: st.name.clone(),
            title: st.title(),
            command: st.command.clone(),
            enabled: st.enabled,
            depends_on: st.depends_on.clone(),
            custom: st.custom,
            selected: selected.contains(&st.name),
            state,
            reason,
        });
    }

    // A selected stage whose dependency is disabled cannot run: mark it
    // blocked (transitively).
    let mut changed = true;
    while changed {
        changed = false;
        // Snapshot the states first so the loop can mutate `plan_stages`.
        let states: BTreeMap<String, String> = plan_stages
            .iter()
            .map(|p| (p.name.clone(), p.state.clone()))
            .collect();
        for p in &mut plan_stages {
            if p.state != "run" {
                continue;
            }
            for dep in &p.depends_on {
                let dep_state = states
                    .get(dep)
                    .map(|s| s.as_str())
                    .unwrap_or("not-selected")
                    .to_string();
                if dep_state != "run" {
                    p.state = "blocked-by-disabled-dependency".to_string();
                    p.reason = Some(format!("dependency {dep} is {dep_state}"));
                    changed = true;
                    break;
                }
            }
        }
    }

    let runnable: Vec<String> = plan_stages
        .iter()
        .filter(|p| p.state == "run")
        .map(|p| p.name.clone())
        .collect();
    let levels = compute_levels(config, &runnable)?;
    let _ = jobs;
    Ok(CiExecutionPlan {
        stages: plan_stages,
        order: runnable,
        levels,
    })
}

/// Group the runnable stages into dependency levels (stages in the same
/// level are independent and can run in parallel).
pub fn compute_levels(
    config: &CiConfig,
    runnable: &[String],
) -> Result<Vec<Vec<String>>, GitError> {
    let mut level_of: BTreeMap<String, usize> = BTreeMap::new();
    fn level(
        name: &str,
        config: &CiConfig,
        runnable: &[String],
        level_of: &mut BTreeMap<String, usize>,
        visiting: &mut BTreeSet<String>,
    ) -> Result<usize, GitError> {
        if let Some(l) = level_of.get(name) {
            return Ok(*l);
        }
        if !visiting.insert(name.to_string()) {
            return Err(GitError::InvalidArgument(format!(
                "dependency cycle involving stage {name}"
            )));
        }
        let stage = config
            .stage(name)
            .ok_or_else(|| GitError::InvalidArgument(format!("unknown CI stage {name:?}")))?;
        let mut l = 0;
        for dep in &stage.depends_on {
            if runnable.iter().any(|r| r == dep) {
                l = l.max(level(dep, config, runnable, level_of, visiting)? + 1);
            }
        }
        visiting.remove(name);
        level_of.insert(name.to_string(), l);
        Ok(l)
    }
    let mut levels: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    let mut visiting = BTreeSet::new();
    for name in runnable {
        let l = level(name, config, runnable, &mut level_of, &mut visiting)?;
        levels.entry(l).or_default().push(name.clone());
    }
    // Keep configuration order inside each level.
    let mut out = Vec::new();
    for (_, mut names) in levels {
        names.sort_by_key(|n| {
            config
                .stages
                .iter()
                .position(|s| &s.name == n)
                .unwrap_or(usize::MAX)
        });
        out.push(names);
    }
    Ok(out)
}

/// Build the `rtools git ci list` report.
pub fn list_report(repo: &RepoHandle, loaded: &LoadedCiConfig) -> CiListReport {
    let stages = loaded
        .config
        .stages
        .iter()
        .map(|st| {
            let (state, reason) = if st.enabled {
                ("run".to_string(), None)
            } else {
                (
                    "disabled".to_string(),
                    Some("disabled in configuration".to_string()),
                )
            };
            PlanStage {
                name: st.name.clone(),
                title: st.title(),
                command: st.command.clone(),
                enabled: st.enabled,
                depends_on: st.depends_on.clone(),
                custom: st.custom,
                selected: st.enabled,
                state,
                reason,
            }
        })
        .collect();
    CiListReport {
        repository: repo.toplevel.to_string_lossy().into_owned(),
        config_path: GITHUB_CI_CONFIG_PATH.to_string(),
        config_present: loaded.present,
        config_valid: loaded.valid,
        config_errors: loaded.errors.clone(),
        warnings: loaded.warnings.clone(),
        fail_fast: loaded.config.settings.fail_fast,
        offline: loaded.config.environment.offline,
        stages,
        trust: Some(super::trust::check_trust(repo, loaded)),
    }
}

/// Build the read-only `rtools git ci plan` report.
pub fn plan_report(
    repo: &RepoHandle,
    loaded: &LoadedCiConfig,
    requested: &[String],
    options: &RunOptions,
) -> Result<CiPlanReport, GitError> {
    let CiExecutionPlan {
        stages: plan_stages,
        order,
        levels,
    } = build_plan(&loaded.config, requested, options.jobs)?;
    let (branch, commit) = current_head(repo);
    let fail_fast = options
        .fail_fast
        .unwrap_or(loaded.config.settings.fail_fast);
    let offline = options.offline.unwrap_or(loaded.config.environment.offline);
    let mut warnings_plan = Vec::new();
    for p in &plan_stages {
        if p.state == "blocked-by-disabled-dependency" {
            warnings_plan.push(format!(
                "stage {} will not run: {}",
                p.name,
                p.reason.as_deref().unwrap_or("dependency is not runnable")
            ));
        }
    }
    Ok(CiPlanReport {
        repository: repo.toplevel.to_string_lossy().into_owned(),
        config_path: GITHUB_CI_CONFIG_PATH.to_string(),
        config_present: loaded.present,
        config_valid: loaded.valid,
        config_errors: loaded.errors.clone(),
        warnings: loaded.warnings.clone(),
        branch,
        commit,
        stages: plan_stages,
        order,
        levels,
        jobs: options.jobs.max(1),
        fail_fast,
        offline,
        dry_run: options.dry_run,
        warnings_plan,
    })
}

/// Generate a unique run id: `YYYYMMDD-HHMMSS-<6 hex>`.
pub fn new_run_id() -> String {
    let now = Utc::now();
    let nanos = now.timestamp_subsec_nanos() as u64;
    let pid = std::process::id() as u64;
    let mut x = nanos ^ (pid << 16) ^ (now.timestamp() as u64);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^= x >> 33;
    format!("{}-{:06x}", now.format("%Y%m%d-%H%M%S"), x & 0xffffff)
}

/// Validate a run id used as a path component (`report <RUN_ID>`).
pub fn is_safe_run_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !id.starts_with('.')
}

/// Directory of the run history.
pub fn runs_dir(repo: &RepoHandle) -> PathBuf {
    repo.toplevel.join(CI_HISTORY_DIR)
}

/// Directory of one run.
pub fn run_dir(repo: &RepoHandle, run_id: &str) -> PathBuf {
    runs_dir(repo).join(run_id)
}

/// Log file path for a stage of a run (relative to the repository root).
pub fn stage_log_rel_path(run_id: &str, stage: &str) -> String {
    format!("{CI_HISTORY_DIR}/{run_id}/{stage}.log")
}

/// Execute the selected stages. Writes the run history under
/// `.rtools/ci/runs/<run_id>/` (unless `dry_run`).
pub fn run_ci(
    repo: &RepoHandle,
    loaded: &LoadedCiConfig,
    options: &RunOptions,
) -> Result<CiRunReport, GitError> {
    let requested = options.stages.clone().unwrap_or_default();
    if !loaded.valid {
        return Err(GitError::InvalidArgument(format!(
            "invalid {GITHUB_CI_CONFIG_PATH}: {}",
            loaded.errors.join("; ")
        )));
    }
    let CiExecutionPlan {
        stages: plan_stages,
        order,
        ..
    } = build_plan(&loaded.config, &requested, options.jobs)?;
    let fail_fast = options
        .fail_fast
        .unwrap_or(loaded.config.settings.fail_fast);
    let offline = options.offline.unwrap_or(loaded.config.environment.offline);
    let stage_timeout = Duration::from_secs(if loaded.config.settings.stage_timeout_seconds == 0 {
        DEFAULT_STAGE_TIMEOUT_SECONDS
    } else {
        loaded.config.settings.stage_timeout_seconds
    });
    let (branch, commit) = current_head(repo);
    let branch = options.branch.clone().or(branch);
    let run_id = new_run_id();
    let started_wall = Utc::now();
    let started_at = started_wall.to_rfc3339_opts(SecondsFormat::Millis, true);
    let run_start = Instant::now();

    // Dry-run: nothing is executed and no history is written.
    if options.dry_run {
        let mut stages = Vec::new();
        for p in &plan_stages {
            let stage = loaded.config.stage(&p.name).expect("plan stage exists");
            let r = match p.state.as_str() {
                "run" => StageReport::pending(stage),
                "disabled" => {
                    StageReport::skipped(stage, STAGE_SKIPPED, "disabled in configuration")
                }
                "not-selected" => {
                    StageReport::skipped(stage, STAGE_SKIPPED, "not selected for this run")
                }
                "blocked-by-disabled-dependency" => StageReport::skipped(
                    stage,
                    STAGE_BLOCKED,
                    p.reason.as_deref().unwrap_or("dependency is not runnable"),
                ),
                _ => StageReport::skipped(stage, STAGE_SKIPPED, "not runnable"),
            };
            stages.push(r);
        }
        let finished_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let summary = RunSummary::from_stages(&stages);
        let mut warnings = loaded.warnings.clone();
        if !loaded.present {
            warnings.push(format!(
                "{GITHUB_CI_CONFIG_PATH} not found: using built-in default stages"
            ));
        }
        return Ok(CiRunReport {
            run_id,
            status: RUN_PASSED.to_string(),
            exit_code: 0,
            started_at,
            finished_at,
            duration_ms: run_start.elapsed().as_millis() as u64,
            repository: repo.toplevel.to_string_lossy().into_owned(),
            branch,
            commit,
            config_path: GITHUB_CI_CONFIG_PATH.to_string(),
            config_present: loaded.present,
            fail_fast,
            offline,
            jobs: options.jobs.max(1),
            verbose: options.verbose,
            label: options.label.clone(),
            selected: order,
            stages,
            warnings,
            run_dir: None,
            summary,
        });
    }

    let run_dir_path = run_dir(repo, &run_id);
    let _ = std::fs::create_dir_all(&run_dir_path);

    // Build the initial stage list in configuration order: runnable stages
    // start `pending`; the rest get their final non-run status right away.
    let mut initial: Vec<StageReport> = Vec::new();
    for p in &plan_stages {
        let stage = loaded.config.stage(&p.name).expect("plan stage exists");
        let rep = match p.state.as_str() {
            "run" => StageReport::pending(stage),
            "disabled" => {
                let mut r = StageReport::skipped(stage, STAGE_SKIPPED, "disabled in configuration");
                r.status = STAGE_SKIPPED.to_string();
                r.skipped_reason = Some("disabled in configuration".to_string());
                r
            }
            "not-selected" => {
                let mut r = StageReport::skipped(stage, STAGE_SKIPPED, "not selected for this run");
                r.status = STAGE_SKIPPED.to_string();
                r.skipped_reason = Some("not selected for this run".to_string());
                r
            }
            "blocked-by-disabled-dependency" => {
                let mut r = StageReport::skipped(
                    stage,
                    STAGE_BLOCKED,
                    &format!(
                        "dependency {} is not runnable",
                        p.reason.as_deref().unwrap_or("disabled")
                    ),
                );
                r.status = STAGE_BLOCKED.to_string();
                r.skipped_reason = Some(
                    p.reason
                        .clone()
                        .unwrap_or_else(|| "dependency is not runnable".to_string()),
                );
                r
            }
            _ => StageReport::skipped(stage, STAGE_SKIPPED, "not runnable"),
        };
        initial.push(rep);
    }

    let runnable: Vec<String> = order.clone();
    let jobs = options.jobs.max(1);

    // Context shared with worker threads.
    let env = StageEnvironment {
        toplevel: repo.toplevel.clone(),
        run_dir: run_dir_path.clone(),
        run_id: run_id.clone(),
        offline,
        verbose: options.verbose,
        stage_timeout,
    };

    let stage_map: BTreeMap<String, StageConfig> = loaded
        .config
        .stages
        .iter()
        .map(|s| (s.name.clone(), s.clone()))
        .collect();

    // Scheduler: ready runnable stages run in parallel up to `jobs` workers;
    // a stage starts only when all its dependencies finished successfully.
    // `fail_fast` stops scheduling new stages after the first failure; the
    // remaining stages are marked `skipped` (fail-fast) and stages depending
    // on a failed one are `blocked`.
    let mut statuses: Vec<StageReport> = initial;
    let mut running: BTreeSet<String> = BTreeSet::new();
    let mut done: BTreeSet<String> = BTreeSet::new();
    let mut stopped = false;
    for p in &plan_stages {
        if p.state != "run" {
            done.insert(p.name.clone());
        }
    }
    let (tx, rx) = std::sync::mpsc::channel::<(String, StageReport)>();
    let mut handles: Vec<std::thread::JoinHandle<()>> = Vec::new();

    fn status_of(statuses: &[StageReport], name: &str) -> Option<String> {
        statuses
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.status.clone())
    }

    loop {
        // 1. Schedule ready stages.
        if !stopped {
            for name in &runnable {
                if running.contains(name) || done.contains(name) {
                    continue;
                }
                if running.len() >= jobs {
                    break;
                }
                let stage = &stage_map[name];
                if !stage.depends_on.iter().all(|d| done.contains(d)) {
                    continue;
                }
                let dep_failed: Option<String> = stage.depends_on.iter().find_map(|d| {
                    status_of(&statuses, d)
                        .filter(|s| {
                            matches!(
                                s.as_str(),
                                STAGE_FAILED | STAGE_ERROR | STAGE_SKIPPED | STAGE_BLOCKED
                            )
                        })
                        .map(|_| d.clone())
                });
                if let Some(dep) = dep_failed {
                    if let Some(r) = statuses.iter_mut().find(|r| &r.name == name) {
                        *r = StageReport::skipped(
                            stage,
                            STAGE_BLOCKED,
                            &format!("dependency {dep} did not pass"),
                        );
                    }
                    done.insert(name.clone());
                    continue;
                }
                let stage = stage.clone();
                let env = env.clone();
                let tx = tx.clone();
                running.insert(name.clone());
                let handle = std::thread::spawn(move || {
                    let result = execute_stage(&env, &stage);
                    let _ = tx.send((stage.name.clone(), result));
                });
                handles.push(handle);
            }
        }

        // 2. Nothing running and nothing left to schedule → done.
        if running.is_empty() {
            let schedulable_left = !stopped
                && runnable
                    .iter()
                    .any(|n| !done.contains(n) && !running.contains(n));
            if !schedulable_left {
                break;
            }
            continue;
        }

        // 3. Wait for a worker to finish (blocking receive).
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((name, result)) => {
                running.remove(&name);
                done.insert(name.clone());
                if matches!(result.status.as_str(), STAGE_FAILED | STAGE_ERROR) && fail_fast {
                    stopped = true;
                }
                if let Some(slot) = statuses.iter_mut().find(|r| r.name == name) {
                    *slot = result;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    for h in handles {
        let _ = h.join();
    }

    // Any runnable stage that never ran: fail-fast → skipped; a dependency
    // that did not pass → blocked; otherwise skipped.
    for name in &runnable {
        let Some(idx) = statuses.iter().position(|r| &r.name == name) else {
            continue;
        };
        if statuses[idx].status != STAGE_PENDING {
            continue;
        }
        let stage = &stage_map[name];
        let dep_failed = stage.depends_on.iter().find_map(|d| {
            status_of(&statuses, d)
                .filter(|s| {
                    matches!(
                        s.as_str(),
                        STAGE_FAILED | STAGE_ERROR | STAGE_SKIPPED | STAGE_BLOCKED
                    )
                })
                .map(|_| d.clone())
        });
        statuses[idx] = if let Some(dep) = dep_failed {
            StageReport::skipped(
                stage,
                STAGE_BLOCKED,
                &format!("dependency {dep} did not pass"),
            )
        } else if stopped {
            StageReport::skipped(stage, STAGE_SKIPPED, "fail-fast: a previous stage failed")
        } else {
            StageReport::skipped(stage, STAGE_SKIPPED, "not executed")
        };
    }

    let finished_wall = Utc::now();
    let finished_at = finished_wall.to_rfc3339_opts(SecondsFormat::Millis, true);
    let duration_ms = run_start.elapsed().as_millis() as u64;
    let stages = statuses;
    let summary = RunSummary::from_stages(&stages);

    let mut status = RUN_PASSED;
    if summary.failed > 0 || summary.error > 0 {
        status = RUN_FAILED;
    }
    let exit_code = if status == RUN_PASSED { 0 } else { 1 };

    let mut warnings = loaded.warnings.clone();
    if !loaded.present {
        warnings.push(format!(
            "{GITHUB_CI_CONFIG_PATH} not found: using built-in default stages"
        ));
    }
    if fail_fast {
        warnings.push("fail-fast enabled".to_string());
    }

    let run_dir_str = run_dir_path.to_string_lossy().into_owned();
    let report = CiRunReport {
        run_id: run_id.clone(),
        status: status.to_string(),
        exit_code,
        started_at,
        finished_at,
        duration_ms,
        repository: repo.toplevel.to_string_lossy().into_owned(),
        branch,
        commit,
        config_path: GITHUB_CI_CONFIG_PATH.to_string(),
        config_present: loaded.present,
        fail_fast,
        offline,
        jobs,
        verbose: options.verbose,
        label: options.label.clone(),
        selected: order,
        stages,
        warnings,
        run_dir: Some(run_dir_str),
        summary,
    };

    // Persist the run history (atomic write of run.json; stage logs were
    // written by the workers).
    persist_run(&run_dir_path, &report)?;
    Ok(report)
}

/// Shared environment for stage workers.
#[derive(Clone)]
struct StageEnvironment {
    toplevel: PathBuf,
    run_dir: PathBuf,
    run_id: String,
    offline: bool,
    verbose: bool,
    /// Per-stage wall-clock timeout (BUG-08).
    stage_timeout: Duration,
}

/// Execute one stage: spawn the platform shell (`sh -c` on Unix,
/// `cmd.exe /C` on Windows, COMPAT-02) with `<command>` in the repository
/// root, capture stdout/stderr, enforce a timeout, write the log file.
fn execute_stage(env: &StageEnvironment, stage: &StageConfig) -> StageReport {
    let started_wall = Utc::now();
    let started_at = started_wall.to_rfc3339_opts(SecondsFormat::Millis, true);
    let start = Instant::now();
    let mut report = StageReport::pending(stage);
    report.started_at = Some(started_at);
    report.log_path = Some(stage_log_rel_path(&env.run_id, &stage.name));

    if stage.command.len() > MAX_COMMAND_LEN || stage.command.contains('\0') {
        report.status = STAGE_ERROR.to_string();
        report.errors.push("invalid stage command".to_string());
        report.duration_ms = start.elapsed().as_millis() as u64;
        report.finished_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
        let _ = write_stage_log(env, &report);
        return report;
    }

    // The built-in `security` stage runs `cargo audit`; when cargo-audit is
    // not installed the stage is skipped instead of failing the run.
    if stage.name == "security"
        && stage.command.trim() == "cargo audit"
        && !tool_in_path("cargo-audit")
    {
        report.status = STAGE_SKIPPED.to_string();
        report.skipped_reason = Some("cargo-audit is not installed".to_string());
        report.duration_ms = start.elapsed().as_millis() as u64;
        report.finished_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
        let _ = write_stage_log(env, &report);
        if env.verbose {
            eprintln!("[ci] {} skipped (cargo-audit is not installed)", stage.name);
        }
        return report;
    }

    // BUG-08 / SEC-09: run the stage through the shared command runner so it
    // gets its own process group, a wall-clock timeout (the whole process tree
    // is killed on expiry) and secret-stripped environment. `RTOOLS_CI*`,
    // Cargo target/offline variables are passed as extra env.
    let mut extra_env: BTreeMap<String, String> = BTreeMap::new();
    extra_env.insert("RTOOLS_CI".to_string(), "1".to_string());
    extra_env.insert("RTOOLS_CI_STAGE".to_string(), stage.name.clone());
    extra_env.insert("RTOOLS_CI_RUN_ID".to_string(), env.run_id.clone());
    // Cargo: reuse the existing target directory and cache.
    let existing_target = env.toplevel.join("target");
    let default_target = env.toplevel.join(".rtools").join("ci").join("target");
    let target_dir = if existing_target.is_dir() {
        existing_target
    } else {
        default_target
    };
    if std::env::var_os(TARGET_DIR_ENV).is_none() {
        extra_env.insert(
            TARGET_DIR_ENV.to_string(),
            target_dir.to_string_lossy().into_owned(),
        );
    }
    if env.offline {
        extra_env.insert("CARGO_NET_OFFLINE".to_string(), "true".to_string());
    }

    if env.verbose {
        eprintln!(
            "[ci] {} running: {}",
            stage.name,
            sanitize_terminal_text(&stage.command)
        );
    }

    let argv = crate::execution::command::shell_argv(&stage.command);
    let result = match crate::execution::command::run_command_unrestricted(
        &env.toplevel,
        &env.toplevel,
        &argv,
        env.stage_timeout,
        &extra_env,
    ) {
        Ok(r) => r,
        Err(e) => {
            report.status = STAGE_ERROR.to_string();
            report.errors.push(format!("stage process failed: {e}"));
            report.duration_ms = start.elapsed().as_millis() as u64;
            report.finished_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
            let _ = write_stage_log(env, &report);
            return report;
        }
    };

    let duration = start.elapsed();
    report.duration_ms = duration.as_millis() as u64;
    let duration = start.elapsed();
    report.duration_ms = duration.as_millis() as u64;
    report.finished_at = Some(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
    report.stdout_bytes = result.stdout.len() as u64;
    report.stderr_bytes = result.stderr.len() as u64;

    let (stdout, stdout_trunc) = clip_output(result.stdout.as_bytes(), MAX_OUTPUT_BYTES);
    let (stderr, stderr_trunc) = clip_output(result.stderr.as_bytes(), MAX_OUTPUT_BYTES);
    report.stdout = stdout;
    report.stderr = stderr;
    report.stdout_truncated = stdout_trunc;
    report.stderr_truncated = stderr_trunc;
    report.exit_code = Some(result.exit_code);

    report.timed_out = result.timed_out;
    if result.timed_out {
        report.status = STAGE_FAILED.to_string();
        report.errors.push(format!(
            "command timed out after {}s (process tree killed): {}",
            env.stage_timeout.as_secs(),
            stage.command
        ));
    } else {
        match result.exit_code {
            0 => {
                report.status = STAGE_PASSED.to_string();
            }
            code if code > 0 => {
                report.status = STAGE_FAILED.to_string();
                report.errors.push(format!(
                    "command exited with code {code}: {}",
                    stage.command
                ));
                if let Some(line) = last_nonempty_line(&report.stderr)
                    .or_else(|| last_nonempty_line(&report.stdout))
                {
                    report.errors.push(format!("last output: {line}"));
                }
            }
            code => {
                report.status = STAGE_ERROR.to_string();
                report.errors.push(format!(
                    "command terminated abnormally (exit code {code}): {}",
                    stage.command
                ));
            }
        }
    }

    if let Err(e) = write_stage_log(env, &report) {
        report.errors.push(format!("cannot write stage log: {e}"));
    }
    if env.verbose {
        eprintln!(
            "[ci] {} {} ({} ms)",
            stage.name, report.status, report.duration_ms
        );
    }
    report
}

/// Whether an executable named `tool` exists in any `PATH` directory.
fn tool_in_path(tool: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(tool);
        std::fs::metadata(&candidate)
            .map(|m| m.is_file())
            .unwrap_or(false)
    })
}

/// Clip captured output to `max` bytes (from the start, keeping the tail
/// would lose the beginning of the error; we keep the first `max` bytes and
/// flag truncation). Returns `(text, truncated)`.
fn clip_output(bytes: &[u8], max: usize) -> (String, bool) {
    let text = String::from_utf8_lossy(bytes).into_owned();
    if bytes.len() <= max {
        return (text, false);
    }
    // Keep a valid UTF-8 prefix within `max` bytes.
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (
        format!(
            "{}\n...[truncated {} bytes]",
            &text[..end],
            bytes.len() - end
        ),
        true,
    )
}

fn last_nonempty_line(s: &str) -> Option<String> {
    s.lines()
        .rev()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(200).collect())
}

/// Write `<run_dir>/<stage>.log` with the stage header, stdout and stderr.
fn write_stage_log(env: &StageEnvironment, report: &StageReport) -> std::io::Result<()> {
    std::fs::create_dir_all(&env.run_dir)?;
    let path = env.run_dir.join(format!("{}.log", report.name));
    let mut f = std::fs::File::create(&path)?;
    writeln!(f, "stage: {}", report.name)?;
    writeln!(f, "status: {}", report.status)?;
    writeln!(f, "command: {}", report.command)?;
    if let Some(code) = report.exit_code {
        writeln!(f, "exit_code: {code}")?;
    }
    writeln!(f, "duration_ms: {}", report.duration_ms)?;
    if let Some(reason) = &report.skipped_reason {
        writeln!(f, "skipped_reason: {reason}")?;
    }
    for e in &report.errors {
        writeln!(f, "error: {e}")?;
    }
    writeln!(f, "--- stdout ---")?;
    f.write_all(report.stdout.as_bytes())?;
    writeln!(f, "\n--- stderr ---")?;
    f.write_all(report.stderr.as_bytes())?;
    writeln!(f)?;
    Ok(())
}

/// Write `run.json` atomically (tmp + rename).
fn persist_run(dir: &Path, report: &CiRunReport) -> Result<(), GitError> {
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(report)?;
    let tmp = dir.join("run.json.tmp");
    let final_path = dir.join("run.json");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, &final_path)?;
    Ok(())
}

/// Load one run report from the history by id.
pub fn load_run(repo: &RepoHandle, run_id: &str) -> Result<CiRunReport, GitError> {
    if !is_safe_run_id(run_id) {
        return Err(GitError::InvalidArgument(format!(
            "invalid run id: {run_id:?}"
        )));
    }
    let path = run_dir(repo, run_id).join("run.json");
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            GitError::NotFound(format!("CI run not found: {run_id}"))
        } else {
            GitError::Io(e)
        }
    })?;
    let report: CiRunReport = serde_json::from_str(&text)
        .map_err(|e| GitError::InvalidArgument(format!("invalid CI run report {run_id}: {e}")))?;
    Ok(report)
}

/// List the run history (newest first).
pub fn history(repo: &RepoHandle, limit: usize) -> CiHistoryReport {
    let dir = runs_dir(repo);
    let mut warnings = Vec::new();
    let mut entries: Vec<(String, CiRunReport)> = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(&dir) {
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.path().is_dir() || !is_safe_run_id(&name) {
                continue;
            }
            let run_json = entry.path().join("run.json");
            match std::fs::read_to_string(&run_json)
                .ok()
                .and_then(|t| serde_json::from_str::<CiRunReport>(&t).ok())
            {
                Some(r) => entries.push((name, r)),
                None => warnings.push(format!("skipped unreadable run directory: {name}")),
            }
        }
    }
    entries.sort_by(|a, b| {
        b.1.started_at
            .cmp(&a.1.started_at)
            .then_with(|| b.0.cmp(&a.0))
    });
    let total = entries.len();
    let runs: Vec<HistoryEntry> = entries
        .into_iter()
        .take(if limit == 0 { usize::MAX } else { limit })
        .map(|(run_id, r)| HistoryEntry {
            run_id,
            status: r.status,
            exit_code: r.exit_code,
            started_at: r.started_at,
            duration_ms: r.duration_ms,
            branch: r.branch,
            commit: r.commit,
            label: r.label,
            summary: r.summary,
        })
        .collect();
    if runs.len() < total {
        warnings.push(format!("showing {} of {total} runs", runs.len()));
    }
    CiHistoryReport {
        repository: repo.toplevel.to_string_lossy().into_owned(),
        runs_dir: dir.to_string_lossy().into_owned(),
        runs,
        limit,
        warnings,
    }
}

/// Compare `.github/ci.toml` in the working tree with the version committed
/// on `branch` (read from the branch Git tree, never the working tree).
///
/// Returns `Ok(None)` when the branch has no `.github/ci.toml`, `Ok(Some(sha))`
/// with the blob oid of the committed config, or an error when the branch
/// does not exist.
pub fn branch_config_blob(repo: &RepoHandle, branch: &str) -> Result<Option<String>, GitError> {
    let manifest = load_manifest(&repo.backend, branch)?;
    Ok(manifest
        .files
        .iter()
        .find(|f| f.path == GITHUB_CI_CONFIG_PATH)
        .map(|f| f.oid.clone()))
}

/// Whether the working-tree `.github/ci.toml` is identical to the one
/// committed on the current branch (i.e. trusted: it is part of the
/// checked-out branch, not brought in by a merge from an untrusted branch).
pub fn config_matches_head(repo: &RepoHandle, raw_text: &str) -> bool {
    let (branch, _) = current_head(repo);
    let Some(branch) = branch else {
        return false;
    };
    match branch_config_blob(repo, &branch) {
        Ok(Some(_oid)) => match load_manifest(&repo.backend, &branch) {
            Ok(_) => {
                // Compare content with the blob in the branch tree.
                match crate::git::branch::manifest::read_blob(
                    &repo.backend,
                    &branch,
                    GITHUB_CI_CONFIG_PATH,
                ) {
                    Ok(Some(blob)) => {
                        String::from_utf8(blob.bytes).ok().as_deref() == Some(raw_text)
                    }
                    _ => false,
                }
            }
            Err(_) => false,
        },
        _ => false,
    }
}

/// Content fingerprint (sha256 hex) of the raw config text — used to bind a
/// trust grant to the exact configuration the user reviewed.
pub fn config_fingerprint(raw_text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(raw_text.as_bytes());
    hex::encode(h.finalize())
}

/// Read the current branch name and commit of the working tree (public
/// convenience wrapper).
pub fn working_head(repo: &RepoHandle) -> (Option<String>, Option<String>) {
    current_head(repo)
}
