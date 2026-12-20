//! `.github/ci.toml` — local CI configuration for `rtools git ci`.
//!
//! ```toml
//! [ci]
//! version = 1
//! fail_fast = false
//!
//! [ci.environment]
//! offline = false
//!
//! [stages.format]
//! enabled = true
//! command = "cargo fmt --all -- --check"
//!
//! [stages.clippy]
//! enabled = true
//! command = "cargo clippy --workspace --all-targets -- -D warnings"
//! depends_on = ["check"]
//!
//! [stages.custom]
//! enabled = true
//! command = "echo custom"
//! ```
//!
//! The file is parsed with the same conventions as `.github/branch.toml`:
//! `[ci].version` is mandatory and must be `1`, unknown fields are ignored
//! with a warning, malformed TOML / invalid stage names / missing or empty
//! `command` are errors (`InvalidArgument`, exit 2).
//!
//! Built-in stages (when not listed in `[stages]` the defaults apply):
//!
//! | stage      | command                                               | depends on |
//! |------------|-------------------------------------------------------|------------|
//! | `format`   | `cargo fmt --all -- --check`                          |            |
//! | `check`    | `cargo check --workspace --all-targets`               |            |
//! | `clippy`   | `cargo clippy --workspace --all-targets -- -D warnings` | `check`  |
//! | `test`     | `cargo test --workspace --no-fail-fast`               |            |
//! | `docs`     | `cargo doc --workspace --no-deps`                     |            |
//! | `security` | `cargo audit` (disabled by default; skipped when `cargo-audit` is not installed) | |
//!
//! `custom` is a user-defined stage: it exists only when `[stages.custom]` is
//! listed in `.github/ci.toml` (its `command` is required).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::git::error::GitError;

/// Path of the CI configuration relative to the repository root.
pub const GITHUB_CI_CONFIG_PATH: &str = ".github/ci.toml";

/// Directory (relative to the repository root) where run history is stored.
pub const CI_HISTORY_DIR: &str = ".rtools/ci/runs";

/// Directory (relative to the repository root) with the temporary trust
/// grants for untrusted `.github/ci.toml` configurations.
pub const CI_TRUST_DIR: &str = ".rtools/ci/trust";

/// Supported format version of `.github/ci.toml`.
pub const SUPPORTED_CI_FORMAT_VERSION: u32 = 1;

/// Warning prefix for ignored unknown fields (same convention as
/// `.github/branch.toml`).
pub const UNKNOWN_FIELD_WARNING_PREFIX: &str = "unknown field";

/// Maximum length of a stage command (sanity limit for configuration files).
pub const MAX_COMMAND_LEN: usize = 4096;

/// Default Cargo target directory used by the stages when `CARGO_TARGET_DIR`
/// is not already set (keeps `target/` out of the working tree when the
/// repository does not ignore it).
pub const DEFAULT_TARGET_DIR: &str = ".rtools/ci/target";

/// A built-in stage definition.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct BuiltinStage {
    pub name: &'static str,
    pub title: &'static str,
    pub command: &'static str,
    pub enabled: bool,
    pub depends_on: &'static [&'static str],
    /// Description shown by `rtools git ci list`.
    pub description: &'static str,
}

/// Built-in stages in their default order. `custom` is not built-in.
pub const BUILTIN_STAGES: &[BuiltinStage] = &[
    BuiltinStage {
        name: "format",
        title: "Format",
        command: "cargo fmt --all -- --check",
        enabled: true,
        depends_on: &[],
        description: "Check code formatting with rustfmt",
    },
    BuiltinStage {
        name: "check",
        title: "Check",
        command: "cargo check --workspace --all-targets",
        enabled: true,
        depends_on: &[],
        description: "Type-check the workspace and all targets",
    },
    BuiltinStage {
        name: "clippy",
        title: "Clippy",
        command: "cargo clippy --workspace --all-targets -- -D warnings",
        enabled: true,
        depends_on: &["check"],
        description: "Run Clippy lints and deny warnings",
    },
    BuiltinStage {
        name: "test",
        title: "Tests",
        command: "cargo test --workspace --no-fail-fast",
        enabled: true,
        depends_on: &[],
        description: "Run the workspace test suite",
    },
    BuiltinStage {
        name: "docs",
        title: "Docs",
        command: "cargo doc --workspace --no-deps",
        enabled: true,
        depends_on: &[],
        description: "Build the workspace documentation",
    },
    BuiltinStage {
        name: "security",
        title: "Security",
        command: "cargo audit",
        enabled: false,
        depends_on: &[],
        description: "Audit Cargo dependencies with cargo-audit (skipped when not installed)",
    },
];

