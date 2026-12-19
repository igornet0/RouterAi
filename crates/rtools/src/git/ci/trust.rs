//! Trust checks for `.github/ci.toml`.
//!
//! Stage commands are shell commands executed in the repository work tree.
//! A `.github/ci.toml` that is **not** part of the checked-out branch (for
//! example after `rtools git merge dev main` when `dev` brings its own
//! `.github/ci.toml`) comes from an untrusted branch: its commands must not
//! run without explicit consent.
//!
//! * The config is trusted when its exact content matches the blob committed
//!   on the currently checked-out branch (`HEAD`).
//! * When the config is modified in the working tree, untracked, or on a
//!   detached HEAD, it is untrusted: the runner refuses to execute any stage
//!   unless the user explicitly consents:
//!   - `--yes` — consent for this invocation only;
//!   - `--trust` — consent for this invocation and a persistent grant bound
//!     to the exact config content (sha256 fingerprint) in
//!     `.rtools/ci/trust/<sha256>.json`, valid while the file is unchanged;
//!   - interactive TTY: type `yes` at the prompt.
//! * The fingerprint binds a grant to the reviewed content: changing the
//!   config invalidates the grant.
//! * `list` and `plan` never execute anything, so they work without consent
//!   (they report the trust state).

use std::path::PathBuf;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::git::branch::RepoHandle;
use crate::git::error::GitError;

use super::config::CI_TRUST_DIR;
use super::engine::{config_fingerprint, config_matches_head, current_head, LoadedCiConfig};

/// Trust state of the loaded `.github/ci.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrustState {
    /// No `.github/ci.toml` (built-in defaults) — trusted.
    NoConfig,
    /// The working-tree `.github/ci.toml` is identical to the blob committed
    /// on the checked-out branch — trusted.
    Trusted,
    /// The config differs from the checked-out branch (modified, untracked,
    /// or on a detached HEAD) — requires explicit consent.
    Untrusted,
    /// Untrusted, but a persistent grant exists for this exact content
    /// (`rtools git ci --trust`).
    Granted,
}

impl TrustState {
    pub fn as_str(self) -> &'static str {
        match self {
            TrustState::NoConfig => "no-config",
            TrustState::Trusted => "trusted",
            TrustState::Untrusted => "untrusted",
            TrustState::Granted => "granted",
        }
    }

    /// Whether stage commands may be executed without further consent.
    pub fn is_allowed(self) -> bool {
        matches!(
            self,
            TrustState::NoConfig | TrustState::Trusted | TrustState::Granted
        )
    }
}

/// Result of inspecting the config's trust.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustCheck {
    pub state: TrustState,
    /// sha256 of the raw config content (`None` without a config file).
    pub fingerprint: Option<String>,
    /// Branch whose committed config was compared (`None` — detached HEAD).
    pub branch: Option<String>,
    /// Human-readable explanation of the state.
    pub reason: String,
    /// Trust directory (`.rtools/ci/trust`).
    pub trust_dir: String,
}

/// Persistent grant record stored in `.rtools/ci/trust/<fingerprint>.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustGrant {
    pub fingerprint: String,
    pub granted_at: String,
    pub branch: Option<String>,
    pub config_path: String,
}

fn trust_dir(repo: &RepoHandle) -> PathBuf {
    repo.toplevel.join(CI_TRUST_DIR)
}

fn grant_path(repo: &RepoHandle, fingerprint: &str) -> PathBuf {
    trust_dir(repo).join(format!("{fingerprint}.json"))
}

/// Whether a persistent grant exists for the exact config content.
pub fn has_grant(repo: &RepoHandle, fingerprint: &str) -> bool {
    grant_path(repo, fingerprint).is_file()
}

/// Persist a trust grant for the exact config content.
pub fn record_grant(
    repo: &RepoHandle,
    fingerprint: &str,
    branch: Option<&str>,
) -> Result<PathBuf, GitError> {
    let dir = trust_dir(repo);
    std::fs::create_dir_all(&dir)?;
    let grant = TrustGrant {
        fingerprint: fingerprint.to_string(),
        granted_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        branch: branch.map(|b| b.to_string()),
        config_path: super::config::GITHUB_CI_CONFIG_PATH.to_string(),
    };
    let path = grant_path(repo, fingerprint);
    let tmp = dir.join(format!("{fingerprint}.json.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(&grant)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Remove a persistent grant (used when the config changes).
pub fn remove_grant(repo: &RepoHandle, fingerprint: &str) -> bool {
    std::fs::remove_file(grant_path(repo, fingerprint)).is_ok()
}

/// Inspect the trust state of the loaded config.
pub fn check_trust(repo: &RepoHandle, loaded: &LoadedCiConfig) -> TrustCheck {
    let trust_dir_str = trust_dir(repo).to_string_lossy().into_owned();
    let (branch, _commit) = current_head(repo);
    let Some(raw) = loaded.raw_text.as_deref() else {
        return TrustCheck {
            state: TrustState::NoConfig,
            fingerprint: None,
            branch,
            reason: format!(
                "{} not present: built-in default stages are used",
                super::config::GITHUB_CI_CONFIG_PATH
            ),
            trust_dir: trust_dir_str,
        };
    };
    let fingerprint = config_fingerprint(raw);
    if config_matches_head(repo, raw) {
        return TrustCheck {
            state: TrustState::Trusted,
            fingerprint: Some(fingerprint),
            branch,
            reason: format!(
                "{} matches the checked-out branch",
                super::config::GITHUB_CI_CONFIG_PATH
            ),
            trust_dir: trust_dir_str,
        };
    }
    if has_grant(repo, &fingerprint) {
        return TrustCheck {
            state: TrustState::Granted,
            fingerprint: Some(fingerprint),
            branch,
            reason: format!(
                "{} differs from the checked-out branch but this exact content was trusted earlier (--trust)",
                super::config::GITHUB_CI_CONFIG_PATH
            ),
            trust_dir: trust_dir_str,
        };
    }
    let reason = match &branch {
        Some(b) => format!(
            "{} differs from the version committed on branch {b} (it was modified in the working tree, is untracked, or came from another branch such as a merge); its commands are not executed without explicit consent (--yes, --trust or an interactive confirmation)",
            super::config::GITHUB_CI_CONFIG_PATH
        ),
        None => format!(
            "{} is used on a detached HEAD (no branch to trust it against); its commands are not executed without explicit consent (--yes, --trust or an interactive confirmation)",
            super::config::GITHUB_CI_CONFIG_PATH
        ),
    };
    TrustCheck {
        state: TrustState::Untrusted,
        fingerprint: Some(fingerprint),
        branch,
        reason,
        trust_dir: trust_dir_str,
    }
}

/// Resolve whether execution is allowed: returns `Ok(())` when the config is
/// trusted/granted or the caller consented (`--yes`/`--trust`); otherwise
/// `Err(PermissionDenied)` with an explanation.
///
/// `consent` is `Some(Consent)` when the user explicitly agreed for this
/// invocation. `record` is true when the consent should also be persisted
/// (`--trust`).
pub fn ensure_execution_allowed(
    repo: &RepoHandle,
    check: &TrustCheck,
    consent: bool,
    record: bool,
) -> Result<(), GitError> {
    if check.state.is_allowed() {
        return Ok(());
    }
    if consent {
        if record {
            if let Some(fp) = &check.fingerprint {
                record_grant(repo, fp, check.branch.as_deref())?;
            }
        }
        return Ok(());
    }
    Err(GitError::PermissionDenied(check.reason.clone()))
}
