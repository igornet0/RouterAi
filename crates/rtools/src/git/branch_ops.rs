//! Operations behind `rtools git branch list|view|config|validate|diff|sync`
//! (Local Branch Management v1.2) and the Git Branch Management delegations
//! (`create`, `checkout`, `rename`, `delete`, `track`, `publish`).
//!
//! Each function takes a `ToolContext` (workspace confinement) and returns a
//! typed report; the CLI layer only parses arguments and renders output.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::git::backend::Backend;
use crate::git::branch::comparison::{BranchComparator, BranchDiffReport, SyncPlan};
use crate::git::branch::config::{
    read_worktree_config, BranchConfig, BranchPolicy, BRANCH_CONFIG_PATH,
};
use crate::git::branch::discovery::{
    list_branches_effective, view_branch, BranchListReport, BranchViewReport,
};
use crate::git::branch::manifest::{is_safe_branch_name, load_manifest, read_blob};
use crate::git::branch::report::BranchReport;
use crate::git::branch::safety::{BackupRecord, BranchSafety, DirtyState, RestoreReport};
use crate::git::branch::synchronization::{ApplyOptions, BranchSynchronizer, SyncResult};
use crate::git::branch::validation::{BranchValidator, ValidationReport};
use crate::git::branch::{default_config_template, RepoHandle};
use crate::git::error::GitError;

fn handle(ctx: &ToolContext, path: &str) -> Result<RepoHandle, GitError> {
    RepoHandle::open(ctx, path)
}

fn check_branch(name: &str) -> Result<(), GitError> {
    if !is_safe_branch_name(name) {
        return Err(GitError::InvalidArgument(format!(
            "invalid branch name: {name:?}"
        )));
    }
    Ok(())
}

/// `rtools git branch list`
pub fn list(
    ctx: &ToolContext,
    path: &str,
    include_remote: bool,
) -> Result<BranchListReport, GitError> {
    let repo = handle(ctx, path)?;
    list_branches_effective(&repo.backend, &repo.toplevel, include_remote)
}

/// `rtools git branch view <branch>`
pub fn view(ctx: &ToolContext, path: &str, branch: &str) -> Result<BranchViewReport, GitError> {
    check_branch(branch)?;
    let repo = handle(ctx, path)?;
    view_branch(&repo.backend, branch)
}

/// Outcome of `rtools git branch config`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigReport {
    pub branch: String,
    pub path: String,
    pub config: BranchConfig,
    pub created: bool,
    pub written: bool,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// `rtools git branch config` — show, initialize, or set a value in the
