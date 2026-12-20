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

    // BUG-12 / FEATURE-11: look at the root and nested manifests/tests (bounded
    // depth, manifest dirs and `tests/` dirs are not descended into) so a
    // cargo/npm workspace root is not reported as structureless.
    let (structure_ok, has_tests) = detect_structure_and_tests(&root);

    let has_ci = root.join(".github/workflows").is_dir()
        || root.join(".gitlab-ci.yml").is_file()
        || root.join(".circleci").is_dir();

    let git = git_health(&root);

    // BUG-12: count dependencies across the root manifest and nested crate
    // manifests (bounded) instead of only the root Cargo.toml.
    let dep_count: u64 = if root.join("Cargo.toml").is_file() {
        collect_cargo_manifests(root.as_path(), 0)
            .iter()
            .filter_map(|m| std::fs::read_to_string(m).ok())
            .map(|text| count_cargo_deps(&text))
            .sum()
    } else {
        count_non_cargo_deps(root.as_path())
    };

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

/// Inspect the Git state of `root` (BUG-11).
///
/// * Not a Git repository → `is_repo = false`, `clean = false`, `dirty_files = 0`
///   (a non-repository is not "clean").
/// * Repository (discovered upward from `root`, so a sub-directory of a repo
///   is reported as a repository too) → `clean` is `true` only when the index
///   has no staged/unstaged/untracked/conflicted changes; `dirty_files` is the
///   number of paths reported by `git2` status. Untracked files count as
///   dirty (consistent with `git status --porcelain`).
/// * If the repository cannot be opened/read, `is_repo = true`, `clean = false`
///   (fail-closed: never report clean when the state is unknown).
///
/// Maximum recursion depth for the health detectors.
const HEALTH_MAX_DEPTH: usize = 3;
/// Bound on directories visited so a huge workspace stays fast.
const HEALTH_MAX_DIRS: usize = 256;

/// Walk `root` (bounded depth, skipping hidden dirs, `target`, `node_modules`
/// and VCS dirs) and return `(structure_ok, has_tests)`.
fn detect_structure_and_tests(root: &std::path::Path) -> (bool, bool) {
    let root_ok = (root.join("Cargo.toml").is_file() && root.join("src").is_dir())
        || root.join("package.json").is_file()
        || root.join("pyproject.toml").is_file()
        || root.join("setup.py").is_file();
    let root_tests =
        root.join("tests").is_dir() || root.join("test").is_dir() || dir_has_test_files(root);
    if root_ok && root_tests {
        return (true, true);
    }
    let mut structure_ok = root_ok;
    let mut has_tests = root_tests;
    let mut visited_dirs = 0usize;
    let mut stack: Vec<(std::path::PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > HEALTH_MAX_DEPTH || visited_dirs >= HEALTH_MAX_DIRS {
            continue;
        }
        visited_dirs += 1;
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let n = name.to_string_lossy();
            // Never descend into hidden dirs, build output, or VCS metadata.
            if n.starts_with('.') || n == "target" || n == "node_modules" {
                continue;
            }
            if !has_tests && (n == "tests" || n == "test") {
                has_tests = true;
            }
            if !has_tests && dir_has_test_files(&path) {
                has_tests = true;
            }
            // A nested project: manifest + src (rust) or package.json / python manifest.
            if !structure_ok {
                let is_rust_crate = path.join("Cargo.toml").is_file() && path.join("src").is_dir();
                let is_other = path.join("package.json").is_file()
                    || path.join("pyproject.toml").is_file()
                    || path.join("setup.py").is_file();
                if is_rust_crate || is_other {
                    structure_ok = true;
                }
            }
            stack.push((path, depth + 1));
        }
    }
    (structure_ok, has_tests)
}

fn dir_has_test_files(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten().any(|e| {
                let name = e.file_name();
                let n = name.to_string_lossy();
                n.ends_with("_test.rs") || n.ends_with("_test.py")
            })
        })
        .unwrap_or(false)
}

/// Collect Cargo manifests in `dir` and nested crate directories up to
/// [`HEALTH_MAX_DEPTH`]. The root manifest is included when present.
fn collect_cargo_manifests(dir: &std::path::Path, depth: usize) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<(std::path::PathBuf, usize)> =
        vec![(dir.to_path_buf(), depth.min(HEALTH_MAX_DEPTH))];
    let mut visited = 0usize;
    while let Some((cur, d)) = stack.pop() {
        if visited >= HEALTH_MAX_DIRS {
            break;
        }
        visited += 1;
        let manifest = cur.join("Cargo.toml");
        if manifest.is_file() {
            out.push(manifest);
        }
        if d >= HEALTH_MAX_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let n = name.to_string_lossy();
            if n.starts_with('.') || n == "target" || n == "node_modules" {
                continue;
            }
            stack.push((entry.path(), d + 1));
        }
    }
    out
}

/// Count dependency lines in `[dependencies]`, `[dev-dependencies]`,
/// `[build-dependencies]` and `[workspace.dependencies]` sections.
fn count_cargo_deps(text: &str) -> u64 {
    let mut in_deps = false;
    let mut count = 0u64;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("[dependencies]")
            || t.starts_with("[dev-dependencies]")
            || t.starts_with("[build-dependencies]")
            || t.starts_with("[workspace.dependencies]")
        {
            in_deps = true;
            continue;
        }
        if t.starts_with('[') {
            in_deps = false;
            continue;
        }
        if in_deps && !t.is_empty() && !t.starts_with('#') && t.contains('=') {
            count += 1;
        }
    }
    count
}

/// Fallback dependency count for npm and Python projects (root manifest only):
/// counts keys in `dependencies`/`devDependencies` (package.json) or entries in
/// `[project.dependencies]` / `[tool.poetry.dependencies]` (pyproject.toml).
fn count_non_cargo_deps(root: &std::path::Path) -> u64 {
    let mut count = 0u64;
    if let Ok(text) = std::fs::read_to_string(root.join("package.json")) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
            for key in ["dependencies", "devDependencies", "peerDependencies"] {
                if let Some(obj) = v.get(key).and_then(|d| d.as_object()) {
                    count += obj.len() as u64;
                }
            }
        }
    } else if let Ok(text) = std::fs::read_to_string(root.join("pyproject.toml")) {
        let mut in_deps = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                in_deps = t == "[project.dependencies]" || t == "[tool.poetry.dependencies]";
                continue;
            }
            if in_deps && !t.is_empty() && !t.starts_with('#') && t.contains('=') {
                count += 1;
            }
        }
    }
    count
}

fn git_health(root: &std::path::Path) -> GitHealth {
    if root.join(".git").exists() {
        return match git2::Repository::open(root) {
            Ok(repo) => git_health_repo(&repo),
            Err(_) => GitHealth {
                is_repo: true,
                clean: false,
                dirty_files: 0,
            },
        };
    }
    // A sub-directory of a work tree still belongs to a repository.
    match git2::Repository::discover(root) {
        Ok(repo) if repo.workdir().is_some() => git_health_repo(&repo),
        _ => GitHealth {
            is_repo: false,
            clean: false,
            dirty_files: 0,
        },
    }
}

fn git_health_repo(repo: &git2::Repository) -> GitHealth {
    let mut opts = git2::StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false);
    match repo.statuses(Some(&mut opts)) {
        Ok(statuses) => {
            let dirty_files = statuses.len() as u64;
            GitHealth {
                is_repo: true,
                clean: dirty_files == 0,
                dirty_files,
            }
        }
        Err(_) => GitHealth {
            is_repo: true,
            clean: false,
            dirty_files: 0,
        },
    }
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
