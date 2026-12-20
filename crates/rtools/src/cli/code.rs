//! `rtools code` subcommands. P2: diff. P8: analyze/lint/format.

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::{parse_size, validate_format, CommonArgs};
use crate::code::analyze::{code_analyze, CodeAnalyzeOptions};
use crate::code::diff::{code_diff, CodeDiffOptions};
use crate::code::format::{code_format, CodeFormatOptions};
use crate::code::lint::{code_lint, CodeLintOptions};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;

#[derive(Debug, Subcommand)]
pub enum CodeCmd {
    /// Unified diff between two text files (P2; git-based is P5).
    Diff(CodeDiffArgs),
    /// Regex MVP structural analysis.
    Analyze(CodeAnalyzeArgs),
    /// Static analysis via clippy/ruff/eslint.
    Lint(CodeLintArgs),
    /// Formatting check via rustfmt/ruff/prettier.
    Format(CodeFormatArgs),
}

pub fn run(cmd: CodeCmd) -> ExitCode {
    match cmd {
        CodeCmd::Diff(a) => diff_cmd(a),
        CodeCmd::Analyze(a) => analyze_cmd(a),
        CodeCmd::Lint(a) => lint_cmd(a),
        CodeCmd::Format(a) => format_cmd(a),
    }
}

#[derive(Debug, Args)]
pub struct CodeAnalyzeArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long = "include", value_name = "GLOB")]
    pub include: Vec<String>,
    #[arg(long, default_value_t = 1000)]
    pub max_files: u64,
    #[arg(long)]
    pub no_complexity: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn analyze_cmd(args: CodeAnalyzeArgs) -> ExitCode {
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
    let opts = CodeAnalyzeOptions {
        path: args.path,
        include: if args.include.is_empty() {
            CodeAnalyzeOptions::default().include
        } else {
            args.include
        },
        max_files: args.max_files,
        with_complexity: !args.no_complexity,
    };
    let report = match code_analyze(&ctx, opts) {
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
            print!("{}", crate::code::analyze::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::code::analyze::format_json(&report, args.common.pretty) {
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
                eprintln!("error: --format not supported for `code analyze`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct CodeLintArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, default_value = "auto")]
    pub kind: String,
    #[arg(long, default_value_t = 120)]
    pub timeout_seconds: u64,
    /// FEATURE-06: treat warnings as errors — exit 1 when any warning is found
    /// (default exit code is 1 only when there are errors).
    #[arg(long)]
    pub deny_warnings: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn lint_cmd(args: CodeLintArgs) -> ExitCode {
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
    let opts = CodeLintOptions {
        path: args.path,
        kind: args.kind,
        timeout_seconds: args.timeout_seconds,
    };
    let report = match code_lint(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let exit = if report.summary.errors > 0 || (args.deny_warnings && report.summary.warnings > 0) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::code::lint::format_text(&report));
            exit
        }
        ReportFormat::Json => match crate::code::lint::format_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                exit
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `code lint`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "DEFAULT: check-only. Exits 1 when formatting would change any file.\nWRITE: --write applies formatting in place (mutates files).\nKIND: --kind auto (default) | rust | python | node.\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct CodeFormatArgs {
    #[arg(value_name = "PATH")]
    pub paths: Vec<String>,
    #[arg(long, default_value = "auto")]
    pub kind: String,
    /// Apply formatting (default: --check only).
    #[arg(long)]
    pub write: bool,
    #[arg(long, default_value_t = 60)]
    pub timeout_seconds: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn format_cmd(args: CodeFormatArgs) -> ExitCode {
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
    let opts = CodeFormatOptions {
        paths: args.paths,
        kind: args.kind,
        check: !args.write,
        timeout_seconds: args.timeout_seconds,
    };
    let report = match code_format(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let exit = if report.formatted {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    };
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::code::format::format_text(&report));
            exit
        }
        ReportFormat::Json => match crate::code::format::format_json(&report, args.common.pretty) {
            Ok(s) => {
                println!("{s}");
                exit
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        _ => {
            if !args.common.quiet {
                eprintln!("error: --format not supported for `code format`");
            }
            ExitCode::from(2)
        }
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
        ReportFormat::Json => match crate::code::diff::format_json(&report, args.common.pretty) {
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
        },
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
