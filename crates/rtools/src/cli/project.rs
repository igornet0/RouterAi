//! `rtools project` subcommands.
//!
//! `tree` is an alias for `rtools tree` (stable, P0).
//! P3: `scan`, `stats`, `anomalies`, `detect`, `structure`, `dependencies`.
//! `symbols` remains stubbed (P4).

use std::process::ExitCode;
use std::str::FromStr;

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::cli::tree::{self as tree_cli, TreeArgs};
use crate::cli::{not_implemented, parse_size, validate_format, CommonArgs, StubArgs};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;
use crate::filesystem::tree;
use crate::filesystem::tree::TokenizerKind;
use crate::project::anomalies::{anomalies, ProjectAnomaliesOptions};
use crate::project::dependencies::{dependencies, DepKind, ProjectDependenciesOptions};
use crate::project::detect::{detect, ProjectDetectOptions};
use crate::project::scan::{scan as project_scan, ProjectScanOptions};
use crate::project::stats::{stats, ProjectStatsOptions};
use crate::project::structure::{structure, ProjectStructureOptions};

#[derive(Debug, Subcommand)]
pub enum ProjectCmd {
    /// Scan a directory tree (alias for `rtools tree`).
    Tree(TreeArgs),
    /// Lightweight scan: aggregates + top-level dirs.
    Scan(ProjectScanArgs),
    /// Language distribution, empty dirs, large files, high LOC.
    Stats(ProjectStatsArgs),
    /// Empty files, duplicates, long lines, TODO comments, missing final NL.
    Anomalies(ProjectAnomaliesArgs),
    /// Detect project kinds, frameworks, build systems.
    Detect(ProjectDetectArgs),
    /// Classify top-level entries; optional Rust `mod` graph.
    Structure(ProjectStructureArgs),
    /// Dependency list; optional graph and cycles.
    Dependencies(ProjectDependenciesArgs),
    /// Symbols (planned for P4).
    Symbols(StubArgs),
}

pub fn run(cmd: ProjectCmd) -> ExitCode {
    match cmd {
        ProjectCmd::Tree(a) => tree_cli::run(a),
        ProjectCmd::Scan(a) => scan_cmd(a),
        ProjectCmd::Stats(a) => stats_cmd(a),
        ProjectCmd::Anomalies(a) => anomalies_cmd(a),
        ProjectCmd::Detect(a) => detect_cmd(a),
        ProjectCmd::Structure(a) => structure_cmd(a),
        ProjectCmd::Dependencies(a) => dependencies_cmd(a),
        ProjectCmd::Symbols(_) => not_implemented("project", "symbols"),
    }
}

// ---- Common helpers ----

fn validate_or_exit(common: &CommonArgs) -> Result<ReportFormat, ExitCode> {
    match validate_format(&common.format, common.pretty) {
        Ok(f) => Ok(f),
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            Err(ExitCode::from(2))
        }
    }
}

fn make_ctx(common: &CommonArgs) -> Result<ToolContext, ExitCode> {
    match ToolContext::new(&common.workspace) {
        Ok(c) => Ok(c),
        Err(e) => {
            if !common.quiet {
                eprintln!("error: {e}");
            }
            Err(ExitCode::from(1))
        }
    }
}