/// Name of the user-defined stage (must be listed in `[stages.custom]`).
pub const CUSTOM_STAGE: &str = "custom";

/// `[ci]` settings section.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiSettings {
    pub version: u32,
    /// Stop the run after the first failed stage.
    pub fail_fast: bool,
    /// Per-stage wall-clock timeout in seconds (default
    /// `DEFAULT_STAGE_TIMEOUT_SECONDS`; `0` is rejected). A stage that runs
    /// longer is killed together with its process tree (BUG-08).
    #[serde(default = "default_stage_timeout")]
    pub stage_timeout_seconds: u64,
}

/// Default per-stage timeout: 10 minutes.
pub const DEFAULT_STAGE_TIMEOUT_SECONDS: u64 = 600;

fn default_stage_timeout() -> u64 {
    DEFAULT_STAGE_TIMEOUT_SECONDS
}

/// `[ci.environment]` section.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CiEnvironment {
    /// Run Cargo in offline mode (`CARGO_NET_OFFLINE=true`).
    pub offline: bool,
}

/// One `[stages.<name>]` entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StageConfig {
    pub name: String,
    pub enabled: bool,
    pub command: String,
    /// Stage names this stage depends on.
    pub depends_on: Vec<String>,
    /// User-defined stage (`custom`) rather than a built-in one.
    pub custom: bool,
}

/// The parsed `.github/ci.toml` configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CiConfig {
    pub settings: CiSettings,
    pub environment: CiEnvironment,
    /// Stages in configuration order (built-in defaults overridden/added by
    /// `[stages.<name>]`; user-defined stages come last in file order).
    pub stages: Vec<StageConfig>,
    /// Non-fatal parse warnings (unknown fields).
    pub warnings: Vec<String>,
    /// True when the config came from `.github/ci.toml` rather than built-in
    /// defaults.
    pub from_file: bool,
}

/// Valid stage name: `[a-z][a-z0-9_-]*` (used as a directory/file name in the
/// run history and as a CLI selector).
pub fn is_safe_stage_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn validate_stage_name(name: &str) -> Result<(), GitError> {
    if !is_safe_stage_name(name) {
        return Err(GitError::InvalidArgument(format!(
            "invalid stage name {name:?} in {GITHUB_CI_CONFIG_PATH}: expected [a-z][a-z0-9_-]*"
        )));
    }
    Ok(())
}

fn builtin(name: &str) -> Option<&'static BuiltinStage> {
    BUILTIN_STAGES.iter().find(|s| s.name == name)
}

impl Default for CiConfig {
    fn default() -> Self {
        let stages = BUILTIN_STAGES
            .iter()
            .map(|b| StageConfig {
                name: b.name.to_string(),
                enabled: b.enabled,
                command: b.command.to_string(),
                depends_on: b.depends_on.iter().map(|s| s.to_string()).collect(),
                custom: false,
            })
            .collect();
        Self {
            settings: CiSettings {
                version: SUPPORTED_CI_FORMAT_VERSION,
                fail_fast: false,
                stage_timeout_seconds: DEFAULT_STAGE_TIMEOUT_SECONDS,
            },
            environment: CiEnvironment { offline: false },
            stages,
            warnings: Vec::new(),
            from_file: false,
        }
    }
}

impl CiConfig {
    /// Built-in defaults (no `.github/ci.toml`).
    pub fn builtin() -> Self {
        Self::default()
    }

    /// Parse a `.github/ci.toml` document strictly (drops warnings).
    pub fn parse(text: &str) -> Result<Self, GitError> {
        let (cfg, _warnings) = Self::parse_with_warnings(text)?;
        Ok(cfg)
    }

