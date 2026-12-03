//! `rtools search` subcommands. `text` and `files` (P1);
//! `symbols` and `references` (P4, regex MVP).

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::{validate_format, CommonArgs};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;
use crate::filesystem::tree::filters::split_includes;
use crate::search::files::{search_files, SearchFilesOptions};
use crate::search::references::{search_references, SearchReferencesOptions};
use crate::search::symbols::{search_symbols, SearchSymbolsOptions};
use crate::search::text::{search_text, SearchTextOptions};

#[derive(Debug, Subcommand)]
pub enum SearchCmd {
    /// Search file contents with a regex.
    Text(SearchTextArgs),
    /// Search files by name / extension / size / mtime.
    Files(SearchFilesArgs),
    /// Search symbols (functions, structs, classes, ...).
    Symbols(SearchSymbolsArgs),
    /// Search references to a symbol.
    References(SearchReferencesArgs),
}

pub fn run(cmd: SearchCmd) -> ExitCode {
    match cmd {
        SearchCmd::Text(a) => text_cmd(a),
        SearchCmd::Files(a) => files_cmd(a),
        SearchCmd::Symbols(a) => symbols_cmd(a),
        SearchCmd::References(a) => references_cmd(a),
    }
}

#[derive(Debug, Args)]
pub struct SearchTextArgs {
    /// Regex pattern.
    pub pattern: String,
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,
    #[arg(short = 'i', long)]
    pub case_insensitive: bool,
    #[arg(long, default_value_t = 1000)]
    pub max_results: u64,
    #[arg(long, default_value_t = 0)]
    pub context_before: u64,
    #[arg(long, default_value_t = 0)]
    pub context_after: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn text_cmd(args: SearchTextArgs) -> ExitCode {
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
    let mut includes: Vec<String> = Vec::new();
    for raw in &args.include {
        includes.extend(split_includes(raw));
    }
    let opts = SearchTextOptions {
        pattern: args.pattern,
        path: args.path,
        include: includes,
        exclude: args.exclude,
        case_insensitive: args.case_insensitive,
        max_results: args.max_results,
        context_before: args.context_before,
        context_after: args.context_after,
    };
    let report = match search_text(&ctx, opts) {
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
            print!("{}", crate::search::text::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match crate::search::text::format_json(&report, args.common.pretty) {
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
                eprintln!("error: --format csv is not supported for `search text` yet");
            }
            ExitCode::from(2)
        }
        ReportFormat::Ndjson => {
            if !args.common.quiet {
                eprintln!("error: --format ndjson is not supported for `search text`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct SearchFilesArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub extension: Option<String>,
    #[arg(long)]
    pub min_size: Option<u64>,
    #[arg(long)]
    pub max_size: Option<u64>,
    #[arg(long)]
    pub modified_after_ms: Option<i64>,
    #[arg(long)]
    pub modified_before_ms: Option<i64>,
    #[arg(long)]
    pub hidden: bool,
    #[arg(long)]
    pub no_ignore: bool,
    #[arg(long, default_value_t = 10_000)]
    pub max_results: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn files_cmd(args: SearchFilesArgs) -> ExitCode {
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
    let opts = SearchFilesOptions {
        path: args.path,
        name: args.name,
        extension: args.extension,
        min_size: args.min_size,
        max_size: args.max_size,
        modified_after_ms: args.modified_after_ms,
        modified_before_ms: args.modified_before_ms,
        include_hidden: args.hidden,
        respect_gitignore: !args.no_ignore,
        max_results: args.max_results,
    };
    let report = match search_files(&ctx, opts) {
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
            print!("{}", crate::search::files::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::search::files::format_json(&report, args.common.pretty) {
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
                eprintln!("error: --format csv is not supported for `search files` yet");
            }
            ExitCode::from(2)
        }
        ReportFormat::Ndjson => {
            if !args.common.quiet {
                eprintln!("error: --format ndjson is not supported for `search files`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct SearchSymbolsArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    #[arg(long)]
    pub kind: Option<String>,
    #[arg(long)]
    pub name_pattern: Option<String>,
    #[arg(long, default_value_t = 10_000)]
    pub max_symbols: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn symbols_cmd(args: SearchSymbolsArgs) -> ExitCode {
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
    let mut includes: Vec<String> = Vec::new();
    for raw in &args.include {
        includes.extend(split_includes(raw));
    }
    let include = if includes.is_empty() {
        SearchSymbolsOptions::default().include
    } else {
        includes
    };
    let opts = SearchSymbolsOptions {
        path: args.path,
        include,
        kind: args.kind,
        name_pattern: args.name_pattern,
        max_symbols: args.max_symbols,
    };
    let report = match search_symbols(&ctx, opts) {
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
            print!("{}", crate::search::symbols::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::search::symbols::format_json(&report, args.common.pretty) {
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
                eprintln!("error: --format csv is not supported for `search symbols` yet");
            }
            ExitCode::from(2)
        }
        ReportFormat::Ndjson => {
            if !args.common.quiet {
                eprintln!("error: --format ndjson is not supported for `search symbols`");
            }
            ExitCode::from(2)
        }
    }
}

#[derive(Debug, Args)]
pub struct SearchReferencesArgs {
    /// Symbol name.
    pub symbol: String,
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    #[arg(long, default_value_t = 1000)]
    pub max_results: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn references_cmd(args: SearchReferencesArgs) -> ExitCode {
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
    let mut includes: Vec<String> = Vec::new();
    for raw in &args.include {
        includes.extend(split_includes(raw));
    }
    let opts = SearchReferencesOptions {
        symbol: args.symbol,
        path: args.path,
        include: includes,
        max_results: args.max_results,
    };
    let report = match search_references(&ctx, opts) {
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
            print!("{}", crate::search::references::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            match crate::search::references::format_json(&report, args.common.pretty) {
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
                eprintln!("error: --format csv is not supported for `search references` yet");
            }
            ExitCode::from(2)
        }
        ReportFormat::Ndjson => {
            if !args.common.quiet {
                eprintln!("error: --format ndjson is not supported for `search references`");
            }
            ExitCode::from(2)
        }
    }
}
