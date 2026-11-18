//! `project.detect` — detect project kinds, frameworks, build systems.
//!
//! Marker detection is deterministic and does NOT respect `.gitignore`:
//! manifests are frequently ignored and must still be found.

use std::path::Path;

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::ProjectError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectDetectOptions {
    pub path: String,
    pub max_depth: u64,
}

impl Default for ProjectDetectOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            max_depth: 2,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectKind {
    pub kind: String,
    pub manifest: String,
    pub root: String,
    pub confidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameworkInfo {
    pub name: String,
    pub from: String,
    pub confidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectDetectReport {
    pub kinds: Vec<ProjectKind>,
    pub frameworks: Vec<FrameworkInfo>,
    pub build_systems: Vec<String>,
    pub entry_points: Vec<String>,
    pub test_infra: Vec<String>,
    pub lint_tools: Vec<String>,
    pub format_tools: Vec<String>,
}

pub fn detect(
    ctx: &ToolContext,
    options: ProjectDetectOptions,
) -> Result<ProjectDetectReport, ProjectError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(ProjectError::NotADirectory(options.path.clone()));
    }

    let mut report = ProjectDetectReport::default();
    let max_depth = options.max_depth.max(1) as usize;

    let mut manifests: Vec<(String, String)> = Vec::new();
    for entry in WalkDir::new(&root)
        .max_depth(max_depth)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = match name.as_str() {
            "Cargo.toml" => Some("rust"),
            "package.json" => Some("node"),
            "pyproject.toml" | "setup.py" | "requirements.txt" => Some("python"),
            "go.mod" => Some("go"),
            "pom.xml" | "build.gradle" | "build.gradle.kts" => Some("java"),
            "composer.json" => Some("php"),
            _ => None,
        };
        if let Some(k) = kind {
            let rel = rel_path(ctx, entry.path());
            manifests.push((k.to_string(), rel));
        }
    }

    for (kind, manifest) in &manifests {
        report.kinds.push(ProjectKind {
            kind: kind.clone(),
            manifest: manifest.clone(),
            root: ".".to_string(),
            confidence: "high".to_string(),
        });
    }

    if report.kinds.iter().any(|k| k.kind == "rust") {
        report.build_systems.push("cargo".to_string());
        report.test_infra.push("cargo test".to_string());
        report.lint_tools.push("clippy".to_string());
        report.format_tools.push("rustfmt".to_string());
        detect_rust_frameworks(ctx, &manifests, &mut report)?;
        if root.join("src/main.rs").is_file() {
            report.entry_points.push("src/main.rs".to_string());
        }
    }
    if report.kinds.iter().any(|k| k.kind == "node") {
        report.build_systems.push("npm".to_string());
        report.test_infra.push("npm test".to_string());
        report.lint_tools.push("eslint".to_string());
        report.format_tools.push("prettier".to_string());
        detect_node_frameworks(ctx, &manifests, &mut report)?;
        for cand in ["src/index.ts", "src/index.js", "index.js"] {
            if root.join(cand).is_file() {
                report.entry_points.push(cand.to_string());
            }
        }
    }
    if report.kinds.iter().any(|k| k.kind == "python") {
        report.build_systems.push("pip".to_string());
        report.test_infra.push("pytest".to_string());
        report.lint_tools.push("ruff".to_string());
        report.format_tools.push("ruff".to_string());
        for cand in ["main.py", "app.py", "src/main.py"] {
            if root.join(cand).is_file() {
                report.entry_points.push(cand.to_string());
            }
        }
    }

    Ok(report)
}

pub fn format_text(report: &ProjectDetectReport) -> String {
    let mut out = String::new();
    out.push_str("Project kinds:\n");
    if report.kinds.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for k in &report.kinds {
            out.push_str(&format!(
                "  {}: {} (root: {}, confidence: {})\n",
                k.kind, k.manifest, k.root, k.confidence
            ));
        }
    }
    if !report.frameworks.is_empty() {
        out.push_str("Frameworks:\n");
        for f in &report.frameworks {
            out.push_str(&format!(
                "  {} (from {}, {})\n",
                f.name, f.from, f.confidence
            ));
        }
    }
    if !report.build_systems.is_empty() {
        out.push_str(&format!(
            "Build systems: {}\n",
            report.build_systems.join(", ")
        ));
    }
    if !report.entry_points.is_empty() {
        out.push_str(&format!(
            "Entry points: {}\n",
            report.entry_points.join(", ")
        ));
    }
    if !report.test_infra.is_empty() {
        out.push_str(&format!("Test infra: {}\n", report.test_infra.join(", ")));
    }
    if !report.lint_tools.is_empty() {
        out.push_str(&format!("Lint tools: {}\n", report.lint_tools.join(", ")));
    }
    if !report.format_tools.is_empty() {
        out.push_str(&format!(
            "Format tools: {}\n",
            report.format_tools.join(", ")
        ));
    }
    out
}

fn detect_rust_frameworks(
    ctx: &ToolContext,
    manifests: &[(String, String)],
    report: &mut ProjectDetectReport,
) -> Result<(), ProjectError> {
    const KNOWN: &[&str] = &[
        "axum",
        "actix-web",
        "rocket",
        "warp",
        "tonic",
        "tokio",
        "async-std",
        "hyper",
        "leptos",
        "yew",
        "dioxus",
        "diesel",
        "sqlx",
    ];
    for (kind, manifest) in manifests {
        if kind != "rust" {
            continue;
        }
        let abs = ctx.workspace().join(manifest);
        let content = match std::fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(_) => continue,
        };
        for fw in KNOWN {
            if content.contains(&format!("{fw} "))
                || content.contains(&format!("{fw}="))
                || content.contains(&format!("\"{fw}\""))
            {
                report.frameworks.push(FrameworkInfo {
                    name: (*fw).to_string(),
                    from: manifest.clone(),
                    confidence: "medium".to_string(),
                });
            }
        }
    }
    Ok(())
}

fn detect_node_frameworks(
    ctx: &ToolContext,
    manifests: &[(String, String)],
    report: &mut ProjectDetectReport,
) -> Result<(), ProjectError> {
    const KNOWN: &[&str] = &[
        "react",
        "vue",
        "svelte",
        "next",
        "nuxt",
        "express",
        "fastify",
        "koa",
        "nestjs",
        "@nestjs/core",
        "vite",
        "webpack",
    ];
    for (kind, manifest) in manifests {
        if kind != "node" {
            continue;
        }
        let abs = ctx.workspace().join(manifest);
        let content = match std::fs::read_to_string(&abs) {
            Ok(s) => s,
            Err(_) => continue,
        };
        for fw in KNOWN {
            if content.contains(&format!("\"{fw}\"")) {
                report.frameworks.push(FrameworkInfo {
                    name: (*fw).to_string(),
                    from: manifest.clone(),
                    confidence: "high".to_string(),
                });
            }
        }
    }
    Ok(())
}

fn rel_path(ctx: &ToolContext, abs: &Path) -> String {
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