fn emit_non_tree<T: Serialize>(
    fmt: ReportFormat,
    common: &CommonArgs,
    report: &T,
    text: impl FnOnce() -> String,
) -> ExitCode {
    match fmt {
        ReportFormat::Text => {
            print!("{}", text());
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            let s = if common.pretty {
                serde_json::to_string_pretty(report)
            } else {
                serde_json::to_string(report)
            };
            match s {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !common.quiet {
                        eprintln!("error: serialize: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        ReportFormat::Csv | ReportFormat::Ndjson => {
            if !common.quiet {
                eprintln!("error: --format csv/ndjson is not supported for this subcommand");
            }
            ExitCode::from(2)
        }
    }
}

// ---- scan ----

#[derive(Debug, Args)]
pub struct ProjectScanArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,
    #[arg(long)]
    pub max_depth: Option<u64>,
    #[arg(long)]
    pub hidden: bool,
    #[arg(long)]
    pub no_ignore: bool,
    #[arg(long, default_value = "2M", value_name = "SIZE")]
    pub max_file_size: String,
    #[arg(long, default_value = "cl100k_base", value_name = "NAME")]
    pub tokenizer: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn scan_cmd(args: ProjectScanArgs) -> ExitCode {
    let fmt = match validate_or_exit(&args.common) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let max_file_size = match parse_size(&args.max_file_size) {
        Ok(n) => n,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: --max-file-size: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let tokenizer = match TokenizerKind::from_str(&args.tokenizer) {
        Ok(t) => t,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: --tokenizer: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match make_ctx(&args.common) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let opts = ProjectScanOptions {
        path: args.path,
        exclude: args.exclude,
        include: args.include,
        max_depth: args.max_depth.or(Some(1)),
        include_hidden: args.hidden,
        respect_gitignore: !args.no_ignore,
        max_file_size,
        tokenizer,
    };
    let report = match project_scan(&ctx, opts) {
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
            print!("{}", tree::format_text(&report));
            ExitCode::SUCCESS
        }
        ReportFormat::Json => match tree::format_json(&report, args.common.pretty) {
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
        ReportFormat::Csv => match tree::format_csv(&report) {
            Ok(s) => {
                print!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        ReportFormat::Ndjson => match tree::format_ndjson(&report) {
            Ok(s) => {
                print!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                if !args.common.quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
    }
}

// ---- stats ----

#[derive(Debug, Args)]
pub struct ProjectStatsArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub max_depth: Option<u64>,
    #[arg(long)]
    pub hidden: bool,
    #[arg(long)]
    pub no_ignore: bool,
    #[arg(long, default_value_t = 1_048_576)]
    pub large_file_threshold: u64,
    #[arg(long, default_value_t = 1000)]
    pub high_loc_threshold: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn stats_cmd(args: ProjectStatsArgs) -> ExitCode {
    let fmt = match validate_or_exit(&args.common) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let ctx = match make_ctx(&args.common) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let opts = ProjectStatsOptions {
        path: args.path,
        max_depth: args.max_depth,
        include_hidden: args.hidden,
        respect_gitignore: !args.no_ignore,
        large_file_threshold: args.large_file_threshold,
        high_loc_threshold: args.high_loc_threshold,
    };
    let report = match stats(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_non_tree(fmt, &args.common, &report, || {
        crate::project::stats::format_text(&report)
    })
}

// ---- anomalies ----

#[derive(Debug, Args)]
pub struct ProjectAnomaliesArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub max_depth: Option<u64>,
    #[arg(long)]
    pub hidden: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn anomalies_cmd(args: ProjectAnomaliesArgs) -> ExitCode {
    let fmt = match validate_or_exit(&args.common) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let ctx = match make_ctx(&args.common) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let opts = ProjectAnomaliesOptions {
        path: args.path,
        max_depth: args.max_depth,
        include_hidden: args.hidden,
    };
    let report = match anomalies(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_non_tree(fmt, &args.common, &report, || {
        crate::project::anomalies::format_text(&report)
    })
}

// ---- detect ----

#[derive(Debug, Args)]
pub struct ProjectDetectArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, default_value_t = 2)]
    pub max_depth: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn detect_cmd(args: ProjectDetectArgs) -> ExitCode {
    let fmt = match validate_or_exit(&args.common) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let ctx = match make_ctx(&args.common) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let opts = ProjectDetectOptions {
        path: args.path,
        max_depth: args.max_depth,
    };
    let report = match detect(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_non_tree(fmt, &args.common, &report, || {
        crate::project::detect::format_text(&report)
    })
}

// ---- structure ----

#[derive(Debug, Args)]
pub struct ProjectStructureArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, default_value_t = 3)]
    pub max_depth: u64,
    #[arg(long)]
    pub rust_modules: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn structure_cmd(args: ProjectStructureArgs) -> ExitCode {
    let fmt = match validate_or_exit(&args.common) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let ctx = match make_ctx(&args.common) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let opts = ProjectStructureOptions {
        path: args.path,
        max_depth: args.max_depth,
        rust_modules: args.rust_modules,
    };
    let report = match structure(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_non_tree(fmt, &args.common, &report, || {
        crate::project::structure::format_text(&report)
    })
}

// ---- dependencies ----

#[derive(Debug, Args)]
#[command(
    after_help = "KIND: --kind auto (default) | rust | node | python.\n  `auto` detects the manifest in PATH (`Cargo.toml`, `package.json`,\n  `pyproject.toml`). Pass a kind explicitly to disambiguate.\nGRAPH: --with-graph adds a node/edge map; --with-cycles adds cycle list.\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct ProjectDependenciesArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long, default_value = "auto", value_name = "KIND")]
    pub kind: String,
    #[arg(long)]
    pub with_graph: bool,
    #[arg(long)]
    pub with_cycles: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn dependencies_cmd(args: ProjectDependenciesArgs) -> ExitCode {
    let fmt = match validate_or_exit(&args.common) {
        Ok(f) => f,
        Err(code) => return code,
    };
    let kind = match args.kind.to_ascii_lowercase().as_str() {
        "auto" => DepKind::Auto,
        "rust" => DepKind::Rust,
        "node" => DepKind::Node,
        "python" => DepKind::Python,
        other => {
            if !args.common.quiet {
                eprintln!("error: invalid --kind {other:?}; expected auto|rust|node|python");
            }
            return ExitCode::from(2);
        }
    };
    let ctx = match make_ctx(&args.common) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let opts = ProjectDependenciesOptions {
        path: args.path,
        kind,
        with_graph: args.with_graph,
        with_cycles: args.with_cycles,
    };
    let report = match dependencies(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_non_tree(fmt, &args.common, &report, || {
        crate::project::dependencies::format_text(&report)
    })
}