    /// Parse a document and return the config plus non-fatal warnings.
    ///
    /// Errors: malformed TOML, missing/unsupported `[ci].version`, a missing
    /// or non-string `[ci]` table, invalid stage names, missing/empty
    /// `command`, non-boolean `enabled`/`fail_fast`, dependencies on unknown
    /// stages or dependency cycles.
    pub fn parse_with_warnings(text: &str) -> Result<(Self, Vec<String>), GitError> {
        let raw: toml::Value = toml::from_str(text).map_err(|e| {
            GitError::InvalidArgument(format!("invalid {GITHUB_CI_CONFIG_PATH}: {e}"))
        })?;
        let Some(root) = raw.as_table() else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_CI_CONFIG_PATH}: document must be a table"
            )));
        };
        let mut warnings = Vec::new();

        // ---- [ci] ----
        let Some(ci_val) = root.get("ci") else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_CI_CONFIG_PATH}: missing [ci] section"
            )));
        };
        let Some(ci_tbl) = ci_val.as_table() else {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_CI_CONFIG_PATH}: [ci] must be a table"
            )));
        };
        for key in ci_tbl.keys() {
            if !matches!(
                key.as_str(),
                "version" | "fail_fast" | "environment" | "stage_timeout_seconds"
            ) {
                warnings.push(format!("{UNKNOWN_FIELD_WARNING_PREFIX} [ci].{key} ignored"));
            }
        }
        let version = match ci_tbl.get("version") {
            Some(toml::Value::Integer(v)) => *v,
            Some(_) => {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [ci].version must be an integer"
                )))
            }
            None => {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: missing [ci].version"
                )))
            }
        };
        if version != SUPPORTED_CI_FORMAT_VERSION as i64 {
            return Err(GitError::InvalidArgument(format!(
                "unsupported {GITHUB_CI_CONFIG_PATH} format version {version}: only version {SUPPORTED_CI_FORMAT_VERSION} is supported"
            )));
        }
        let fail_fast = match ci_tbl.get("fail_fast") {
            None => false,
            Some(toml::Value::Boolean(b)) => *b,
            Some(_) => {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [ci].fail_fast must be a boolean"
                )))
            }
        };
        let stage_timeout_seconds = match ci_tbl.get("stage_timeout_seconds") {
            None => DEFAULT_STAGE_TIMEOUT_SECONDS,
            Some(toml::Value::Integer(v)) if *v > 0 => *v as u64,
            Some(toml::Value::Integer(_)) => {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [ci].stage_timeout_seconds must be a positive integer"
                )))
            }
            Some(_) => {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [ci].stage_timeout_seconds must be an integer"
                )))
            }
        };
        let mut environment = CiEnvironment::default();
        if let Some(env_val) = ci_tbl.get("environment") {
            let Some(env_tbl) = env_val.as_table() else {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [ci.environment] must be a table"
                )));
            };
            for (key, val) in env_tbl {
                match key.as_str() {
                    "offline" => match val {
                        toml::Value::Boolean(b) => environment.offline = *b,
                        _ => {
                            return Err(GitError::InvalidArgument(format!(
                                "invalid {GITHUB_CI_CONFIG_PATH}: [ci.environment].offline must be a boolean"
                            )))
                        }
                    },
                    other => warnings.push(format!(
                        "{UNKNOWN_FIELD_WARNING_PREFIX} [ci.environment].{other} ignored"
                    )),
                }
            }
        }

        // ---- [stages.*] ----
        let mut overrides: BTreeMap<String, RawStage> = BTreeMap::new();
        let mut custom_order: Vec<String> = Vec::new();
        if let Some(stages_val) = root.get("stages") {
            let Some(stages_tbl) = stages_val.as_table() else {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages] must be a table"
                )));
            };
            for (name, val) in stages_tbl {
                validate_stage_name(name)?;
                let Some(tbl) = val.as_table() else {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}] must be a table"
                    )));
                };
                let mut raw = RawStage::default();
                for (key, v) in tbl {
                    match key.as_str() {
                        "enabled" => match v {
                            toml::Value::Boolean(b) => raw.enabled = Some(*b),
                            _ => {
                                return Err(GitError::InvalidArgument(format!(
                                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}].enabled must be a boolean"
                                )))
                            }
                        },
                        "command" => match v {
                            toml::Value::String(s) => raw.command = Some(s.clone()),
                            _ => {
                                return Err(GitError::InvalidArgument(format!(
                                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}].command must be a string"
                                )))
                            }
                        },
                        "depends_on" => match v {
                            toml::Value::Array(arr) => {
                                let mut deps = Vec::new();
                                for item in arr {
                                    match item {
                                        toml::Value::String(s) => deps.push(s.clone()),
                                        _ => {
                                            return Err(GitError::InvalidArgument(format!(
                                                "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}].depends_on must be an array of strings"
                                            )))
                                        }
                                    }
                                }
                                raw.depends_on = Some(deps);
                            }
                            _ => {
                                return Err(GitError::InvalidArgument(format!(
                                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}].depends_on must be an array of strings"
                                )))
                            }
                        },
                        "description" => {
                            if !v.is_str() {
                                return Err(GitError::InvalidArgument(format!(
                                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}].description must be a string"
                                )));
                            }
                        }
                        other => warnings.push(format!(
                            "{UNKNOWN_FIELD_WARNING_PREFIX} [stages.{name}].{other} ignored"
                        )),
                    }
                }
                if builtin(name).is_none() {
                    custom_order.push(name.clone());
                }
                overrides.insert(name.clone(), raw);
            }
        }
        for key in root.keys() {
            if !matches!(key.as_str(), "ci" | "stages") {
                warnings.push(format!("{UNKNOWN_FIELD_WARNING_PREFIX} [{key}] ignored"));
            }
        }

        // ---- assemble stages ----
        let mut stages: Vec<StageConfig> = Vec::new();
        for b in BUILTIN_STAGES {
            let mut stage = StageConfig {
                name: b.name.to_string(),
                enabled: b.enabled,
                command: b.command.to_string(),
                depends_on: b.depends_on.iter().map(|s| s.to_string()).collect(),
                custom: false,
            };
            if let Some(raw) = overrides.get(b.name) {
                if let Some(en) = raw.enabled {
                    stage.enabled = en;
                }
                if let Some(cmd) = &raw.command {
                    stage.command = cmd.clone();
                }
                if let Some(deps) = &raw.depends_on {
                    stage.depends_on = deps.clone();
                }
            }
            stages.push(stage);
        }
        for name in &custom_order {
            let raw = overrides.get(name).expect("custom stage is an override");
            let command = match &raw.command {
                Some(c) if !c.trim().is_empty() => c.clone(),
                _ => {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{name}].command is required for custom stages"
                    )))
                }
            };
            stages.push(StageConfig {
                name: name.clone(),
                enabled: raw.enabled.unwrap_or(true),
                command,
                depends_on: raw.depends_on.clone().unwrap_or_default(),
                custom: true,
            });
        }
        for stage in &stages {
            if stage.command.trim().is_empty() {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{}].command must not be empty",
                    stage.name
                )));
            }
            if stage.command.len() > MAX_COMMAND_LEN {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{}].command is too long (max {MAX_COMMAND_LEN} bytes)",
                    stage.name
                )));
            }
            if stage.command.contains('\0') {
                return Err(GitError::InvalidArgument(format!(
                    "invalid {GITHUB_CI_CONFIG_PATH}: [stages.{}].command contains a NUL byte",
                    stage.name
                )));
            }
            for dep in &stage.depends_on {
                if dep == &stage.name {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid {GITHUB_CI_CONFIG_PATH}: stage {} depends on itself",
                        stage.name
                    )));
                }
                if !stages.iter().any(|s| &s.name == dep) {
                    return Err(GitError::InvalidArgument(format!(
                        "invalid {GITHUB_CI_CONFIG_PATH}: stage {} depends on unknown stage {dep:?}",
                        stage.name
                    )));
                }
            }
        }
        // Dependency cycle check (Kahn's algorithm).
        if let Some(cycle) = find_cycle(&stages) {
            return Err(GitError::InvalidArgument(format!(
                "invalid {GITHUB_CI_CONFIG_PATH}: dependency cycle between stages: {}",
                cycle.join(" -> ")
            )));
        }

        let cfg = CiConfig {
            settings: CiSettings {
                version: version as u32,
                fail_fast,
                stage_timeout_seconds,
            },
            environment,
            stages,
            warnings: warnings.clone(),
            from_file: true,
        };
        Ok((cfg, warnings))
    }

    /// Look up a stage by name.
    pub fn stage(&self, name: &str) -> Option<&StageConfig> {
        self.stages.iter().find(|s| s.name == name)
    }

    /// Stage names in configuration order.
    pub fn stage_names(&self) -> Vec<&str> {
        self.stages.iter().map(|s| s.name.as_str()).collect()
    }

    /// Transitive dependency closure of the given stages, in configuration
    /// order (dependencies included; duplicates removed).
    pub fn dependency_closure(&self, names: &[String]) -> Result<Vec<String>, GitError> {
        let mut wanted = Vec::new();
        let mut stack: Vec<String> = names.to_vec();
        while let Some(name) = stack.pop() {
            if !wanted.contains(&name) {
                wanted.push(name.clone());
            }
            if let Some(stage) = self.stage(&name) {
                for dep in &stage.depends_on {
                    if !wanted.contains(dep) {
                        stack.push(dep.clone());
                    }
                }
            }
        }
        Ok(self
            .stages
            .iter()
            .filter(|s| wanted.contains(&s.name))
            .map(|s| s.name.clone())
            .collect())
    }

    /// Canonical TOML rendering (for `rtools git ci init`).
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        out.push_str("# Local CI configuration for `rtools git ci`.\n");
        out.push_str(&format!(
            "# Format version: {SUPPORTED_CI_FORMAT_VERSION}.\n\n"
        ));
        out.push_str("[ci]\n");
        out.push_str(&format!("version = {}\n", self.settings.version));
        out.push_str(&format!("fail_fast = {}\n", self.settings.fail_fast));
        out.push_str("\n[ci.environment]\n");
        out.push_str(&format!("offline = {}\n", self.environment.offline));
        for stage in &self.stages {
            out.push_str(&format!("\n[stages.{}]\n", stage.name));
            out.push_str(&format!("enabled = {}\n", stage.enabled));
            out.push_str(&format!("command = {}\n", toml_string(&stage.command)));
            if !stage.depends_on.is_empty() {
                let deps: Vec<String> = stage.depends_on.iter().map(|d| toml_string(d)).collect();
                out.push_str(&format!("depends_on = [{}]\n", deps.join(", ")));
            }
        }
        out
    }
}

