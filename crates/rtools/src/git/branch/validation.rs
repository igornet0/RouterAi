//! `BranchValidator` — validates branch policies and the repository state
//! before synchronization.

use serde::{Deserialize, Serialize};

use crate::git::backend::Backend;
use crate::git::error::GitError;

use super::config::{
    validate_config_against_files, BranchPolicy, PolicyValidation, BRANCH_CONFIG_PATH,
};
use super::manifest::load_manifest;

/// Validation report for a single branch or the whole repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub branch: Option<String>,
    pub valid: bool,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub branches: Vec<PolicyValidation>,
}

pub struct BranchValidator;

#[allow(dead_code)]
impl BranchValidator {
    /// Validate a single branch's policy against its actual tree.
    pub(crate) fn validate_branch(
        backend: &Backend,
        branch: &str,
    ) -> Result<ValidationReport, GitError> {
        let manifest = load_manifest(backend, branch)?;
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        if let Some(err) = &manifest.config_error {
            errors.push(err.clone());
        }
        let validation = match &manifest.config {
            Some(cfg) => {
                let v = validate_config_against_files(cfg, &manifest.paths())?;
                errors.extend(v.errors.clone());
                warnings.extend(v.warnings.clone());
                Some(v)
            }
            None => {
                errors.push(format!("branch {branch} has no {BRANCH_CONFIG_PATH}"));
                None
            }
        };
        Ok(ValidationReport {
            branch: Some(branch.to_string()),
            valid: errors.is_empty(),
            errors,
            warnings,
            branches: validation.into_iter().collect(),
        })
    }

    /// Validate every local branch that has a policy file.
    pub(crate) fn validate_all(backend: &Backend) -> Result<ValidationReport, GitError> {
        let names = local_branch_names(backend)?;
        let mut branches = Vec::new();
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        for name in names {
            let manifest = load_manifest(backend, &name)?;
            if let Some(err) = &manifest.config_error {
                errors.push(format!("{name}: {err}"));
                branches.push(PolicyValidation {
                    branch: name.clone(),
                    policy: "invalid".into(),
                    valid: false,
                    errors: vec![err.clone()],
                    warnings: Vec::new(),
                    allowed_files: 0,
                    disallowed_files: Vec::new(),
                    missing_required: Vec::new(),
                });
                continue;
            }
            let Some(cfg) = &manifest.config else {
                continue;
            };
            let v = validate_config_against_files(cfg, &manifest.paths())?;
            for e in &v.errors {
                errors.push(format!("{name}: {e}"));
            }
            for w in &v.warnings {
                warnings.push(format!("{name}: {w}"));
            }
            branches.push(v);
        }
        Ok(ValidationReport {
            branch: None,
            valid: errors.is_empty(),
            errors,
            warnings,
            branches,
        })
    }

    /// Validate that a sync `source -> target` is allowed by both policies.
    /// Validate preconditions of a sync `source -> target`.
    pub(crate) fn check_sync_preconditions(
        backend: &Backend,
        source: &str,
        target: &str,
    ) -> Result<(), GitError> {
        let report = Self::validate_sync(backend, source, target)?;
        if !report.valid {
            return Err(GitError::InvalidArgument(report.errors.join("; ")));
        }
        Ok(())
    }

    pub(crate) fn validate_sync(
        backend: &Backend,
        source: &str,
        target: &str,
    ) -> Result<ValidationReport, GitError> {
        let mut report = ValidationReport {
            branch: Some(format!("{source} -> {target}")),
            valid: true,
            errors: Vec::new(),
            warnings: Vec::new(),
            branches: Vec::new(),
        };
        let src = load_manifest(backend, source)?;
        let tgt = load_manifest(backend, target)?;
        if let Some(e) = &src.config_error {
            report.errors.push(format!("source {source}: {e}"));
        }
        if let Some(e) = &tgt.config_error {
            report.errors.push(format!("target {target}: {e}"));
        }
        match &tgt.config {
            None => report.errors.push(format!(
                "target branch {target} has no {BRANCH_CONFIG_PATH}"
            )),
            Some(cfg) if cfg.branch.policy == BranchPolicy::Unmanaged => {
                report.errors.push(format!(
                    "target branch {target} is unmanaged; sync is a no-op"
                ));
            }
            Some(cfg) => {
                let v = validate_config_against_files(cfg, &tgt.paths())?;
                for e in &v.errors {
                    report.errors.push(format!("target {target}: {e}"));
                }
                report.warnings.extend(v.warnings.clone());
                report.branches.push(v);
            }
        }
        report.valid = report.errors.is_empty();
        Ok(report)
    }
}

fn local_branch_names(backend: &Backend) -> Result<Vec<String>, GitError> {
    match backend {
        Backend::Libgit2(repo) => {
            let mut names = Vec::new();
            for r in repo.branches(Some(git2::BranchType::Local))? {
                let Ok((b, _)) = r else { continue };
                if let Some(n) = b.name().ok().flatten() {
                    names.push(n.to_string());
                }
            }
            names.sort();
            Ok(names)
        }
        Backend::Cli { toplevel } => {
            let out = crate::git::cli_backend::run_git(
                toplevel,
                &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
            )?;
            let mut names: Vec<String> = String::from_utf8_lossy(&out)
                .lines()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            names.sort();
            Ok(names)
        }
    }
}