/// policy of the checked-out branch (or an explicit branch).
#[allow(clippy::too_many_arguments)]
pub fn config_cmd(
    ctx: &ToolContext,
    path: &str,
    branch: Option<&str>,
    init: bool,
    set_include: Option<&[String]>,
    set_exclude: Option<&[String]>,
    add_include: &[String],
    add_exclude: &[String],
    dry_run: bool,
) -> Result<ConfigReport, GitError> {
    let repo = handle(ctx, path)?;
    let branch = match branch {
        Some(b) => b.to_string(),
        None => current_branch(&repo)?.ok_or_else(|| {
            GitError::InvalidArgument(
                "detached HEAD or unborn branch: pass the branch name explicitly".into(),
            )
        })?,
    };
    check_branch(&branch)?;

    let worktree_text = read_worktree_config(&repo.toplevel)?;
    let branch_manifest = load_manifest(&repo.backend, &branch)?;
    let is_checked_out = current_branch(&repo)?.as_deref() == Some(branch.as_str());

    let mut cfg: BranchConfig = match &branch_manifest.config {
        Some(c) => {
            // `--init` never overwrites an existing committed policy on the
            // checked-out branch, but when the working-tree policy file is
            // missing it recreates it from the committed one.
            if init && is_checked_out && worktree_text.is_none() {
                if !dry_run {
                    // Preserve the exact committed blob (formatting and
                    // comments) instead of re-serializing the parsed config.
                    // Writing the raw blob here is the only write this branch
                    // of `--init` performs.
                    let committed_text = read_blob(&repo.backend, &branch, BRANCH_CONFIG_PATH)?
                        .and_then(|blob| String::from_utf8(blob.bytes).ok())
                        .ok_or_else(|| {
                            GitError::InvalidArgument(format!(
                                "branch {branch} has a committed {BRANCH_CONFIG_PATH} but its content could not be read"
                            ))
                        })?;
                    let dir = repo.toplevel.join(".rtools");
                    std::fs::create_dir_all(&dir)?;
                    std::fs::write(repo.toplevel.join(BRANCH_CONFIG_PATH), committed_text)?;
                }
                return Ok(ConfigReport {
                    branch: branch.clone(),
                    path: format!("{branch}/{BRANCH_CONFIG_PATH}"),
                    config: c.clone(),
                    created: true,
                    written: !dry_run,
                    valid: true,
                    errors: Vec::new(),
                    warnings: Vec::new(),
                });
            }
            c.clone()
        }
        None => {
            if let Some(err) = &branch_manifest.config_error {
                return Err(GitError::InvalidArgument(format!(
                    "branch {branch} has an invalid {BRANCH_CONFIG_PATH}: {err}"
                )));
            }
            // A freshly initialized policy lives only in the working tree
            // until it is committed; keep editing that file on the checked-out
            // branch instead of treating the branch as unconfigured.
            let worktree_cfg = if is_checked_out {
                match &worktree_text {
                    Some(text) => match BranchConfig::parse(text) {
                        Ok(c) => Some(c),
                        Err(err) => {
                            return Err(GitError::InvalidArgument(format!(
                                "branch {branch} has an invalid {BRANCH_CONFIG_PATH}: {err}"
                            )));
                        }
                    },
                    None => None,
                }
            } else {
                None
            };
            if let Some(c) = worktree_cfg {
                c
            } else if init {
                if !is_checked_out {
                    return Err(GitError::InvalidArgument(format!(
                        "cannot initialize a policy for branch {branch}: it is not checked out"
                    )));
                }
                if worktree_text.is_some() {
                    return Err(GitError::InvalidArgument(format!(
                        "{BRANCH_CONFIG_PATH} already exists in the working tree"
                    )));
                }
                BranchConfig::parse(&default_config_template(&branch))?
            } else {
                return Err(GitError::NotFound(format!(
                    "branch {branch} has no {BRANCH_CONFIG_PATH} (use --init to create one)"
                )));
            }
        }
    };
    // The policy did not exist before this call (covers both the `--init`
    // recreation path, which returns early above, and a fresh init below).
    let created = branch_manifest.config.is_none();

    let mut modified = created;
    if let Some(inc) = set_include {
        cfg.paths.include = inc.to_vec();
        modified = true;
    }
    if let Some(exc) = set_exclude {
        cfg.paths.exclude = exc.to_vec();
        modified = true;
    }
    for p in add_include {
        if !cfg.paths.include.iter().any(|x| x == p) {
            cfg.paths.include.push(p.clone());
        }
        modified = true;
    }
    for p in add_exclude {
        if !cfg.paths.exclude.iter().any(|x| x == p) {
            cfg.paths.exclude.push(p.clone());
        }
        modified = true;
    }

    // Validate before writing: an invalid edit must never overwrite a valid
    // policy on disk.
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let valid = match cfg.compile() {
        Ok(_) => true,
        Err(e) => {
            errors.push(e.to_string());
            false
        }
    };
    if valid && (modified || created) && !is_checked_out {
        return Err(GitError::InvalidArgument(format!(
            "branch {branch} is not checked out; check it out before editing its policy"
        )));
    }
    if valid && !warnings.is_empty() {
        warnings.clear();
    }

    let mut written = false;
    if modified && valid && !dry_run {
        let text = cfg.to_toml()?;
        let dir = repo.toplevel.join(".rtools");
        std::fs::create_dir_all(&dir)?;
        let file = repo.toplevel.join(BRANCH_CONFIG_PATH);
        std::fs::write(&file, text)?;
        written = true;
    }

    Ok(ConfigReport {
        branch: branch.clone(),
        path: format!("{branch}/{BRANCH_CONFIG_PATH}"),
        config: cfg,
        created,
        written,
        valid,
        errors,
        warnings,
    })
}

/// The currently checked-out branch (`None` for detached HEAD / unborn).
pub fn checked_out_branch(ctx: &ToolContext, path: &str) -> Result<Option<String>, GitError> {
    let repo = handle(ctx, path)?;
    current_branch(&repo)
}