#[derive(Debug, Default, Clone)]
struct RawStage {
    enabled: Option<bool>,
    command: Option<String>,
    depends_on: Option<Vec<String>>,
}

fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn find_cycle(stages: &[StageConfig]) -> Option<Vec<String>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        White,
        Grey,
        Black,
    }
    fn visit(
        name: &str,
        stages: &[StageConfig],
        marks: &mut BTreeMap<String, Mark>,
        stack: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        marks.insert(name.to_string(), Mark::Grey);
        stack.push(name.to_string());
        let stage = stages.iter().find(|s| s.name == name)?;
        for dep in &stage.depends_on {
            match marks.get(dep).copied().unwrap_or(Mark::White) {
                Mark::Grey => {
                    let mut cycle = stack.clone();
                    if let Some(pos) = cycle.iter().position(|s| s == dep) {
                        cycle.drain(..pos);
                    }
                    cycle.push(dep.clone());
                    return Some(cycle);
                }
                Mark::White => {
                    if let Some(c) = visit(dep, stages, marks, stack) {
                        return Some(c);
                    }
                }
                Mark::Black => {}
            }
        }
        stack.pop();
        marks.insert(name.to_string(), Mark::Black);
        None
    }
    let mut marks: BTreeMap<String, Mark> = BTreeMap::new();
    for s in stages {
        if marks.get(&s.name).copied().unwrap_or(Mark::White) == Mark::White {
            let mut stack = Vec::new();
            if let Some(cycle) = visit(&s.name, stages, &mut marks, &mut stack) {
                return Some(cycle);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
[ci]
version = 1
fail_fast = true

[ci.environment]
offline = true

[stages.format]
enabled = false
command = "echo fmt"

[stages.clippy]
depends_on = ["check", "test"]

[stages.custom]
enabled = true
command = "echo custom"

[stages.lint]
enabled = true
command = "echo lint"
depends_on = ["custom"]
"#;

    #[test]
    fn builtin_defaults_cover_required_stages() {
        let cfg = CiConfig::builtin();
        let names = cfg.stage_names();
        assert_eq!(
            names,
            vec!["format", "check", "clippy", "test", "docs", "security"]
        );
        assert!(cfg.stage("format").unwrap().enabled);
        assert!(cfg.stage("clippy").unwrap().depends_on == vec!["check".to_string()]);
        assert!(!cfg.stage("security").unwrap().enabled);
        assert!(!cfg.settings.fail_fast);
        assert!(!cfg.environment.offline);
        assert!(!cfg.from_file);
    }

    #[test]
    fn parse_overrides_and_custom_stages() {
        let (cfg, warnings) = CiConfig::parse_with_warnings(SAMPLE).unwrap();
        assert!(warnings.is_empty());
        assert!(cfg.from_file);
        assert!(cfg.settings.fail_fast);
        assert!(cfg.environment.offline);
        let format = cfg.stage("format").unwrap();
        assert!(!format.enabled);
        assert_eq!(format.command, "echo fmt");
        let clippy = cfg.stage("clippy").unwrap();
        assert_eq!(
            clippy.command,
            "cargo clippy --workspace --all-targets -- -D warnings"
        );
        assert_eq!(clippy.depends_on, vec!["check", "test"]);
        assert!(cfg.stage("custom").unwrap().custom);
        assert!(cfg.stage("lint").unwrap().custom);
        // custom stages are appended in file order after built-ins.
        assert_eq!(
            cfg.stage_names(),
            vec!["format", "check", "clippy", "test", "docs", "security", "custom", "lint"]
        );
    }

    #[test]
    fn unknown_fields_warn_but_are_ignored() {
        let text = r#"
[ci]
version = 1
mystery = 3

[ci.environment]
offline = false
extra = "x"

[stages.test]
enabled = true
command = "cargo test"
parallel = true

[other]
foo = 1
"#;
        let (cfg, warnings) = CiConfig::parse_with_warnings(text).unwrap();
        assert_eq!(cfg.stage("test").unwrap().command, "cargo test");
        assert!(warnings.iter().any(|w| w.contains("[ci].mystery")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("[ci.environment].extra")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("[stages.test].parallel")));
        assert!(warnings.iter().any(|w| w.contains("[other]")));
    }

    #[test]
    fn missing_or_wrong_version_is_an_error() {
        let err = CiConfig::parse("[ci]\nfail_fast = false\n").unwrap_err();
        assert!(err.to_string().contains("missing [ci].version"), "{err}");
        let err = CiConfig::parse("[ci]\nversion = 2\n").unwrap_err();
        assert!(err.to_string().contains("unsupported"), "{err}");
        let err = CiConfig::parse("stages = 1\n").unwrap_err();
        assert!(err.to_string().contains("missing [ci]"), "{err}");
        let err = CiConfig::parse("not toml = [").unwrap_err();
        assert!(err.to_string().contains("invalid .github/ci.toml"), "{err}");
    }

    #[test]
    fn invalid_stage_names_and_commands_are_errors() {
        let err =
            CiConfig::parse("[ci]\nversion = 1\n[stages.Bad]\ncommand = \"x\"\n").unwrap_err();
        assert!(err.to_string().contains("invalid stage name"), "{err}");
        let err =
            CiConfig::parse("[ci]\nversion = 1\n[stages.custom]\nenabled = true\n").unwrap_err();
        assert!(err.to_string().contains("command is required"), "{err}");
        let err =
            CiConfig::parse("[ci]\nversion = 1\n[stages.test]\ncommand = \"\"\n").unwrap_err();
        assert!(err.to_string().contains("must not be empty"), "{err}");
        let err = CiConfig::parse("[ci]\nversion = 1\n[stages.test]\ncommand = 5\n").unwrap_err();
        assert!(err.to_string().contains("must be a string"), "{err}");
    }

    #[test]
    fn dependency_validation_catches_unknown_and_cycles() {
        let err = CiConfig::parse("[ci]\nversion = 1\n[stages.test]\ndepends_on = [\"nope\"]\n")
            .unwrap_err();
        assert!(err.to_string().contains("unknown stage"), "{err}");
        let err = CiConfig::parse("[ci]\nversion = 1\n[stages.test]\ndepends_on = [\"test\"]\n")
            .unwrap_err();
        assert!(err.to_string().contains("depends on itself"), "{err}");
        let err = CiConfig::parse(
            "[ci]\nversion = 1\n[stages.format]\ndepends_on = [\"test\"]\n[stages.test]\ndepends_on = [\"format\"]\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("dependency cycle"), "{err}");
    }

    #[test]
    fn dependency_closure_includes_transitive_dependencies() {
        let cfg = CiConfig::builtin();
        let closure = cfg.dependency_closure(&["clippy".to_string()]).unwrap();
        assert_eq!(closure, vec!["check", "clippy"]);
        let closure = cfg
            .dependency_closure(&["test".to_string(), "clippy".to_string()])
            .unwrap();
        assert_eq!(closure, vec!["check", "clippy", "test"]);
    }

    #[test]
    fn toml_round_trip() {
        let cfg = CiConfig::builtin();
        let text = cfg.to_toml();
        let parsed = CiConfig::parse(&text).unwrap();
        assert_eq!(parsed.stage_names(), cfg.stage_names());
        assert_eq!(parsed.stage("clippy").unwrap().depends_on, vec!["check"]);
        assert_eq!(parsed.settings.fail_fast, cfg.settings.fail_fast);
    }
}
