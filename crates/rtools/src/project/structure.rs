//! `project.structure` — bucket directories by role; optional Rust `mod` graph.

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::ProjectError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectStructureOptions {
    pub path: String,
    pub max_depth: u64,
    pub rust_modules: bool,
}

impl Default for ProjectStructureOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            max_depth: 3,
            rust_modules: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectStructureBuckets {
    pub source: Vec<String>,
    pub tests: Vec<String>,
    pub docs: Vec<String>,
    pub config: Vec<String>,
    pub ci: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectStructureCounts {
    pub source: u64,
    pub tests: u64,
    pub docs: u64,
    pub config: u64,
    pub ci: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustModDecl {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub is_pub: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RustModuleFile {
    pub path: String,
    pub mods: Vec<RustModDecl>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectStructureReport {
    pub root: String,
    pub buckets: ProjectStructureBuckets,
    pub counts: ProjectStructureCounts,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rust_modules: Vec<RustModuleFile>,
}

pub fn structure(
    ctx: &ToolContext,
    options: ProjectStructureOptions,
) -> Result<ProjectStructureReport, ProjectError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(ProjectError::NotADirectory(options.path.clone()));
    }

    let mut report = ProjectStructureReport {
        root: ".".to_string(),
        ..Default::default()
    };

    let max_depth = options.max_depth.max(1) as usize;
    for entry in walkdir::WalkDir::new(&root)
        .min_depth(1)
        .max_depth(max_depth)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        let rel = rel_path(ctx, entry.path());
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = entry.file_type().is_dir();

        if let Some(bucket) = classify(&name, is_dir) {
            match bucket {
                Bucket::Source => report.buckets.source.push(rel),
                Bucket::Tests => report.buckets.tests.push(rel),
                Bucket::Docs => report.buckets.docs.push(rel),
                Bucket::Config => report.buckets.config.push(rel),
                Bucket::Ci => report.buckets.ci.push(rel),
            }
        }
    }

    report.counts.source = report.buckets.source.len() as u64;
    report.counts.tests = report.buckets.tests.len() as u64;
    report.counts.docs = report.buckets.docs.len() as u64;
    report.counts.config = report.buckets.config.len() as u64;
    report.counts.ci = report.buckets.ci.len() as u64;

    if options.rust_modules {
        report.rust_modules = collect_rust_modules(ctx, &root)?;
    }

    Ok(report)
}

pub fn format_text(report: &ProjectStructureReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("Root: {}\n", report.root));
    out.push_str(&format!("Source: {}\n", report.buckets.source.join(", ")));
    out.push_str(&format!("Tests:  {}\n", report.buckets.tests.join(", ")));
    out.push_str(&format!("Docs:   {}\n", report.buckets.docs.join(", ")));
    out.push_str(&format!("Config: {}\n", report.buckets.config.join(", ")));
    out.push_str(&format!("CI:     {}\n", report.buckets.ci.join(", ")));
    if !report.rust_modules.is_empty() {
        out.push_str("Rust modules:\n");
        for m in &report.rust_modules {
            out.push_str(&format!("  {}\n", m.path));
            for d in &m.mods {
                let vis = if d.is_pub { "pub " } else { "" };
                match &d.path {
                    Some(p) => out.push_str(&format!("    {}mod {} -> {}\n", vis, d.name, p)),
                    None => out.push_str(&format!("    {}mod {}\n", vis, d.name)),
                }
            }
        }
    }
    out
}

enum Bucket {
    Source,
    Tests,
    Docs,
    Config,
    Ci,
}

fn classify(name: &str, is_dir: bool) -> Option<Bucket> {
    match name {
        ".github" if is_dir => Some(Bucket::Ci),
        "src" | "lib" if is_dir => Some(Bucket::Source),
        "tests" | "test" if is_dir => Some(Bucket::Tests),
        "docs" | "doc" if is_dir => Some(Bucket::Docs),
        _ => {
            if is_dir {
                return None;
            }
            if matches!(
                name,
                "Cargo.toml"
                    | "Cargo.lock"
                    | "package.json"
                    | "package-lock.json"
                    | "pnpm-lock.yaml"
                    | "yarn.lock"
                    | "pyproject.toml"
                    | "setup.py"
                    | "requirements.txt"
                    | "go.mod"
                    | "go.sum"
                    | "Makefile"
                    | "Dockerfile"
                    | ".gitignore"
            ) {
                return Some(Bucket::Config);
            }
            if name == "README.md" || name == "README" || name == "LICENSE" {
                return Some(Bucket::Docs);
            }
            None
        }
    }
}

fn collect_rust_modules(
    ctx: &ToolContext,
    root: &std::path::Path,
) -> Result<Vec<RustModuleFile>, ProjectError> {
    let mut mod_re = Regex::new(r"(?m)^\s*(pub\s+)?mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")?;
    let mut out: Vec<RustModuleFile> = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .max_depth(6)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let is_mod_file = name == "mod.rs"
            || name == "lib.rs"
            || name == "main.rs"
            || entry.path().extension().and_then(|e| e.to_str()) == Some("rs");
        if !is_mod_file {
            continue;
        }
        let content = match std::fs::read_to_string(entry.path()) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let mut mods: Vec<RustModDecl> = Vec::new();
        for cap in mod_re.captures_iter(&content) {
            let is_pub = cap.get(1).is_some();
            let mod_name = cap
                .get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            if mod_name.is_empty() {
                continue;
            }
            let parent = entry
                .path()
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            let mod_rel = parent
                .join(format!("{mod_name}.rs"))
                .strip_prefix(ctx.workspace())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .ok();
            let mod_dir = parent
                .join(&mod_name)
                .join("mod.rs")
                .strip_prefix(ctx.workspace())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .ok();
            let path = if let Some(mr) = mod_rel {
                if ctx.workspace().join(&mr).is_file() {
                    Some(mr)
                } else {
                    mod_dir
                }
            } else {
                mod_dir
            };
            mods.push(RustModDecl {
                name: mod_name,
                path,
                is_pub,
            });
        }
        if !mods.is_empty() {
            mods.sort_by(|a, b| a.name.cmp(&b.name));
            out.push(RustModuleFile {
                path: rel_path(ctx, entry.path()),
                mods,
            });
        }
    }
    let _ = &mut mod_re;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn rel_path(ctx: &ToolContext, abs: &std::path::Path) -> String {
    abs.strip_prefix(ctx.workspace())
        .map(|p| {
            if p.as_os_str().is_empty() {
                ".".to_string()
            } else {
                p.to_string_lossy().replace('\\', "/")
            }
        })
        .unwrap_or_else(|_| abs.to_string_lossy().replace('\\', "/"))
}
