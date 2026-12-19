//! `BranchReport` — human-readable and JSON rendering for the
//! `rtools git branch ...` commands.

use serde::Serialize;

use crate::git::error::GitError;
use crate::github::format::sanitize_terminal_text;

use super::comparison::{BranchDiffReport, SyncPlan};
use super::config::BRANCH_CONFIG_PATH;
use super::discovery::{BranchListReport, BranchViewReport};
use super::safety::{BackupRecord, RestoreReport};
use super::synchronization::SyncResult;
use super::validation::ValidationReport;

pub struct BranchReport;

impl BranchReport {
    pub fn to_json<T: Serialize>(value: &T, pretty: bool) -> Result<String, GitError> {
        let s = if pretty {
            serde_json::to_string_pretty(value)?
        } else {
            serde_json::to_string(value)?
        };
        Ok(s)
    }

    pub fn list_text(report: &BranchListReport) -> String {
        let mut out = String::new();
        for b in &report.branches {
            let marker = if b.current { "*" } else { " " };
            let remote = if b.is_remote { " remote" } else { "" };
            let policy = if b.is_remote {
                String::new()
            } else if b.has_config {
                format!(" [{}]", b.policy)
            } else if b.config_error.is_some() {
                " [invalid]".to_string()
            } else {
                String::new()
            };
            let files = if b.is_remote {
                String::new()
            } else {
                format!(" ({} files)", b.files)
            };
            out.push_str(&format!(
                "{marker} {}{remote}{policy}{files}\n",
                sanitize_terminal_text(&b.name)
            ));
        }
        out
    }

