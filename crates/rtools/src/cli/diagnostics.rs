//! `rtools diagnostics` subcommands.

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::{validate_format, CommonArgs};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;
use crate::diagnostics::errors::{diag_errors, DiagErrorsOptions};
use crate::diagnostics::explain::{diag_explain, DiagExplainOptions};
use crate::diagnostics::health::{diag_health, DiagHealthOptions};

#[derive(Debug, Subcommand)]
pub enum DiagnosticsCmd {
    /// Normalize errors from cargo check / clippy / ruff / eslint.
    Errors(DiagErrorsArgs),
    /// Context around a file:line with containing symbol.
    Explain(DiagExplainArgs),
    /// Structural and configuration health.
    Health(DiagHealthArgs),
}

pub fn run(cmd: DiagnosticsCmd) -> ExitCode {
    match cmd {
        DiagnosticsCmd::Errors(a) => errors_cmd(a),
        DiagnosticsCmd::Explain(a) => explain_cmd(a),
        DiagnosticsCmd::Health(a) => health_cmd(a),
    }
}

#[derive(Debug, Args)]
pub struct DiagErrorsArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long = "source", value_name = "SRC")]
    pub sources: Vec<String>,
    #[arg(long, default_value_t = 300)]
    pub timeout_seconds: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn errors_cmd(args: DiagErrorsArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = DiagErrorsOptions {
        path: args.path,
        sources: if args.sources.is_empty() {
            vec!["build".into(), "test".into(), "lint".into()]
        } else {
            args.sources
        },
        timeout_seconds: args.timeout_seconds,
    };
    let report = match diag_errors(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::diagnostics::errors::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::diagnostics::errors::format_json(&report, args.common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `diagnostics errors`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct DiagExplainArgs {
    pub path: String,
    pub line: u64,
    #[arg(long, default_value_t = 5)]
    pub context_lines: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn explain_cmd(args: DiagExplainArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = DiagExplainOptions {
        path: args.path,
        line: args.line,
        context_lines: args.context_lines,
    };
    let report = match diag_explain(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::diagnostics::explain::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::diagnostics::explain::format_json(&report, args.common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `diagnostics explain`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct DiagHealthArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn health_cmd(args: DiagHealthArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = DiagHealthOptions { path: args.path };
    let report = match diag_health(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::diagnostics::health::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::diagnostics::health::format_json(&report, args.common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `diagnostics health`");
            }
            ExitCode::from(2)
        }
    }
}
