//! `rtools code` subcommands. P2: diff. P8: analyze/lint/format.

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::{not_implemented, parse_size, validate_format, CommonArgs, StubArgs};
use crate::code::diff::{code_diff, CodeDiffOptions};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;

#[derive(Debug, Subcommand)]
pub enum CodeCmd {
    /// Unified diff between two text files (P2; git-based is P5).
    Diff(CodeDiffArgs),
    /// Analyze code structure (planned for P8).
    Analyze(StubArgs),
    /// Static analysis via clippy/ruff/eslint (planned for P8).
    Lint(StubArgs),
    /// Formatting check (planned for P8).
    Format(StubArgs),
}

pub fn run(cmd: CodeCmd) -> ExitCode {
    match cmd {
        CodeCmd::Diff(a) => diff_cmd(a),
        CodeCmd::Analyze(_) => not_implemented("code", "analyze"),
        CodeCmd::Lint(_) => not_implemented("code", "lint"),
        CodeCmd::Format(_) => not_implemented("code", "format"),
    }
}

#[derive(Debug, Args)]
pub struct CodeDiffArgs {
    /// Path of one side of the diff (used when only one of base/head is set).
    pub path: String,
    #[arg(long)]
    pub base: Option<String>,
    #[arg(long)]
    pub head: Option<String>,
    #[arg(long, default_value_t = 3)]
    pub unified_context: u64,
    #[arg(long, default_value = "2M", value_name = "SIZE")]
    pub max_bytes: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn diff_cmd(args: CodeDiffArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let max_bytes = match parse_size(&args.max_bytes) {
        Ok(n) => n,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: --max-bytes: {e}");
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
    let opts = CodeDiffOptions {
        path: args.path,
        base: args.base,
        head: args.head,
        unified_context: args.unified_context,
        max_bytes,
    };
    let report = match code_diff(&ctx, opts) {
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
            print!("{}", crate::code::diff::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::code::diff::format_json(&report, args.common.pretty) {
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
        ReportFormat::Csv => {
            if !args.common.quiet {
                eprintln!("error: --format csv is not supported for `code diff` yet");
            }
            ExitCode::from(2)
        }
        ReportFormat::Ndjson => {
            if !args.common.quiet {
                eprintln!("error: --format ndjson is not supported for `code diff`");
            }
            ExitCode::from(2)
        }
    }
}