    pub fn view_text(view: &BranchViewReport) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Branch: {}\n",
            sanitize_terminal_text(&view.branch)
        ));
        if let Some(commit) = &view.commit {
            out.push_str(&format!("Commit: {commit}\n"));
        }
        out.push_str(&format!("Policy: {}\n", view.policy));
        if let Some(name) = &view.policy_name {
            out.push_str(&format!("Policy name: {}\n", sanitize_terminal_text(name)));
        }
        out.push_str(&format!("Config: {}/{}\n", view.branch, view.config_path));
        if let Some(err) = &view.config_error {
            out.push_str(&format!("Config error: {}\n", sanitize_terminal_text(err)));
        }
        if let Some(cfg) = &view.config {
            if !cfg.paths.include.is_empty() {
                out.push_str("Include:\n");
                for p in &cfg.paths.include {
                    out.push_str(&format!("  {}\n", sanitize_terminal_text(p)));
                }
            }
            if !cfg.paths.exclude.is_empty() {
                out.push_str("Exclude:\n");
                for p in &cfg.paths.exclude {
                    out.push_str(&format!("  {}\n", sanitize_terminal_text(p)));
                }
            }
        }
        out.push_str(&format!(
            "Files: {} total ({} allowed, {} disallowed)\n",
            view.files.len(),
            view.allowed.len(),
            view.disallowed.len()
        ));
        if !view.disallowed.is_empty() {
            out.push_str("Disallowed:\n");
            for f in &view.disallowed {
                out.push_str(&format!("  {}\n", sanitize_terminal_text(f)));
            }
        }
        out
    }

    pub fn diff_text(diff: &BranchDiffReport) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Branch diff: {} -> {}\n",
            sanitize_terminal_text(&diff.source),
            sanitize_terminal_text(&diff.target)
        ));
        out.push_str(&format!(
            "Source policy: {}\nTarget policy: {}\n",
            diff.source_policy.as_deref().unwrap_or("none"),
            diff.target_policy.as_deref().unwrap_or("none")
        ));
        if !diff.source_only_patterns.is_empty() {
            out.push_str(&format!(
                "Include only in source: {}\n",
                diff.source_only_patterns.join(", ")
            ));
        }
        if !diff.target_only_patterns.is_empty() {
            out.push_str(&format!(
                "Include only in target: {}\n",
                diff.target_only_patterns.join(", ")
            ));
        }
        out.push_str(&format!(
            "Only in source ({}):\n",
            diff.only_in_source.len()
        ));
        for f in &diff.only_in_source {
            out.push_str(&format!("  + {}\n", sanitize_terminal_text(f)));
        }
        out.push_str(&format!(
            "Only in target ({}):\n",
            diff.only_in_target.len()
        ));
        for f in &diff.only_in_target {
            out.push_str(&format!("  - {}\n", sanitize_terminal_text(f)));
        }
        out.push_str(&format!("Modified ({}):\n", diff.modified.len()));
        for f in &diff.modified {
            out.push_str(&format!("  ~ {}\n", sanitize_terminal_text(f)));
        }
        out.push_str(&format!("Same: {}\n", diff.same));
        if !diff.source_disallowed.is_empty() {
            out.push_str(&format!(
                "Disallowed in source by its policy: {}\n",
                diff.source_disallowed.len()
            ));
        }
        if !diff.target_disallowed.is_empty() {
            out.push_str(&format!(
                "Disallowed in target by its policy: {}\n",
                diff.target_disallowed.len()
            ));
        }
        out
    }

    pub fn validation_text(report: &ValidationReport) -> String {
        let mut out = String::new();
        match &report.branch {
            Some(b) => out.push_str(&format!("Validation: {}\n", sanitize_terminal_text(b))),
            None => out.push_str("Validation: all branches with a policy\n"),
        }
        out.push_str(&format!("Valid: {}\n", report.valid));
        for e in &report.errors {
            out.push_str(&format!("Error: {}\n", sanitize_terminal_text(e)));
        }
        for w in &report.warnings {
            out.push_str(&format!("Warning: {}\n", sanitize_terminal_text(w)));
        }
        for b in &report.branches {
            out.push_str(&format!(
                "Branch {}: policy={} allowed={} disallowed={} valid={}\n",
                sanitize_terminal_text(&b.branch),
                b.policy,
                b.allowed_files,
                b.disallowed_files.len(),
                b.valid
            ));
        }
        out
    }

    pub fn plan_text(plan: &SyncPlan) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Branch synchronization: {} -> {}\n",
            sanitize_terminal_text(&plan.source),
            sanitize_terminal_text(&plan.target)
        ));
        out.push_str(&format!(
            "Target policy: {}\n",
            sanitize_terminal_text(&plan.target_policy_path)
        ));
        out.push_str("Files to preserve:\n");
        for p in &plan.preserve_patterns {
            out.push_str(&format!("  {}\n", sanitize_terminal_text(p)));
        }
        if !plan.exclude_patterns.is_empty() {
            out.push_str("Exclude patterns:\n");
            for p in &plan.exclude_patterns {
                out.push_str(&format!("  {}\n", sanitize_terminal_text(p)));
            }
        }
        if !plan.additions.is_empty() {
            out.push_str(&format!("Files to add ({}):\n", plan.additions.len()));
            for op in &plan.additions {
                out.push_str(&format!("  + {}\n", sanitize_terminal_text(&op.path)));
            }
        }
        if !plan.modifications.is_empty() {
            out.push_str(&format!(
                "Files to modify ({}):\n",
                plan.modifications.len()
            ));
            for op in &plan.modifications {
                out.push_str(&format!("  ~ {}\n", sanitize_terminal_text(&op.path)));
            }
        }
        out.push_str("Files to remove:\n");
        if plan.removals.is_empty() {
            out.push_str("  (none)\n");
        } else {
            for p in &plan.removed_paths {
                out.push_str(&format!("  {}\n", sanitize_terminal_text(p)));
            }
            out.push_str("Removed files (full list):\n");
            for op in &plan.removals {
                out.push_str(&format!("  - {}\n", sanitize_terminal_text(&op.path)));
            }
        }
        if !plan.conflicts.is_empty() {
            out.push_str(&format!("Conflicts ({}):\n", plan.conflicts.len()));
            for c in &plan.conflicts {
                out.push_str(&format!(
                    "  [{}] {}: {}\n",
                    c.kind,
                    sanitize_terminal_text(&c.path),
                    sanitize_terminal_text(&c.message)
                ));
            }
        }
        out.push_str(&format!(
            "Summary:\n  Preserved:  {} files\n  Added:      {} files\n  Modified:   {} files\n  Removed:    {} files\n  Conflicts:  {}\n",
            plan.preserved.len(),
            plan.additions.len(),
            plan.modifications.len(),
            plan.removals.len(),
            plan.conflicts.len()
        ));
        out
    }

    pub fn result_text(result: &SyncResult) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Branch synchronization applied: {} -> {}\n",
            sanitize_terminal_text(&result.source),
            sanitize_terminal_text(&result.target)
        ));
        out.push_str(&format!("Added: {}\n", result.added.len()));
        for p in &result.added {
            out.push_str(&format!("  + {}\n", sanitize_terminal_text(p)));
        }
        out.push_str(&format!("Modified: {}\n", result.modified.len()));
        for p in &result.modified {
            out.push_str(&format!("  ~ {}\n", sanitize_terminal_text(p)));
        }
        out.push_str(&format!("Removed: {}\n", result.removed.len()));
        for p in &result.removed {
            out.push_str(&format!("  - {}\n", sanitize_terminal_text(p)));
        }
        if !result.skipped.is_empty() {
            out.push_str(&format!("Skipped: {}\n", result.skipped.len()));
            for p in &result.skipped {
                out.push_str(&format!("  ! {}\n", sanitize_terminal_text(p)));
            }
        }
        if let Some(id) = &result.backup_id {
            out.push_str(&format!("Backup: {id}\n"));
            if let Some(path) = &result.backup_path {
                out.push_str(&format!("Backup file: {path}\n"));
            }
        }
        for w in &result.warnings {
            out.push_str(&format!("Warning: {}\n", sanitize_terminal_text(w)));
        }
        out
    }

    pub fn restore_text(report: &RestoreReport) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Restore backup {} (branch {}){}\n",
            report.backup_id,
            sanitize_terminal_text(&report.branch),
            if report.dry_run { " [dry-run]" } else { "" }
        ));
        out.push_str(&format!("Restored: {}\n", report.restored.len()));
        for p in &report.restored {
            out.push_str(&format!("  + {}\n", sanitize_terminal_text(p)));
        }
        if !report.skipped.is_empty() {
            out.push_str(&format!("Skipped: {}\n", report.skipped.len()));
        }
        out
    }

    pub fn backups_text(records: &[BackupRecord]) -> String {
        let mut out = String::new();
        for r in records {
            out.push_str(&format!(
                "{} {} -> {} ({} files{})\n",
                r.id,
                sanitize_terminal_text(&r.source),
                sanitize_terminal_text(&r.target),
                r.files.len(),
                if r.restored { ", restored" } else { "" }
            ));
        }
        if out.is_empty() {
            out.push_str("No backups.\n");
        }
        out
    }

    pub fn config_text(branch: &str, text: &str) -> String {
        format!("{branch}/{BRANCH_CONFIG_PATH}\n{text}")
    }
}
