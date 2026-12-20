//! `project.dependencies` — dependency list (Cargo / npm / Python) plus an
//! optional workspace-member graph and cycle detection.
//!
//! Manifest parsing is regex MVP in P3; a proper TOML parser is deferred.

use std::collections::HashMap;
use std::sync::OnceLock;

use petgraph::algo::tarjan_scc;
use petgraph::graph::DiGraph;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::security::WorkspaceSecurity;

use super::error::ProjectError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DepKind {
    #[default]
    Auto,
    Rust,
    Node,
    Python,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ProjectDependenciesOptions {
    pub path: String,
    pub kind: DepKind,
    pub with_graph: bool,
    pub with_cycles: bool,
}

impl Default for ProjectDependenciesOptions {
    fn default() -> Self {
        Self {
            path: ".".to_string(),
            kind: DepKind::Auto,
            with_graph: false,
            with_cycles: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Dependency {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DepGraphEdge {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DepGraph {
    pub nodes: Vec<String>,
    pub edges: Vec<DepGraphEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDependenciesReport {
    pub kind: String,
    pub manifest: String,
    pub dependencies: Vec<Dependency>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph: Option<DepGraph>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub cycles: Vec<Vec<String>>,
}

pub fn dependencies(
    ctx: &ToolContext,
    options: ProjectDependenciesOptions,
) -> Result<ProjectDependenciesReport, ProjectError> {
    let root = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !root.is_dir() {
        return Err(ProjectError::NotADirectory(options.path.clone()));
    }

    let (kind_str, manifest, deps) = match options.kind {
        DepKind::Rust => parse_rust(&root)?,
        DepKind::Node => parse_node(&root)?,
        DepKind::Python => parse_python(&root)?,
        DepKind::Auto => {
            if root.join("Cargo.toml").is_file() {
                parse_rust(&root)?
            } else if root.join("package.json").is_file() {
                parse_node(&root)?
            } else if root.join("pyproject.toml").is_file()
                || root.join("requirements.txt").is_file()
            {
                parse_python(&root)?
            } else {
                return Err(ProjectError::InvalidArgument(
                    "no Cargo.toml / package.json / pyproject.toml found".into(),
                ));
            }
        }
    };

    let (graph, cycles) = if options.with_graph || options.with_cycles {
        build_graph(&root, &kind_str)?
    } else {
        (None, Vec::new())
    };

    Ok(ProjectDependenciesReport {
        kind: kind_str,
        manifest,
        dependencies: deps,
        graph: if options.with_graph { graph } else { None },
        cycles: if options.with_cycles {
            cycles
        } else {
            Vec::new()
        },
    })
}

pub fn format_text(report: &ProjectDependenciesReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("Kind: {}\n", report.kind));
    out.push_str(&format!("Manifest: {}\n", report.manifest));
    out.push_str("Dependencies:\n");
    if report.dependencies.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for d in &report.dependencies {
            match &d.version {
                Some(v) => out.push_str(&format!("  {} = {} ({})\n", d.name, v, d.kind)),
                None => out.push_str(&format!("  {} ({})\n", d.name, d.kind)),
            }
        }
    }
    if let Some(g) = &report.graph {
        out.push_str(&format!(
            "Graph: {} nodes, {} edges\n",
            g.nodes.len(),
            g.edges.len()
        ));
    }
    if !report.cycles.is_empty() {
        out.push_str("Cycles:\n");
        for c in &report.cycles {
            out.push_str(&format!("  {}\n", c.join(" -> ")));
        }
    }
    out
}

fn parse_rust(root: &std::path::Path) -> Result<(String, String, Vec<Dependency>), ProjectError> {
    let manifest = "Cargo.toml".to_string();
    let content = std::fs::read_to_string(root.join("Cargo.toml"))?;
    let mut deps: Vec<Dependency> = Vec::new();
    static SECTION_RE: OnceLock<Regex> = OnceLock::new();
    static DEP_LINE_RE: OnceLock<Regex> = OnceLock::new();
    let section_re = SECTION_RE.get_or_init(|| {
        Regex::new(
            r"(?m)^\[(dependencies|dev-dependencies|build-dependencies|workspace\.dependencies)\]\s*$",
        )
        .expect("valid Cargo.toml section regex")
    });
    let dep_line_re = DEP_LINE_RE.get_or_init(|| {
        Regex::new(r"^\s*([A-Za-z0-9_-]+)\s*=\s*(.*)$").expect("valid dep line regex")
    });

    let mut current_section: Option<String> = None;
    for raw in content.lines() {
        let line = raw.trim_end();
        if let Some(cap) = section_re.captures(line) {
            current_section = cap.get(1).map(|m| m.as_str().to_string());
            continue;
        }
        if line.starts_with('[') {
            current_section = None;
            continue;
        }
        let Some(section) = current_section.as_deref() else {
            continue;
        };
        let Some(cap) = dep_line_re.captures(line) else {
            continue;
        };
        let name = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let value = cap
            .get(2)
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        let version = extract_rust_version(&value);
        let kind = match section {
            "dependencies" | "workspace.dependencies" => "normal",
            "dev-dependencies" => "dev",
            "build-dependencies" => "build",
            _ => "normal",
        };
        deps.push(Dependency {
            name,
            version,
            kind: kind.to_string(),
        });
    }
    deps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(("rust".to_string(), manifest, deps))
}

fn extract_rust_version(value: &str) -> Option<String> {
    if let Some(stripped) = value.strip_prefix('"') {
        if let Some(end) = stripped.find('"') {
            return Some(stripped[..end].to_string());
        }
    }
    if value.starts_with('{') {
        if let Some(pos) = value.find("version") {
            let rest = &value[pos + "version".len()..];
            if let Some(eq) = rest.find('=') {
                let after = rest[eq + 1..].trim_start();
                if let Some(stripped) = after.strip_prefix('"') {
                    if let Some(end) = stripped.find('"') {
                        return Some(stripped[..end].to_string());
                    }
                }
            }
        }
    }
    None
}

fn parse_node(root: &std::path::Path) -> Result<(String, String, Vec<Dependency>), ProjectError> {
    let manifest = "package.json".to_string();
    let content = std::fs::read_to_string(root.join("package.json"))?;
    let v: serde_json::Value = serde_json::from_str(&content)?;
    let mut deps: Vec<Dependency> = Vec::new();
    for (kind, field) in [
        ("normal", "dependencies"),
        ("dev", "devDependencies"),
        ("peer", "peerDependencies"),
        ("optional", "optionalDependencies"),
    ] {
        if let Some(obj) = v.get(field).and_then(|x| x.as_object()) {
            for (name, ver) in obj {
                deps.push(Dependency {
                    name: name.clone(),
                    version: ver.as_str().map(|s| s.to_string()),
                    kind: kind.to_string(),
                });
            }
        }
    }
    deps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(("node".to_string(), manifest, deps))
}

fn parse_python(root: &std::path::Path) -> Result<(String, String, Vec<Dependency>), ProjectError> {
    if root.join("pyproject.toml").is_file() {
        let content = std::fs::read_to_string(root.join("pyproject.toml"))?;
        static DEP_RE: OnceLock<Regex> = OnceLock::new();
        let dep_re = DEP_RE.get_or_init(|| {
            Regex::new(r#"^\s*"([^"=<>!~ ]+)\s*(?:[=<>!~][^\"]*)?"\s*,?\s*$"#)
                .expect("valid pyproject dependency regex")
        });
        let mut deps = Vec::new();
        let mut in_deps = false;
        for raw in content.lines() {
            let line = raw.trim();
            if line.starts_with("dependencies") && line.contains('[') {
                in_deps = !line.contains(']');
                continue;
            }
            if in_deps {
                if line.starts_with(']') {
                    in_deps = false;
                    continue;
                }
                if let Some(cap) = dep_re.captures(line) {
                    let name = cap
                        .get(1)
                        .map(|m| m.as_str().to_string())
                        .unwrap_or_default();
                    if !name.is_empty() {
                        deps.push(Dependency {
                            name,
                            version: None,
                            kind: "normal".to_string(),
                        });
                    }
                }
            }
        }
        deps.sort_by(|a, b| a.name.cmp(&b.name));
        return Ok(("python".to_string(), "pyproject.toml".to_string(), deps));
    }
    let content = std::fs::read_to_string(root.join("requirements.txt"))?;
    let mut deps = Vec::new();
    for raw in content.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (name, version) = split_python_requirement(line);
        if name.is_empty() {
            continue;
        }
        deps.push(Dependency {
            name,
            version,
            kind: "normal".to_string(),
        });
    }
    deps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(("python".to_string(), "requirements.txt".to_string(), deps))
}

fn split_python_requirement(line: &str) -> (String, Option<String>) {
    let op = ["==", ">=", "<=", "~=", "!=", ">", "<"];
    for o in op {
        if let Some(pos) = line.find(o) {
            let name = line[..pos].trim().to_string();
            let ver = line[pos + o.len()..].trim().to_string();
            return (name, if ver.is_empty() { None } else { Some(ver) });
        }
    }
    (line.trim().to_string(), None)
}

fn build_graph(
    root: &std::path::Path,
    kind: &str,
) -> Result<(Option<DepGraph>, Vec<Vec<String>>), ProjectError> {
    if kind != "rust" {
        return Ok((None, Vec::new()));
    }
    let cargo = root.join("Cargo.toml");
    if !cargo.is_file() {
        return Ok((None, Vec::new()));
    }
    let content = std::fs::read_to_string(&cargo)?;
    let members = parse_workspace_members(&content)?;
    if members.is_empty() {
        return Ok((None, Vec::new()));
    }

    let mut name_by_member: HashMap<String, String> = HashMap::new();
    for m in &members {
        if let Ok(child) = std::fs::read_to_string(root.join(m).join("Cargo.toml")) {
            if let Some(name) = extract_package_name(&child) {
                name_by_member.insert(name, m.clone());
            }
        }
    }

    let mut edges: Vec<DepGraphEdge> = Vec::new();
    let mut nodes: Vec<String> = Vec::new();
    let mut idx: HashMap<String, petgraph::graph::NodeIndex> = HashMap::new();
    let mut graph: DiGraph<String, ()> = DiGraph::new();

    for m in &members {
        let Some(name) = name_by_member
            .iter()
            .find(|(_, v)| *v == m)
            .map(|(k, _)| k.clone())
        else {
            continue;
        };
        let child = std::fs::read_to_string(root.join(m).join("Cargo.toml"))?;
        let deps = extract_rust_dep_names(&child)?;
        if !idx.contains_key(&name) {
            let n = graph.add_node(name.clone());
            idx.insert(name.clone(), n);
            nodes.push(name.clone());
        }
        let from_idx = idx[&name];
        for dep in deps {
            if !name_by_member.contains_key(&dep) {
                continue;
            }
            if !idx.contains_key(&dep) {
                let n = graph.add_node(dep.clone());
                idx.insert(dep.clone(), n);
                nodes.push(dep.clone());
            }
            let to_idx = idx[&dep];
            if graph.find_edge(from_idx, to_idx).is_none() {
                graph.add_edge(from_idx, to_idx, ());
                edges.push(DepGraphEdge {
                    from: name.clone(),
                    to: dep.clone(),
                });
            }
        }
    }

    let sccs = tarjan_scc(&graph);
    let mut cycles: Vec<Vec<String>> = Vec::new();
    for scc in sccs {
        if scc.len() > 1 {
            let mut names: Vec<String> = scc.into_iter().map(|i| graph[i].clone()).collect();
            names.sort();
            cycles.push(names);
        }
    }

    nodes.sort();
    edges.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.to.cmp(&b.to)));
    Ok((Some(DepGraph { nodes, edges }), cycles))
}

fn parse_workspace_members(content: &str) -> Result<Vec<String>, ProjectError> {
    static RE: OnceLock<Regex> = OnceLock::new();
    static ITEM_RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?s)\[workspace\]\s*(?:[^\[]*?)\bmembers\s*=\s*\[([^\]]*)\]")
            .expect("valid workspace members regex")
    });
    let Some(cap) = re.captures(content) else {
        return Ok(Vec::new());
    };
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or_default();
    let item_re =
        ITEM_RE.get_or_init(|| Regex::new(r#""([^"]+)""#).expect("valid member item regex"));
    let mut out: Vec<String> = Vec::new();
    for m in item_re.captures_iter(body) {
        if let Some(g) = m.get(1) {
            out.push(g.as_str().to_string());
        }
    }
    Ok(out)
}

fn extract_package_name(content: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r#"(?m)^\s*name\s*=\s*"([^"]+)""#).expect("valid package name regex")
    });
    re.captures(content)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

fn extract_rust_dep_names(content: &str) -> Result<Vec<String>, ProjectError> {
    static SECTION_RE: OnceLock<Regex> = OnceLock::new();
    static DEP_LINE_RE: OnceLock<Regex> = OnceLock::new();
    let section_re = SECTION_RE.get_or_init(|| {
        Regex::new(r"(?m)^\[(?:dev-|build-)?dependencies\]\s*$").expect("valid deps section regex")
    });
    let dep_line_re = DEP_LINE_RE
        .get_or_init(|| Regex::new(r"^\s*([A-Za-z0-9_-]+)\s*=").expect("valid deps line regex"));
    let mut out: Vec<String> = Vec::new();
    let mut in_deps = false;
    for raw in content.lines() {
        let line = raw.trim_end();
        if section_re.is_match(line) {
            in_deps = true;
            continue;
        }
        if line.starts_with('[') {
            in_deps = false;
            continue;
        }
        if !in_deps {
            continue;
        }
        if let Some(cap) = dep_line_re.captures(line) {
            if let Some(name) = cap.get(1) {
                out.push(name.as_str().to_string());
            }
        }
    }
    Ok(out)
}