fn current_branch(repo: &RepoHandle) -> Result<Option<String>, GitError> {
    match &repo.backend {
        Backend::Libgit2(r) => Ok(r
            .head()
            .ok()
            .filter(|h| h.is_branch())
            .and_then(|h| h.shorthand().ok().map(|s| s.to_string()))),
        Backend::Cli { toplevel } => {
            let out =
                crate::git::cli_backend::run_git(toplevel, &["symbolic-ref", "--short", "HEAD"])
                    .unwrap_or_default();
            let s = String::from_utf8_lossy(&out).trim().to_string();
            Ok(if s.is_empty() { None } else { Some(s) })
        }
    }
}

/// `rtools git branch validate [branch]`
pub fn validate(
    ctx: &ToolContext,
    path: &str,
    branch: Option<&str>,
) -> Result<ValidationReport, GitError> {
    let repo = handle(ctx, path)?;
    match branch {
        Some(b) => {
            check_branch(b)?;
            BranchValidator::validate_branch_effective(&repo.backend, &repo.toplevel, b)
        }
        None => BranchValidator::validate_all_effective(&repo.backend, &repo.toplevel),
    }
}

/// `rtools git branch diff <source> <target>`
pub fn diff(
    ctx: &ToolContext,
    path: &str,
    source: &str,
    target: &str,
) -> Result<BranchDiffReport, GitError> {
    check_branch(source)?;
    check_branch(target)?;
    let repo = handle(ctx, path)?;
    BranchComparator::diff(&repo.backend, source, target)
}

/// `rtools git branch sync <source> <target>` — build the plan.
pub fn plan(
    ctx: &ToolContext,
    path: &str,
    source: &str,
    target: &str,
) -> Result<(SyncPlan, DirtyState), GitError> {
    check_branch(source)?;
    check_branch(target)?;
    let repo = handle(ctx, path)?;
    let plan = BranchComparator::plan_with_effective_target(
        &repo.backend,
        &repo.toplevel,
        source,
        target,
    )?;
    let dirty = BranchSafety::dirty_state(&repo.backend, &repo.toplevel)?;
    Ok((plan, dirty))
}

/// Apply a previously built plan (called only after confirmation).
pub fn apply_plan(
    ctx: &ToolContext,
    path: &str,
    source: &str,
    target: &str,
    force: bool,
) -> Result<SyncResult, GitError> {
    check_branch(source)?;
    check_branch(target)?;
    let repo = handle(ctx, path)?;
    let plan = BranchComparator::plan_with_effective_target(
        &repo.backend,
        &repo.toplevel,
        source,
        target,
    )?;
    if !force && current_branch(&repo)?.as_deref() != Some(target) {
        return Err(GitError::InvalidArgument(format!(
            "target branch {target} is not checked out (current branch: {}); check it out before applying",
            current_branch(&repo)?.as_deref().unwrap_or("detached HEAD")
        )));
    }
    BranchSynchronizer::apply(
        &repo.backend,
        &repo.toplevel,
        &plan,
        &ApplyOptions { force },
    )
}

/// `rtools git branch restore <backup-id>`
pub fn restore(
    ctx: &ToolContext,
    path: &str,
    backup_id: &str,
    dry_run: bool,
) -> Result<RestoreReport, GitError> {
    let repo = handle(ctx, path)?;
    BranchSynchronizer::restore(&repo.backend, &repo.toplevel, backup_id, dry_run)
}

/// `rtools git branch backups`
pub fn backups(ctx: &ToolContext, path: &str) -> Result<Vec<BackupRecord>, GitError> {
    let repo = handle(ctx, path)?;
    BranchSafety::list_backups(&repo.backend, &repo.toplevel)
}

/// Format a sync plan for human output.
pub fn plan_text(plan: &SyncPlan) -> String {
    BranchReport::plan_text(plan)
}

/// Whether the target policy is managed (used by CLI to decide on exit codes).
pub fn policy_is_managed(policy: BranchPolicy) -> bool {
    policy == BranchPolicy::Managed
}

/// `rtools git branch config discover` — analyse branches without writing.
pub fn discover(
    ctx: &ToolContext,
    path: &str,
    branch_filter: Option<&[String]>,
) -> Result<crate::git::branch::auto::DiscoveryReport, GitError> {
    if let Some(names) = branch_filter {
        for name in names {
            check_branch(name)?;
        }
    }
    let repo = handle(ctx, path)?;
    crate::git::branch::auto::discover(&repo, branch_filter, true)
}

