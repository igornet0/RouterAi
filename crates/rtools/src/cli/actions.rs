//! `rtools git actions ...` — GitHub Actions management CLI.
//!
//! This module only parses arguments and routes them: every network call goes
//! through [`crate::github::actions::ActionsService`] (which uses the shared
//! [`crate::github::GitHubClient`]) and output is rendered by
//! `OutputFormatter`.
//!
//! Families:
//!   * workflows: `workflows`, `workflow list|view|enable|disable`;
//!   * runs: `runs`, `run view|rerun|rerun-failed|cancel|delete|trigger`;
//!   * jobs: `jobs`, `job view|logs`;
//!   * secrets / variables: `secrets list|set|delete`, `variables list|set|delete`;
//!   * diagnostics: `diagnose <run_id>` (deterministic, no LLM).
//!
//! Mutating commands (`run rerun|rerun-failed|cancel|delete|trigger`,
//! `workflow enable|disable`, `secrets set|delete`, `variables set|delete`)
//! always require explicit confirmation: interactively (type `yes`) or with
//! `--yes` when stdin is not a TTY. Secret values are never echoed back.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::github::{
    effective_repo, open_session, read_text_file, with_runtime, IssueCommonArgs, Session,
};
use crate::cli::CommonArgs;
use crate::github::actions::dispatch::{parse_input_pairs, DispatchOptions, WorkflowInputSpec};
use crate::github::actions::logs::DEFAULT_MAX_BYTES;
use crate::github::actions::{
    ActionsService, CreatedFilter, RunListOptions, RunSort, RunStatusFilter, SortDirection,
};
use crate::github::repo::GitHubRepository;

/// Shared GitHub connection flags for every `actions` subcommand.
#[derive(Debug, Args, Clone)]
pub struct ActionsCommonArgs {
    /// Target GitHub repository as `owner/repo` (overrides the global `--repo`
    /// and the git remote).
    #[arg(long, value_name = "OWNER/REPO")]
    pub repo: Option<String>,
    /// Override the GitHub API base URL (for GitHub Enterprise / tests).
    #[arg(long, value_name = "URL")]
    pub api_url: Option<String>,
    /// Disable ANSI colors in text output.
    #[arg(long)]
    pub no_color: bool,
    #[command(flatten)]
    pub common: crate::cli::CommonArgs,
}

impl ActionsCommonArgs {
    /// Apply the global `rtools git --repo` when no subcommand-level `--repo`
    /// was given.
    pub fn set_global_repo(&mut self, global_repo: Option<&str>) {
        self.repo = effective_repo(self.repo.as_ref(), global_repo);
    }

    /// Open a session for a subcommand that also accepts the `--json`
    /// shorthand (converted to `--format json`).
    pub(crate) async fn session_with_json(&self, json: bool) -> Result<Session, ExitCode> {
        let mut github = self.to_issue_common();
        if json && github.common.format == "text" {
            github.common.format = "json".to_string();
        }
        match open_session(&github, false).await {
            Ok((session, _)) => Ok(session),
            Err((code, msg, quiet)) => {
                if !quiet && !msg.is_empty() {
                    eprintln!("error: {msg}");
                }
                Err(code)
            }
        }
    }

