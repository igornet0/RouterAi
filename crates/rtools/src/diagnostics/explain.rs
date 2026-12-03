//! `diagnostics.explain` — source context + containing symbol for a line.

use serde::{Deserialize, Serialize};

use crate::context::ToolContext;
use crate::search::symbols::{search_symbols, SearchSymbolsOptions};
use crate::security::WorkspaceSecurity;

use super::error::DiagError;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiagExplainOptions {
    pub path: String,
    pub line: u64,
    pub context_lines: u64,
}

impl Default for DiagExplainOptions {
    fn default() -> Self {
        Self {
            path: String::new(),
            line: 1,
            context_lines: 5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainingSymbol {
    pub kind: String,
    pub name: String,
    pub line: u64,
    pub method: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagExplainReport {
    pub path: String,
    pub line: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub context_before: Vec<String>,
    pub context_after: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub containing_symbol: Option<ContainingSymbol>,
    pub related_errors: Vec<serde_json::Value>,
}

pub fn diag_explain(
    ctx: &ToolContext,
    options: DiagExplainOptions,
) -> Result<DiagExplainReport, DiagError> {
    if options.path.is_empty() {
        return Err(DiagError::InvalidArgument("path is required".into()));
    }
    let abs = WorkspaceSecurity::resolve_existing(ctx, &options.path)?;
    if !abs.is_file() {
        return Err(DiagError::InvalidArgument(format!(
            "not a file: {}",
            options.path
        )));
    }
    let content = std::fs::read_to_string(&abs)?;
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len() as u64;
    if options.line == 0 || options.line > total {
        return Err(DiagError::InvalidArgument(format!(
            "line {} out of range 1..={total}",
            options.line
        )));
    }
    let idx = (options.line - 1) as usize;
    let ctx_n = options.context_lines as usize;

    let before_start = idx.saturating_sub(ctx_n);
    let context_before: Vec<String> = lines[before_start..idx]
        .iter()
        .map(|s| s.to_string())
        .collect();

    let after_end = (idx + 1 + ctx_n).min(lines.len());
    let context_after: Vec<String> = lines[idx + 1..after_end]
        .iter()
        .map(|s| s.to_string())
        .collect();

    let symbol_opts = SearchSymbolsOptions {
        path: ".".to_string(),
        ..Default::default()
    };
    let containing_symbol = match search_symbols(ctx, symbol_opts) {
        Ok(rep) => {
            let mut best: Option<ContainingSymbol> = None;
            for s in rep.symbols {
                if s.path == options.path
                    && s.line <= options.line
                    && best.as_ref().map(|b| s.line > b.line).unwrap_or(true)
                {
                    best = Some(ContainingSymbol {
                        kind: s.kind,
                        name: s.name,
                        line: s.line,
                        method: "regex".to_string(),
                    });
                }
            }
            best
        }
        Err(_) => None,
    };

    Ok(DiagExplainReport {
        path: options.path,
        line: options.line,
        code: None,
        context_before,
        context_after,
        containing_symbol,
        related_errors: Vec::new(),
    })
}

pub fn format_text(report: &DiagExplainReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}:{}\n", report.path, report.line));
    if let Some(s) = &report.containing_symbol {
        out.push_str(&format!(
            "symbol: {} {} (line {}, method {})\n",
            s.kind, s.name, s.line, s.method
        ));
    }
    for l in &report.context_before {
        out.push_str(&format!("  {l}\n"));
    }
    out.push_str("> (target line)\n");
    for l in &report.context_after {
        out.push_str(&format!("  {l}\n"));
    }
    out
}

pub fn format_json(report: &DiagExplainReport, pretty: bool) -> Result<String, DiagError> {
    let s = if pretty {
        serde_json::to_string_pretty(report)?
    } else {
        serde_json::to_string(report)?
    };
    Ok(s)
}
