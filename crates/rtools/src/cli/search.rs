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
#[command(
    after_help = "INCLUDE: no default file filter — pass `--include <GLOBS>` to restrict (e.g. `*.rs`).\nEXCLUDE (`-I/--exclude <REGEX>`, repeatable): each expression is used as-is\n(never rewritten or stripped) and must match a whole candidate, i.e. it behaves as if\nwrapped in `^(?:...)$`. Candidates use `/` separators on every platform: the full\nrelative path; every parent directory prefix ending in `/` (e.g. `target/`); the\nfull path plus `/` for directories; and any single path component, with `/` appended\nfor directories. Consequences: `target` or `target/` excludes every directory named\n`target` at any depth; `^src/target/` pins a path; `vendor/` matches any `vendor`\ndirectory. `.` and other regex metacharacters keep their regex meaning (`\\.git`\nmatches a literal `.git`). Patterns are case-sensitive; use `(?i)` to ignore case.\nAn empty pattern matches nothing; an invalid regex is an error. Quote patterns in\nyour shell. On Windows PowerShell, single quotes prevent `|` from being a pipeline.\n\nExamples (Unix / Windows PowerShell):\n  rtools search text TODO src -I 'target/'\n  rtools search text TODO src -I 'target/|\\.git/'\n  rtools search text TODO src -I 'vendor/' -I 'build/'\n  rtools search text TODO src -I '^src/generated/'\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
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
    if !args.common.quiet {
        for w in &report.warnings {
            eprintln!("warning: {w}");
        }
    }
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
#[command(
    after_help = "FILTERS: combine `--name <GLOB>`, `--extension <EXT>`, `--min-size`, `--max-size`, `--modified-after-ms`, `--modified-before-ms`. No implicit include filter — pass `--name` / `--extension` to scope results.\nEXCLUDE (`-I/--exclude <REGEX>`, repeatable): each expression is used as-is\n(never rewritten or stripped) and must match a whole candidate, i.e. it behaves as if\nwrapped in `^(?:...)$`. Candidates use `/` separators on every platform: the full\nrelative path; every parent directory prefix ending in `/` (e.g. `target/`); the\nfull path plus `/` for directories; and any single path component, with `/` appended\nfor directories. Consequences: `target` or `target/` excludes every directory named\n`target` at any depth; `^src/target/` pins a path; `vendor/` matches any `vendor`\ndirectory. `.` and other regex metacharacters keep their regex meaning (`\\.git`\nmatches a literal `.git`). Patterns are case-sensitive; use `(?i)` to ignore case.\nAn empty pattern matches nothing; an invalid regex is an error. Quote patterns in\nyour shell. On Windows PowerShell, single quotes prevent `|` from being a pipeline.\n\nExamples (Unix / Windows PowerShell):\n  rtools search files src -I 'target/'\n  rtools search files src -I 'target/|\\.git/'\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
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
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,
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
        exclude: args.exclude,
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
    if !args.common.quiet {
        for w in &report.warnings {
            eprintln!("warning: {w}");
        }
    }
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
#[command(
    after_help = "SYMBOL is optional. If provided, it matches by exact full name (not as a regex); use --name-pattern for regex filtering.\n\nINCLUDE: default filter = `*.rs`, `*.py`, `*.js`, `*.ts`, `*.tsx` — pass `--include <GLOBS>` to override.\nEXCLUDE (`-I/--exclude <REGEX>`, repeatable): each expression is used as-is\n(never rewritten or stripped) and must match a whole candidate, i.e. it behaves as if\nwrapped in `^(?:...)$`. Candidates use `/` separators on every platform: the full\nrelative path; every parent directory prefix ending in `/` (e.g. `target/`); the\nfull path plus `/` for directories; and any single path component, with `/` appended\nfor directories. Consequences: `target` or `target/` excludes every directory named\n`target` at any depth; `^src/target/` pins a path; `vendor/` matches any `vendor`\ndirectory. `.` and other regex metacharacters keep their regex meaning (`\\.git`\nmatches a literal `.git`). Patterns are case-sensitive; use `(?i)` to ignore case.\nAn empty pattern matches nothing; an invalid regex is an error. Quote patterns in\nyour shell. On Windows PowerShell, single quotes prevent `|` from being a pipeline.\n\nTo scan a directory without a name filter, omit SYMBOL or pass an empty one:\n  rtools search symbols                          # all symbols\n  rtools search symbols cmd_scan                 # symbols named cmd_scan\n  rtools search symbols cmd_scan src/            # named cmd_scan, under src/\n  rtools search symbols --name-pattern '^cmd_'   # regex filter\n  rtools search symbols '' src/                  # all symbols under src/\n  rtools search symbols '' src/ -I 'target/|vendor/'\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct SearchSymbolsArgs {
    /// Symbol name (exact match by default; use --name-pattern for regex).
    /// Optional — omit to scan all symbols.
    pub symbol: Option<String>,
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,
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
    // C1: `--name-pattern` wins over positional `SYMBOL`; warn if both were given.
    let symbol = if args.symbol.is_some() && args.name_pattern.is_some() {
        if !args.common.quiet {
            eprintln!("warning: positional SYMBOL ignored because --name-pattern was provided");
        }
        None
    } else {
        args.symbol
    };
    let opts = SearchSymbolsOptions {
        path: args.path,
        include,
        exclude: args.exclude,
        kind: args.kind,
        name_pattern: args.name_pattern,
        symbol,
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
    if !args.common.quiet {
        for w in &report.warnings {
            eprintln!("warning: {w}");
        }
    }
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
#[command(
    after_help = "INCLUDE: no default extension filter — pass `--include <GLOBS>` to restrict (e.g. `*.rs`).\nEXCLUDE (`-I/--exclude <REGEX>`, repeatable): each expression is used as-is\n(never rewritten or stripped) and must match a whole candidate, i.e. it behaves as if\nwrapped in `^(?:...)$`. Candidates use `/` separators on every platform: the full\nrelative path; every parent directory prefix ending in `/` (e.g. `target/`); the\nfull path plus `/` for directories; and any single path component, with `/` appended\nfor directories. Consequences: `target` or `target/` excludes every directory named\n`target` at any depth; `^src/target/` pins a path; `vendor/` matches any `vendor`\ndirectory. `.` and other regex metacharacters keep their regex meaning (`\\.git`\nmatches a literal `.git`). Patterns are case-sensitive; use `(?i)` to ignore case.\nAn empty pattern matches nothing; an invalid regex is an error. Quote patterns in\nyour shell. On Windows PowerShell, single quotes prevent `|` from being a pipeline.\nSTRINGS: matches inside string literals are skipped by default; pass `--include-strings` to keep them.\n\nExamples (Unix / Windows PowerShell):\n  rtools search references foo src -I 'target/'\n  rtools search references foo src -I 'target/|vendor/'\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct SearchReferencesArgs {
    /// Symbol name.
    pub symbol: String,
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,
    /// Include matches inside string literals (regex fallback path only).
    #[arg(long)]
    pub include_strings: bool,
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
        exclude: args.exclude,
        include_strings: args.include_strings,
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
    if !args.common.quiet {
        for w in &report.warnings {
            eprintln!("warning: {w}");
        }
    }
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