/// `rtools git branch config generate` — analyse + optionally write
/// `.github/branch.toml`. `confirm` is called before writing when `apply` is
/// set (and not `dry_run`) and the file content would change.
#[allow(clippy::too_many_arguments)]
pub fn generate(
    ctx: &ToolContext,
    path: &str,
    branch_filter: Option<&[String]>,
    output: &str,
    apply: bool,
    dry_run: bool,
    confirm: &mut dyn FnMut(&str) -> Result<bool, GitError>,
) -> Result<crate::git::branch::auto::GenerateReport, GitError> {
    if let Some(names) = branch_filter {
        for name in names {
            check_branch(name)?;
        }
    }
    crate::git::branch::auto::generate(ctx, path, branch_filter, output, apply, dry_run, confirm)
}

/// `rtools git branch config import-legacy` — compose `.github/branch.toml`
/// from `.rtools/branch.toml` files found in branch trees.
pub fn import_legacy(
    ctx: &ToolContext,
    path: &str,
    output: &str,
    apply: bool,
    dry_run: bool,
    confirm: &mut dyn FnMut(&str) -> Result<bool, GitError>,
) -> Result<crate::git::branch::auto::ImportLegacyReport, GitError> {
    crate::git::branch::auto::import_legacy(ctx, path, output, apply, dry_run, confirm)
}

/// `rtools git branch config check` — validate the configuration files.
pub fn check(
    ctx: &ToolContext,
    path: &str,
) -> Result<crate::git::branch::auto::CheckReport, GitError> {
    crate::git::branch::auto::check(ctx, path)
}

/// `rtools git branch config show` — show the effective configuration.
pub fn show(
    ctx: &ToolContext,
    path: &str,
) -> Result<crate::git::branch::auto::ShowReport, GitError> {
    crate::git::branch::auto::show(ctx, path)
}

/// `rtools git merge <source> <target>` — read-only pre-merge plan.
pub fn merge_plan(
    ctx: &ToolContext,
    path: &str,
    source: &str,
    target: &str,
) -> Result<crate::git::branch::merge::MergeReport, GitError> {
    check_branch(source)?;
    check_branch(target)?;
    let repo = handle(ctx, path)?;
    crate::git::branch::merge::plan_merge(&repo, source, target)
}

/// True when an uncommitted, already reconciled merge of `source` into
/// `target` is pending (left by an earlier `rtools git merge --apply`).
pub fn merge_pending(ctx: &ToolContext, path: &str, source: &str, target: &str) -> bool {
    match handle(ctx, path) {
        Ok(repo) => crate::git::branch::merge::pending_merge_for(&repo, source, target),
        Err(_) => false,
    }
}

/// `rtools git merge <source> <target> --apply` — perform the merge (called
/// only after explicit confirmation).
pub fn apply_merge(
    ctx: &ToolContext,
    path: &str,
    source: &str,
    target: &str,
    commit: bool,
) -> Result<crate::git::branch::merge::MergeReport, GitError> {
    check_branch(source)?;
    check_branch(target)?;
    let repo = handle(ctx, path)?;
    crate::git::branch::merge::apply_merge(&repo, source, target, commit)
}

/// `rtools git merge --apply --ci`: perform the merge with the optional local
/// CI (`on_fail` — what to do with the uncommitted merge when CI fails).
pub fn apply_merge_with_ci(
    ctx: &ToolContext,
    path: &str,
    source: &str,
    target: &str,
    commit: bool,
    on_fail: Option<crate::git::branch::merge::CiOnFail>,
) -> Result<crate::git::branch::merge::MergeReport, GitError> {
    check_branch(source)?;
    check_branch(target)?;
    let repo = handle(ctx, path)?;
    crate::git::branch::merge::apply_merge_with_ci(&repo, source, target, commit, on_fail)
}

/// `rtools git merge --abort`: abort an in-progress uncommitted merge. Returns
/// `true` when a merge was aborted, `false` when no merge was in progress.
pub fn abort_merge(ctx: &ToolContext, path: &str) -> Result<bool, GitError> {
    let repo = handle(ctx, path)?;
    crate::git::branch::merge::abort_merge(&repo)
}

/// Resolve a path relative to the repository toplevel for the CLI.
pub fn toplevel_of(ctx: &ToolContext, path: &str) -> Result<std::path::PathBuf, GitError> {
    Ok(handle(ctx, path)?.toplevel)
}

// ---------------------------------------------------------------------------
// `rtools git ci` — local CI engine (stages, plan, run, history, report, init)
// ---------------------------------------------------------------------------