    fn to_issue_common(&self) -> IssueCommonArgs {
        IssueCommonArgs {
            repo: self.repo.clone(),
            api_url: self.api_url.clone(),
            no_color: self.no_color,
            common: self.common.clone(),
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ActionsCmd {
    /// List repository workflows (ID, name, YAML path, state, triggers, last activity).
    Workflows(ActionsWorkflowsArgs),
    /// FEATURE-03: short alias for `actions workflows` (lists repository workflows).
    List(ActionsWorkflowsArgs),
    /// Manage a single workflow: `list`, `view`, `enable`, `disable`.
    #[command(subcommand)]
    Workflow(WorkflowCmd),
    /// List workflow runs with filters.
    Runs(ActionsRunsArgs),
    /// Manage a workflow run: `view`, `rerun`, `rerun-failed`, `cancel`, `delete`, `trigger`.
    #[command(subcommand)]
    Run(RunCmd),
    /// List the jobs of a workflow run.
    Jobs(ActionsJobsArgs),
    /// Inspect a single job: `view`, `logs`.
    #[command(subcommand)]
    Job(JobCmd),
    /// Repository Actions secrets: `list`, `set`, `delete`.
    #[command(subcommand)]
    Secrets(SecretsCmd),
    /// Repository Actions variables: `list`, `set`, `delete`.
    #[command(subcommand)]
    Variables(VariablesCmd),
    /// Deterministic CI failure diagnosis for a workflow run.
    Diagnose(ActionsRunIdArgs),
}

// ---------------------------------------------------------------------------
// Workflows
// ---------------------------------------------------------------------------

/// `actions workflows` arguments.
#[derive(Debug, Args)]
pub struct ActionsWorkflowsArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

#[derive(Debug, Subcommand)]
pub enum WorkflowCmd {
    /// List repository workflows (same as `actions workflows`).
    List(ActionsWorkflowsArgs),
    /// View a workflow: ID, name, path, state, triggers and last activity.
    View(WorkflowRefArgs),
    /// Enable a disabled workflow (requires confirmation).
    Enable(WorkflowMutationArgs),
    /// Disable a workflow (requires confirmation).
    Disable(WorkflowMutationArgs),
}

/// `actions workflow view` arguments.
#[derive(Debug, Args)]
pub struct WorkflowRefArgs {
    /// Workflow file name (`ci.yml`), path (`.github/workflows/ci.yml`), numeric ID or name.
    pub workflow: String,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions workflow enable|disable` arguments.
#[derive(Debug, Args)]
pub struct WorkflowMutationArgs {
    /// Workflow file name (`ci.yml`), path (`.github/workflows/ci.yml`), numeric ID or name.
    pub workflow: String,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

// ---------------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------------

/// `actions runs` arguments.
#[derive(Debug, Args)]
pub struct ActionsRunsArgs {
    /// Filter by workflow (file name, path, numeric ID or name).
    #[arg(long, value_name = "WORKFLOW")]
    pub workflow: Option<String>,
    /// Filter by head branch.
    #[arg(long, value_name = "BRANCH")]
    pub branch: Option<String>,
    /// Filter by triggering event (`push`, `pull_request`, `workflow_dispatch`, ...).
    #[arg(long, value_name = "EVENT")]
    pub event: Option<String>,
    /// Filter by actor login.
    #[arg(long, value_name = "LOGIN")]
    pub actor: Option<String>,
    /// Filter by state or conclusion: success | failure | cancelled | skipped |
    /// timed_out | action_required | neutral | stale | in_progress | queued |
    /// waiting | requested | pending | completed | all.
    #[arg(long, default_value = "all")]
    pub status: String,
    /// Filter by creation time: `YYYY-MM-DD`, an ISO-8601 timestamp, or a
    /// relative duration (`24h`, `7d`, `2w`, `30m`).
    #[arg(long, value_name = "FILTER")]
    pub created: Option<String>,
    /// Sort key: created | updated | number.
    #[arg(long)]
    pub sort: Option<String>,
    /// Sort direction: asc | desc.
    #[arg(long)]
    pub direction: Option<String>,
    /// Maximum number of runs to return (0 = all).
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
    /// Fetch a single page instead of paginating automatically.
    #[arg(long)]
    pub page: Option<u32>,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions run view` / `actions diagnose` arguments.
#[derive(Debug, Args)]
pub struct ActionsRunIdArgs {
    /// Workflow run ID.
    pub run_id: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions run rerun|rerun-failed|cancel|delete` arguments.
#[derive(Debug, Args)]
pub struct ActionsRunMutationArgs {
    /// Workflow run ID.
    pub run_id: u64,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

#[derive(Debug, Subcommand)]
pub enum RunCmd {
    /// View a run with its jobs and steps.
    View(ActionsRunIdArgs),
    /// Re-run all jobs of a completed run (requires confirmation).
    Rerun(ActionsRunMutationArgs),
    /// Re-run only the failed jobs of a run (requires confirmation).
    RerunFailed(ActionsRunMutationArgs),
    /// Cancel a queued or in-progress run (requires confirmation).
    Cancel(ActionsRunMutationArgs),
    /// Delete a workflow run and its logs (requires confirmation).
    Delete(ActionsRunMutationArgs),
    /// Trigger a `workflow_dispatch` workflow on an existing branch or tag.
    Trigger(RunTriggerArgs),
}

/// `actions run trigger` arguments.
#[derive(Debug, Args)]
pub struct RunTriggerArgs {
    /// Workflow file name (`ci.yml`), path, numeric ID or name.
    pub workflow: String,
    /// Existing branch or tag to run the workflow on (e.g. `dev`).
    #[arg(long = "ref", value_name = "REF")]
    pub ref_name: Option<String>,
    /// Input value as `key=value` (repeatable; validated against the workflow schema).
    #[arg(long = "input", value_name = "KEY=VALUE")]
    pub inputs: Vec<String>,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

// ---------------------------------------------------------------------------
// Jobs / logs
// ---------------------------------------------------------------------------

/// `actions jobs <run_id>` arguments.
#[derive(Debug, Args)]
pub struct ActionsJobsArgs {
    /// Workflow run ID.
    pub run_id: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

#[derive(Debug, Subcommand)]
pub enum JobCmd {
    /// View a single job with its steps.
    View(ActionsJobIdArgs),
    /// Download, slice and optionally save a job's log.
    Logs(ActionsJobLogsArgs),
}

/// `actions job view <job_id>` arguments.
#[derive(Debug, Args)]
pub struct ActionsJobIdArgs {
    /// Job ID.
    pub job_id: u64,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions job logs <job_id>` arguments.
#[derive(Debug, Args)]
pub struct ActionsJobLogsArgs {
    /// Job ID.
    pub job_id: u64,
    /// Maximum bytes of log text to return (0 = unlimited).
    #[arg(long, default_value_t = DEFAULT_MAX_BYTES)]
    pub max_bytes: u64,
    /// First line to return (1-based).
    #[arg(long, default_value_t = 1)]
    pub line: usize,
    /// Maximum number of lines to return (0 = all).
    #[arg(long, default_value_t = 0)]
    pub lines: usize,
    /// Only return lines containing this text (case-insensitive).
    #[arg(long, value_name = "TEXT")]
    pub grep: Option<String>,
    /// Save the returned slice to a file.
    #[arg(long, short = 'o', value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Prefix each returned line with its line number.
    #[arg(long)]
    pub line_numbers: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

// ---------------------------------------------------------------------------
// Secrets / variables
// ---------------------------------------------------------------------------

#[derive(Debug, Subcommand)]
pub enum SecretsCmd {
    /// List repository secrets (names and timestamps only; never values).
    List(ActionsJsonArgs),
    /// Create or update a secret from a file (requires confirmation).
    Set(SecretSetArgs),
    /// Delete a secret (requires confirmation).
    Delete(SecretDeleteArgs),
}

/// `actions variables list` / `actions secrets list` arguments.
#[derive(Debug, Args)]
pub struct ActionsJsonArgs {
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions secrets set <name> --file <file>` arguments.
#[derive(Debug, Args)]
pub struct SecretSetArgs {
    /// Secret name (letters, digits and `_`; must not start with a digit or `GITHUB_`).
    pub name: String,
    /// File containing the secret value (never echoed back).
    #[arg(long, value_name = "FILE")]
    pub file: PathBuf,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions secrets delete <name>` arguments.
#[derive(Debug, Args)]
pub struct SecretDeleteArgs {
    /// Secret name.
    pub name: String,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

#[derive(Debug, Subcommand)]
pub enum VariablesCmd {
    /// List repository variables.
    List(ActionsJsonArgs),
    /// Create or update a variable (requires confirmation).
    Set(VariableSetArgs),
    /// Delete a variable (requires confirmation).
    Delete(VariableDeleteArgs),
}

/// `actions variables set <name> <value>` arguments.
#[derive(Debug, Args)]
pub struct VariableSetArgs {
    /// Variable name (letters, digits and `_`; must not start with a digit or `GITHUB_`).
    pub name: String,
    /// Variable value.
    pub value: String,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

/// `actions variables delete <name>` arguments.
#[derive(Debug, Args)]
pub struct VariableDeleteArgs {
    /// Variable name.
    pub name: String,
    /// Skip the interactive confirmation prompt (for scripts).
    #[arg(long)]
    pub yes: bool,
    /// Shorthand for `--format json`.
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub github: ActionsCommonArgs,
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Run an `actions` subcommand on a Tokio runtime.
pub fn run(cmd: ActionsCmd, global_repo: Option<String>) -> ExitCode {
    with_runtime(async move {
        match cmd {
            ActionsCmd::Workflows(mut a) | ActionsCmd::List(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                workflows_cmd(a).await
            }
            ActionsCmd::Workflow(c) => run_workflow(c, global_repo).await,
            ActionsCmd::Runs(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                runs_cmd(a).await
            }
            ActionsCmd::Run(c) => run_run(c, global_repo).await,
            ActionsCmd::Jobs(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                jobs_cmd(a).await
            }
            ActionsCmd::Job(c) => run_job(c, global_repo).await,
            ActionsCmd::Secrets(c) => run_secrets(c, global_repo).await,
            ActionsCmd::Variables(c) => run_variables(c, global_repo).await,
            ActionsCmd::Diagnose(mut a) => {
                a.github.set_global_repo(global_repo.as_deref());
                diagnose_cmd(a).await
            }
        }
    })
}

async fn run_workflow(cmd: WorkflowCmd, global_repo: Option<String>) -> ExitCode {
    match cmd {
        WorkflowCmd::List(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            workflows_cmd(a).await
        }
        WorkflowCmd::View(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            workflow_view_cmd(a).await
        }
        WorkflowCmd::Enable(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            workflow_state_cmd(a, true).await
        }
        WorkflowCmd::Disable(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            workflow_state_cmd(a, false).await
        }
    }
}

async fn run_run(cmd: RunCmd, global_repo: Option<String>) -> ExitCode {
    match cmd {
        RunCmd::View(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            run_view_cmd(a).await
        }
        RunCmd::Rerun(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            run_action_cmd(a, RunAction::Rerun).await
        }
        RunCmd::RerunFailed(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            run_action_cmd(a, RunAction::RerunFailed).await
        }
        RunCmd::Cancel(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            run_action_cmd(a, RunAction::Cancel).await
        }
        RunCmd::Delete(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            run_action_cmd(a, RunAction::Delete).await
        }
        RunCmd::Trigger(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            trigger_cmd(a).await
        }
    }
}

async fn run_job(cmd: JobCmd, global_repo: Option<String>) -> ExitCode {
    match cmd {
        JobCmd::View(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            job_view_cmd(a).await
        }
        JobCmd::Logs(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            job_logs_cmd(a).await
        }
    }
}

async fn run_secrets(cmd: SecretsCmd, global_repo: Option<String>) -> ExitCode {
    match cmd {
        SecretsCmd::List(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            secrets_list_cmd(a).await
        }
        SecretsCmd::Set(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            secret_set_cmd(a).await
        }
        SecretsCmd::Delete(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            secret_delete_cmd(a).await
        }
    }
}

async fn run_variables(cmd: VariablesCmd, global_repo: Option<String>) -> ExitCode {
    match cmd {
        VariablesCmd::List(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            variables_list_cmd(a).await
        }
        VariablesCmd::Set(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            variable_set_cmd(a).await
        }
        VariablesCmd::Delete(mut a) => {
            a.github.set_global_repo(global_repo.as_deref());
            variable_delete_cmd(a).await
        }
    }
}

fn print_error(session: &Session, msg: &str) {
    if !session.quiet {
        eprintln!("error: {msg}");
    }
}

/// Strict yes/no for confirmation prompts: only `y`/`yes` confirms and
/// `n`/`no`/empty declines; anything else re-prompts.
fn parse_confirm_strict(input: &str) -> Option<bool> {
    match input.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Some(true),
        "" | "n" | "no" => Some(false),
        _ => None,
    }
}

/// Explicit confirmation gate for mutating commands.
///
/// * `--yes` skips the prompt.
/// * Non-TTY stdin without `--yes` is rejected (exit 2, nothing sent).
/// * TTY stdin prints `summary` and asks to type `yes`; an empty answer,
///   `no`, or EOF cancels with exit 0.
pub(crate) fn confirm_action(
    common: &CommonArgs,
    yes: bool,
    summary: &str,
    action: &str,
) -> Result<bool, ExitCode> {
    if yes {
        return Ok(true);
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        if !common.quiet {
            eprintln!(
                "error: {action} requires explicit confirmation: re-run with --yes to confirm non-interactively (nothing was changed)"
            );
        }
        return Err(ExitCode::from(2));
    }
    print!("{summary}");
    let _ = std::io::stdout().flush();
    loop {
        print!("Type 'yes' to {action}, anything else cancels: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match std::io::stdin().read_line(&mut line) {
            Ok(0) => {
                if !common.quiet {
                    eprintln!("Cancelled.");
                }
                return Ok(false);
            }
            Ok(_) => match parse_confirm_strict(&line) {
                Some(true) => return Ok(true),
                Some(false) => {
                    if !common.quiet {
                        eprintln!("Cancelled.");
                    }
                    return Ok(false);
                }
                None => {
                    eprintln!("Please type 'yes' to confirm or 'no' to cancel.");
                }
            },
            Err(e) => {
                if !common.quiet {
                    eprintln!("error: cannot read confirmation: {e}");
                }
                return Err(ExitCode::from(1));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Workflows
// ---------------------------------------------------------------------------

async fn workflows_cmd(args: ActionsWorkflowsArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let items = match service.list_workflows(&session.repo).await {
        Ok(items) => items,
        Err(e) => return session.fail(&e),
    };
    let payload = crate::github::actions::ActionsWorkflowsJson {
        repository: session.repo.full_name(),
        count: items.len(),
        items,
    };
    let text = session.formatter.actions_workflows(&payload);
    session.emit(&payload, &text)
}

async fn workflow_view_cmd(args: WorkflowRefArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let detail = match service.view_workflow(&session.repo, &args.workflow).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_workflow_detail(&detail);
    session.emit(&detail, &text)
}

async fn workflow_state_cmd(args: WorkflowMutationArgs, enable: bool) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    // Resolve first so the confirmation shows the real workflow and we never
    // prompt for a workflow that does not exist.
    let workflow = match service
        .resolve_workflow(&session.repo, &args.workflow)
        .await
    {
        Ok(w) => w,
        Err(e) => return session.fail(&e),
    };
    let verb = if enable { "enable" } else { "disable" };
    let summary = format!(
        "About to {verb} workflow {} ({}) in {}.\n",
        workflow.name,
        workflow.path,
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("{verb} workflow"),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let result = if enable {
        service.enable_workflow(&session.repo, &args.workflow).await
    } else {
        service
            .disable_workflow(&session.repo, &args.workflow)
            .await
    };
    let payload = match result {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_workflow_state(&payload);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------------

async fn runs_cmd(args: ActionsRunsArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let status = match RunStatusFilter::parse(&args.status) {
        Ok(s) => s,
        Err(e) => return session.fail(&e),
    };
    let created: Option<CreatedFilter> = match args.created.as_deref() {
        Some(c) if !c.trim().is_empty() => match ActionsService::parse_created(c) {
            Ok(c) => Some(c),
            Err(e) => return session.fail(&e),
        },
        _ => None,
    };
    let sort = match args.sort.as_deref() {
        Some(s) if !s.trim().is_empty() => match RunSort::parse(s) {
            Ok(s) => Some(s),
            Err(e) => return session.fail(&e),
        },
        _ => None,
    };
    let direction = match args.direction.as_deref() {
        Some(d) if !d.trim().is_empty() => match SortDirection::parse(d) {
            Ok(d) => Some(d),
            Err(e) => return session.fail(&e),
        },
        _ => None,
    };
    let options = RunListOptions {
        workflow: args.workflow.clone(),
        branch: args.branch.clone(),
        event: args.event.clone(),
        actor: args.actor.clone(),
        status,
        created,
        limit: args.limit,
        page: args.page,
        sort,
        direction,
    };
    let service = ActionsService::new(session.client.clone());
    let payload = match service.runs(&session.repo, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_runs(&payload);
    session.emit(&payload, &text)
}

async fn run_view_cmd(args: ActionsRunIdArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let detail = match service.view_run(&session.repo, args.run_id).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_run_detail(&detail);
    session.emit(&detail, &text)
}

#[derive(Debug, Clone, Copy)]
enum RunAction {
    Rerun,
    RerunFailed,
    Cancel,
    Delete,
}

impl RunAction {
    fn verb(self) -> &'static str {
        match self {
            RunAction::Rerun => "rerun",
            RunAction::RerunFailed => "rerun-failed",
            RunAction::Cancel => "cancel",
            RunAction::Delete => "delete",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            RunAction::Rerun => "re-run all jobs of",
            RunAction::RerunFailed => "re-run the failed jobs of",
            RunAction::Cancel => "cancel",
            RunAction::Delete => "delete (and discard its logs)",
        }
    }
}

async fn run_action_cmd(args: ActionsRunMutationArgs, action: RunAction) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    // Inspect the run first so the confirmation names the real target and a
    // missing run fails before any prompt.
    let detail = match service.view_run(&session.repo, args.run_id).await {
        Ok(d) => d,
        Err(e) => return session.fail(&e),
    };
    let summary = format!(
        "About to {} run {} ({}, {}, {}) in {}.\n",
        action.describe(),
        detail.run.id,
        detail.run.state,
        detail
            .run
            .workflow_name
            .as_deref()
            .unwrap_or("unknown workflow"),
        detail.run.title,
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("{} run {}", action.verb(), detail.run.id),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let result = match action {
        RunAction::Rerun => service.rerun(&session.repo, args.run_id).await,
        RunAction::RerunFailed => service.rerun_failed(&session.repo, args.run_id).await,
        RunAction::Cancel => service.cancel(&session.repo, args.run_id).await,
        RunAction::Delete => service.delete(&session.repo, args.run_id).await,
    };
    let payload = match result {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_run_action(&payload);
    session.emit(&payload, &text)
}

fn describe_inputs(specs: &[WorkflowInputSpec]) -> String {
    if specs.is_empty() {
        return "  (no inputs declared; this workflow takes no workflow_dispatch inputs)\n".into();
    }
    let mut out = String::from("Available workflow_dispatch inputs:\n");
    for spec in specs {
        let req = if spec.required {
            "required"
        } else {
            "optional"
        };
        let default = spec
            .default
            .as_deref()
            .map(|d| format!(", default {d:?}"))
            .unwrap_or_else(|| {
                if spec.kind == crate::github::actions::DispatchInputKind::Boolean {
                    ", default false".to_string()
                } else {
                    String::new()
                }
            });
        let options = if spec.options.is_empty() {
            String::new()
        } else {
            format!(", choices: {}", spec.options.join(" | "))
        };
        let desc = spec
            .description
            .as_deref()
            .map(|d| format!(" — {d}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  --input {}=<{}>  ({}, type {}{}{}){}\n",
            spec.name,
            spec.kind.as_str(),
            req,
            spec.kind.as_str(),
            default,
            options,
            desc
        ));
    }
    out
}

async fn trigger_cmd(args: RunTriggerArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let workflow = match service
        .resolve_workflow(&session.repo, &args.workflow)
        .await
    {
        Ok(w) => w,
        Err(e) => return session.fail(&e),
    };
    // Show the available inputs before validating, so a validation error can
    // tell the user what the workflow actually accepts.
    let specs = service
        .dispatch_inputs(&session.repo, &workflow)
        .await
        .unwrap_or_default();
    let inputs = match parse_input_pairs(&args.inputs) {
        Ok(i) => i,
        Err(e) => {
            if !session.quiet {
                eprint!("{}", describe_inputs(&specs));
            }
            return session.fail(&e);
        }
    };
    let Some(ref_name) = args
        .ref_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        if !session.quiet {
            eprint!("{}", describe_inputs(&specs));
        }
        print_error(
            &session,
            "missing --ref <branch|tag>; workflow_dispatch requires an existing branch or tag",
        );
        return ExitCode::from(2);
    };

    // Validate inputs and ref before prompting, so the user is never asked to
    // confirm a dispatch that would fail.
    let options = DispatchOptions {
        ref_name: ref_name.clone(),
        inputs: inputs.clone(),
    };
    // `trigger_workflow` validates inputs, the ref and the dispatch trigger
    // before sending the POST; run the same pre-flight checks here so the
    // user is never asked to confirm a dispatch that would fail locally.
    if let Err(e) =
        precheck_dispatch(&service, &session.repo, &workflow.path, &specs, &options).await
    {
        if !session.quiet {
            eprint!("{}", describe_inputs(&specs));
        }
        return session.fail(&e);
    }

    let mut summary = format!(
        "About to trigger workflow {} ({}) in {} on ref {}.\n",
        workflow.name,
        workflow.path,
        session.repo.full_name(),
        ref_name
    );
    if !inputs.is_empty() {
        summary.push_str("Inputs:\n");
        for (k, v) in &inputs {
            summary.push_str(&format!("  {k}={v}\n"));
        }
    }
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("trigger workflow {} on {}", workflow.name, ref_name),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }

    let payload = match service
        .trigger_workflow(&session.repo, &args.workflow, &options)
        .await
    {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_dispatch(&payload);
    session.emit(&payload, &text)
}

/// Pre-flight validation for `run trigger` (same checks as the service, but
/// without sending the dispatch). Returns `Ok(())` only when the dispatch
/// would be accepted by the local checks.
async fn precheck_dispatch(
    service: &ActionsService,
    repo: &GitHubRepository,
    workflow_path: &str,
    specs: &[WorkflowInputSpec],
    options: &DispatchOptions,
) -> Result<(), crate::github::error::GitHubError> {
    // A workflow without workflow_dispatch must be rejected even when the
    // YAML is unavailable.
    if let Some(yaml) = service.workflow_yaml(repo, workflow_path).await {
        if !crate::github::actions::dispatch::has_workflow_dispatch(&yaml) {
            return Err(crate::github::error::GitHubError::Validation {
                status: 0,
                message: "workflow does not declare an `on: workflow_dispatch` trigger; it cannot be triggered manually".into(),
            });
        }
    }
    // Validate the supplied inputs against the declared schema.
    crate::github::actions::dispatch::validate_dispatch_inputs(specs, &options.inputs)?;
    if service.ref_exists(repo, &options.ref_name).await == Some(false) {
        return Err(crate::github::error::GitHubError::Validation {
            status: 0,
            message: format!(
                "ref {:?} does not exist on {} (expected an existing branch or tag)",
                options.ref_name,
                repo.full_name()
            ),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Jobs / logs
// ---------------------------------------------------------------------------

async fn jobs_cmd(args: ActionsJobsArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let payload = match service.jobs(&session.repo, args.run_id).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_jobs(&payload);
    session.emit(&payload, &text)
}

async fn job_view_cmd(args: ActionsJobIdArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let payload = match service.view_job(&session.repo, args.job_id).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_jobs(&payload);
    session.emit(&payload, &text)
}

async fn job_logs_cmd(args: ActionsJobLogsArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    // SEC-11: `--output` is resolved inside the workspace (missing parent
    // directories are created there).
    let output = match args.output.as_deref() {
        Some(path) => match session.resolve_output_file(path) {
            Ok(resolved) => Some(resolved),
            Err(msg) => {
                if !session.quiet {
                    eprintln!("error: {msg}");
                }
                return ExitCode::from(1);
            }
        },
        None => None,
    };
    let options = crate::github::actions::LogOptions {
        max_bytes: args.max_bytes,
        line: args.line,
        lines: args.lines,
        grep: args.grep.clone(),
        output,
        line_numbers: args.line_numbers,
    };
    let payload = match service.job_logs(&session.repo, args.job_id, &options).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    // `--line-numbers` is rendered by the formatter so the log body itself
    // carries line numbers; the JSON payload and the saved file are unchanged.
    let text = session
        .formatter
        .actions_job_logs(&payload, args.line_numbers);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// Secrets
// ---------------------------------------------------------------------------

async fn secrets_list_cmd(args: ActionsJsonArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let payload = match service.list_secrets(&session.repo).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_secrets(&payload);
    session.emit(&payload, &text)
}

async fn secret_set_cmd(args: SecretSetArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    // Read the value from the file; never echo it or include it in errors.
    let raw = match read_text_file(&session, &args.file) {
        Ok(text) => text,
        Err(e) => {
            print_error(&session, &e);
            return ExitCode::from(2);
        }
    };
    // Strip a single trailing newline (common when the file was written by an
    // editor) so `echo value > secret.txt` stores `value`.
    let value = raw
        .strip_suffix('\n')
        .map(|s| s.strip_suffix('\r').unwrap_or(s))
        .unwrap_or(raw.as_str())
        .to_string();
    if value.is_empty() {
        print_error(
            &session,
            &format!(
                "secret file {} is empty (nothing was stored)",
                args.file.display()
            ),
        );
        return ExitCode::from(2);
    }
    if let Err(e) = crate::github::actions::secrets::validate_secret_name(args.name.trim()) {
        return session.fail(&e);
    }
    let summary = format!(
        "About to set secret {} in {} from {} ({} bytes; value is never displayed).\n",
        args.name.trim(),
        session.repo.full_name(),
        args.file.display(),
        value.len()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("set secret {}", args.name.trim()),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let service = ActionsService::new(session.client.clone());
    let payload = match service.set_secret(&session.repo, &args.name, &value).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_secret_action(&payload);
    session.emit(&payload, &text)
}

async fn secret_delete_cmd(args: SecretDeleteArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    if let Err(e) = crate::github::actions::secrets::validate_secret_name(args.name.trim()) {
        return session.fail(&e);
    }
    let summary = format!(
        "About to delete secret {} from {}.\n",
        args.name.trim(),
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("delete secret {}", args.name.trim()),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let service = ActionsService::new(session.client.clone());
    let payload = match service.delete_secret(&session.repo, &args.name).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_secret_action(&payload);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// Variables
// ---------------------------------------------------------------------------

async fn variables_list_cmd(args: ActionsJsonArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let payload = match service.list_variables(&session.repo).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_variables(&payload);
    session.emit(&payload, &text)
}

async fn variable_set_cmd(args: VariableSetArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    if let Err(e) = crate::github::actions::variables::validate_variable_name(args.name.trim()) {
        return session.fail(&e);
    }
    let summary = format!(
        "About to set variable {}={:?} in {}.\n",
        args.name.trim(),
        args.value,
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("set variable {}", args.name.trim()),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let service = ActionsService::new(session.client.clone());
    let payload = match service
        .set_variable(&session.repo, &args.name, &args.value)
        .await
    {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_variable_action(&payload);
    session.emit(&payload, &text)
}

async fn variable_delete_cmd(args: VariableDeleteArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    if let Err(e) = crate::github::actions::variables::validate_variable_name(args.name.trim()) {
        return session.fail(&e);
    }
    let summary = format!(
        "About to delete variable {} from {}.\n",
        args.name.trim(),
        session.repo.full_name()
    );
    match confirm_action(
        &session.common,
        args.yes,
        &summary,
        &format!("delete variable {}", args.name.trim()),
    ) {
        Ok(true) => {}
        Ok(false) => return ExitCode::SUCCESS,
        Err(code) => return code,
    }
    let service = ActionsService::new(session.client.clone());
    let payload = match service.delete_variable(&session.repo, &args.name).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_variable_action(&payload);
    session.emit(&payload, &text)
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

async fn diagnose_cmd(args: ActionsRunIdArgs) -> ExitCode {
    let session = match args.github.session_with_json(args.json).await {
        Ok(s) => s,
        Err(code) => return code,
    };
    let service = ActionsService::new(session.client.clone());
    let payload = match service.diagnose(&session.repo, args.run_id).await {
        Ok(p) => p,
        Err(e) => return session.fail(&e),
    };
    let text = session.formatter.actions_diagnosis(&payload);
    session.emit(&payload, &text)
}
