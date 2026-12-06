//! `diagnostics.health` — factual project health report.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::DiagError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiagHealthOptions {
    pub path: String,
}

impl Default for DiagHealthOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHealth {
    pub is_repo: bool,
    pub clean: bool,
    pub dirty_files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepsHealth {
    pub count: u64,
    pub outdated: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastChecks {
    pub build: Option<String>,
    pub test: Option<String>,
    pub lint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagHealthReport {
    pub config_files: serde_json::Value,
    /// Supported `--format` values per subcommand (e.g. `tree` → text/json/csv/ndjson).
    /// Additive; `#[serde(default)]` keeps existing consumers working.
    #[serde(default)]
    pub formats: serde_json::Value,
    pub structure_ok: bool,
    pub git: GitHealth,
    pub has_tests: bool,
    pub has_ci: bool,
    pub dependencies: DepsHealth,
    pub last_checks: LastChecks,
}

pub fn diag_health(
    ctx: &ToolContext,
    options: DiagHealthOptions,
) -> Result<DiagHealthReport, DiagError> {
    let path = if options.path.is_empty() {
        ".".to_string()
    } else {
        options.path.clone()
    };
    let root = WorkspaceSecurity::resolve_existing(ctx, &path)?;

    let mut cfg = serde_json::Map::new();
    for name in [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "setup.py",
        "rustfmt.toml",
        "clippy.toml",
        "Makefile",
    ] {
        cfg.insert(
            name.to_string(),
            serde_json::json!(root.join(name).is_file()),
        );
    }
    let config_files = serde_json::Value::Object(cfg);

    let structure_ok = (root.join("Cargo.toml").is_file() && root.join("src").is_dir())
        || root.join("package.json").is_file()
        || root.join("pyproject.toml").is_file()
        || root.join("setup.py").is_file();

    let has_tests = root.join("tests").is_dir()
        || root.join("test").is_dir()
        || std::fs::read_dir(&root)
            .map(|rd| {
                rd.flatten().any(|e| {
                    let name = e.file_name();
                    let n = name.to_string_lossy();
                    n.ends_with("_test.rs") || n.ends_with("_test.py")
                })
            })
            .unwrap_or(false);

    let has_ci = root.join(".github/workflows").is_dir()
        || root.join(".gitlab-ci.yml").is_file()
        || root.join(".circleci").is_dir();

    let is_repo = root.join(".git").exists();
    let git = GitHealth {
        is_repo,
        clean: !is_repo,
        dirty_files: 0,
    };

    let mut dep_count: u64 = 0;
    if let Ok(text) = std::fs::read_to_string(root.join("Cargo.toml")) {
        let mut in_deps = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("[dependencies]")
                || t.starts_with("[dev-dependencies]")
                || t.starts_with("[build-dependencies]")
            {
                in_deps = true;
                continue;
            }
            if t.starts_with('[') {
                in_deps = false;
                continue;
            }
            if in_deps && !t.is_empty() && !t.starts_with('#') && t.contains('=') {
                dep_count += 1;
            }
        }
    }

    Ok(DiagHealthReport {
        config_files,
        formats: supported_formats(),
        structure_ok,
        git,
        has_tests,
        has_ci,
        dependencies: DepsHealth {
            count: dep_count,
            outdated: "unknown".to_string(),
        },
        last_checks: LastChecks {
            build: None,
            test: None,
            lint: None,
        },
    })
}

/// Static table of supported `--format` values per subcommand.
/// Kept in sync manually with `cli::validate_format` (text|json|csv|ndjson).
/// Agent-side consumers use this to discover what a given subcommand will accept.
fn supported_formats() -> serde_json::Value {
    let entries: &[(&str, &[&str])] = &[
        ("tree", &["text", "json", "csv", "ndjson"]),
        ("project scan", &["text", "json", "csv", "ndjson"]),
        ("fs read", &["text", "json"]),
        ("fs list", &["text", "json"]),
        ("fs write", &["text", "json"]),
        ("fs patch", &["text", "json"]),
        ("fs delete", &["text", "json"]),
        ("search text", &["text", "json"]),
        ("search files", &["text", "json"]),
        ("search symbols", &["text", "json"]),
        ("search references", &["text", "json"]),
        ("code diff", &["text", "json"]),
        ("code analyze", &["text", "json"]),
        ("code lint", &["text", "json"]),
        ("code format", &["text", "json"]),
        ("exec command", &["text", "json"]),
        ("exec build", &["text", "json"]),
        ("exec test", &["text", "json"]),
        ("exec check", &["text", "json"]),
        ("git status", &["text", "json"]),
        ("git diff", &["text", "json"]),
        ("git log", &["text", "json"]),
        ("git blame", &["text", "json"]),
        ("git branch", &["text", "json"]),
        ("git changes", &["text", "json"]),
        ("git commit", &["text", "json"]),
        ("project stats", &["text", "json"]),
        ("project anomalies", &["text", "json"]),
        ("project detect", &["text", "json"]),
        ("project structure", &["text", "json"]),
        ("project dependencies", &["text", "json"]),
        ("diagnostics errors", &["text", "json"]),
        ("diagnostics explain", &["text", "json"]),
        ("diagnostics health", &["text", "json"]),
    ];
    let mut map = serde_json::Map::with_capacity(entries.len());
    for (sub, fmts) in entries {
        map.insert(sub.to_string(), serde_json::json!(fmts));
    }
    serde_json::Value::Object(map)
}

pub fn format_text(report: &DiagHealthReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("structure_ok: {}\n", report.structure_ok));
    out.push_str(&format!("has_tests: {}\n", report.has_tests));
    out.push_str(&format!("has_ci: {}\n", report.has_ci));
    out.push_str(&format!("git.is_repo: {}\n", report.git.is_repo));
    out.push_str(&format!("git.clean: {}\n", report.git.clean));
    out.push_str(&format!("deps.count: {}\n", report.dependencies.count));
    let formats_count = report.formats.as_object().map(|m| m.len()).unwrap_or(0);
    out.push_str(&format!("formats.domains: {formats_count}\n"));
    out
}

pub fn format_json(report: &DiagHealthReport, pretty: bool) -> Result<String, DiagError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