/// The loaded `.github/ci.toml` of the repository (built-in defaults when the
/// file is absent; parse errors are reported in `valid`/`errors`).
pub fn ci_loaded_config(
    ctx: &ToolContext,
    path: &str,
) -> Result<crate::git::ci::LoadedCiConfig, GitError> {
    let repo = handle(ctx, path)?;
    Ok(crate::git::ci::load_config(&repo))
}

/// `rtools git ci list`: the stages of the configuration plus their trust
/// state (read-only, nothing is executed).
pub fn ci_list(
    ctx: &ToolContext,
    path: &str,
) -> Result<(crate::git::ci::CiListReport, crate::git::ci::TrustCheck), GitError> {
    let repo = handle(ctx, path)?;
    let loaded = crate::git::ci::load_config(&repo);
    let trust = crate::git::ci::check_trust(&repo, &loaded);
    let report = crate::git::ci::list_report(&repo, &loaded);
    Ok((report, trust))
}

/// `rtools git ci plan [stages...]`: the read-only execution plan (nothing is
/// executed, no history is written).
pub fn ci_plan(
    ctx: &ToolContext,
    path: &str,
    requested: &[String],
    options: &crate::git::ci::RunOptions,
) -> Result<(crate::git::ci::CiPlanReport, crate::git::ci::TrustCheck), GitError> {
    let repo = handle(ctx, path)?;
    let loaded = crate::git::ci::load_config(&repo);
    if !loaded.valid {
        return Err(GitError::InvalidArgument(format!(
            "invalid {}: {}",
            crate::git::ci::GITHUB_CI_CONFIG_PATH,
            loaded.errors.join("; ")
        )));
    }
    let trust = crate::git::ci::check_trust(&repo, &loaded);
    let report = crate::git::ci::plan_report(&repo, &loaded, requested, options)?;
    Ok((report, trust))
}

/// `rtools git ci run [stages...]`: execute the selected stages.
///
/// `consent` — the user explicitly agreed to run an untrusted `.github/ci.toml`
/// (`--yes` or an interactive confirmation); `record` — persist the consent as
/// a grant bound to the exact config content (`--trust`). Without consent an
/// untrusted config is refused with `PermissionDenied` (exit 2).
#[allow(clippy::too_many_arguments)]
pub fn ci_run(
    ctx: &ToolContext,
    path: &str,
    options: &crate::git::ci::RunOptions,
    consent: bool,
    record: bool,
) -> Result<crate::git::ci::CiRunReport, GitError> {
    let repo = handle(ctx, path)?;
    let loaded = crate::git::ci::load_config(&repo);
    if !loaded.valid {
        return Err(GitError::InvalidArgument(format!(
            "invalid {}: {}",
            crate::git::ci::GITHUB_CI_CONFIG_PATH,
            loaded.errors.join("; ")
        )));
    }
    let trust = crate::git::ci::check_trust(&repo, &loaded);
    // Validate the selection before asking for consent (a typo must not be
    // reported as a trust problem).
    if let Some(stages) = &options.stages {
        crate::git::ci::validate_selection(&loaded.config, stages)?;
    }
    if !options.dry_run {
        crate::git::ci::ensure_execution_allowed(&repo, &trust, consent, record)?;
    }
    crate::git::ci::run_ci(&repo, &loaded, options)
}

/// Trust state of the `.github/ci.toml` of the repository (read-only).
pub fn ci_trust(ctx: &ToolContext, path: &str) -> Result<crate::git::ci::TrustCheck, GitError> {
    let repo = handle(ctx, path)?;
    let loaded = crate::git::ci::load_config(&repo);
    Ok(crate::git::ci::check_trust(&repo, &loaded))
}

/// `rtools git ci history [--limit N]`: recorded runs, newest first.
pub fn ci_history(
    ctx: &ToolContext,
    path: &str,
    limit: usize,
) -> Result<crate::git::ci::CiHistoryReport, GitError> {
    let repo = handle(ctx, path)?;
    Ok(crate::git::ci::history(&repo, limit))
}

/// `rtools git ci report <RUN_ID>`: one recorded run.
pub fn ci_report(
    ctx: &ToolContext,
    path: &str,
    run_id: &str,
) -> Result<crate::git::ci::CiRunReport, GitError> {
    let repo = handle(ctx, path)?;
    crate::git::ci::load_run(&repo, run_id)
}

/// `rtools git ci init [--force]`: write a default `.github/ci.toml`.
pub fn ci_init(
    ctx: &ToolContext,
    path: &str,
    force: bool,
) -> Result<crate::git::ci::CiInitReport, GitError> {
    let repo = handle(ctx, path)?;
    let target = repo.toplevel.join(crate::git::ci::GITHUB_CI_CONFIG_PATH);
    let content = crate::git::ci::CiConfig::builtin().to_toml();
    let path_str = crate::git::ci::GITHUB_CI_CONFIG_PATH.to_string();
    if target.exists() && !force {
        let existing = std::fs::read_to_string(&target).unwrap_or_default();
        let (valid, errors, warnings) =
            match crate::git::ci::CiConfig::parse_with_warnings(&existing) {
                Ok((_, w)) => (true, Vec::new(), w),
                Err(e) => (false, vec![e.to_string()], Vec::new()),
            };
        return Ok(crate::git::ci::CiInitReport {
            path: path_str,
            written: false,
            content: existing,
            valid,
            errors,
            warnings,
        });
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, &content)?;
    let (valid, errors, warnings) = match crate::git::ci::CiConfig::parse_with_warnings(&content) {
        Ok((_, w)) => (true, Vec::new(), w),
        Err(e) => (false, vec![e.to_string()], Vec::new()),
    };
    Ok(crate::git::ci::CiInitReport {
        path: path_str,
        written: true,
        content,
        valid,
        errors,
        warnings,
    })
}

#[allow(dead_code)]
fn _assert_path(_: &Path) {}

// ---------------------------------------------------------------------------
// Git Branch Management (real Git operations; independent of policy config)
// ---------------------------------------------------------------------------

/// `rtools git branch create <name> [--base <branch>] [--checkout]`
pub fn create_branch(
    ctx: &ToolContext,
    path: &str,
    name: &str,
    base: Option<&str>,
    checkout: bool,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::create(
        ctx,
        crate::git::branch::management::CreateOptions {
            path: path.to_string(),
            name: name.to_string(),
            base: base.map(str::to_string),
            checkout,
        },
    )
}

/// `rtools git branch checkout <name>`
pub fn checkout_branch(
    ctx: &ToolContext,
    path: &str,
    name: &str,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::checkout(
        ctx,
        crate::git::branch::management::CheckoutOptions {
            path: path.to_string(),
            name: name.to_string(),
        },
    )
}

/// `rtools git branch rename <old> <new>`
pub fn rename_branch(
    ctx: &ToolContext,
    path: &str,
    old_name: &str,
    new_name: &str,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::rename(
        ctx,
        crate::git::branch::management::RenameOptions {
            path: path.to_string(),
            old_name: old_name.to_string(),
            new_name: new_name.to_string(),
        },
    )
}

/// Precondition check for `rtools git branch delete` (read-only; used by the
/// CLI to show what would be deleted before asking for confirmation).
pub fn check_delete_branch(
    ctx: &ToolContext,
    path: &str,
    name: &str,
    remote: Option<&str>,
    force: bool,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::check_delete(
        ctx,
        &crate::git::branch::management::DeleteOptions {
            path: path.to_string(),
            name: name.to_string(),
            remote: remote.map(str::to_string),
            force,
        },
    )
}

/// `rtools git branch delete <name> [--remote <remote>] [--force] [--yes]`
pub fn delete_branch(
    ctx: &ToolContext,
    path: &str,
    name: &str,
    remote: Option<&str>,
    force: bool,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::delete(
        ctx,
        crate::git::branch::management::DeleteOptions {
            path: path.to_string(),
            name: name.to_string(),
            remote: remote.map(str::to_string),
            force,
        },
    )
}

/// `rtools git branch track <remote>/<branch> [--local <branch>] [--force]`
pub fn track_branch(
    ctx: &ToolContext,
    path: &str,
    upstream: &str,
    local: Option<&str>,
    force: bool,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::track(
        ctx,
        crate::git::branch::management::TrackOptions {
            path: path.to_string(),
            upstream: upstream.to_string(),
            local: local.map(str::to_string),
            force,
        },
    )
}

/// `rtools git branch publish <name> [--remote <remote>] [--set-upstream]`
pub fn publish_branch(
    ctx: &ToolContext,
    path: &str,
    name: &str,
    remote: &str,
    set_upstream: bool,
) -> Result<crate::git::branch::management::ManagementReport, GitError> {
    crate::git::branch::management::publish(
        ctx,
        crate::git::branch::management::PublishOptions {
            path: path.to_string(),
            name: name.to_string(),
            remote: remote.to_string(),
            set_upstream,
        },
    )
}
