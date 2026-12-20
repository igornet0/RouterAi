//! `rtools fs` subcommands. P1 implements `read` and `list`; `write`,
//! `patch`, `delete` remain stubs until P2.

use std::process::ExitCode;

use clap::{Args, Subcommand};

use crate::cli::{parse_size, reject_unsupported_format, validate_format, CommonArgs};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;
use crate::filesystem::delete::{delete_path, FsDeleteOptions};
use crate::filesystem::list::{list_files, FsListOptions};
use crate::filesystem::patch::{patch_file, FsPatchOptions, InsertPosition, PatchMode};
use crate::filesystem::read::{read_file, Encoding, FsReadOptions};
use crate::filesystem::tree::filters::split_includes;
use crate::filesystem::tree::report::TreeOptions;
use crate::filesystem::write::{write_file, FsWriteOptions, WriteMode};

#[derive(Debug, Subcommand)]
#[command(
    after_help = "hint: tree scanning is available as `rtools tree` (or `rtools project tree` via the filesystem.tree agent tool).\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub enum FsCmd {
    /// Read a file (whole / by line range / by byte range).
    Read(FsReadArgs),
    /// List files and directories.
    List(FsListArgs),
    /// Write a file (atomic create/overwrite/append).
    Write(FsWriteArgs),
    /// Patch a file (replace / line_range / insert / delete).
    Patch(FsPatchArgs),
    /// Delete a file or directory.
    Delete(FsDeleteArgs),
    /// Deprecated: use `rtools search text` instead (delegates to it).
    Search(FsSearchArgs),
}

/// Args for the deprecated `fs search` alias (D1 / FEATURE-02): same surface
/// as `rtools search text`; prints a deprecation warning to stderr and
/// delegates to `search text`.
#[derive(Debug, Args)]
#[command(
    after_help = "Deprecated: use `rtools search text` instead (same flags; this alias delegates to it)."
)]
pub struct FsSearchArgs {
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

pub fn run(cmd: FsCmd) -> ExitCode {
    match cmd {
        FsCmd::Read(a) => read_cmd(a),
        FsCmd::List(a) => list_cmd(a),
        FsCmd::Write(a) => write_cmd(a),
        FsCmd::Patch(a) => patch_cmd(a),
        FsCmd::Delete(a) => delete_cmd(a),
        FsCmd::Search(a) => {
            if !a.common.quiet {
                eprintln!("warning: `rtools fs search` is deprecated; use `rtools search text`");
            }
            // FEATURE-02: delegate to `search text` with the same flags. Pass
            // the raw user flags through so clap-level parse errors and
            // `--help` behave exactly like `search text`.
            crate::cli::search::run(crate::cli::search::SearchCmd::Text(
                crate::cli::search::SearchTextArgs {
                    pattern: a.pattern,
                    path: a.path,
                    include: a.include,
                    exclude: a.exclude,
                    case_insensitive: a.case_insensitive,
                    max_results: a.max_results,
                    context_before: a.context_before,
                    context_after: a.context_after,
                    common: a.common,
                },
            ))
        }
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "PATH: relative to --workspace (default `.`).\nSIZE: --max-bytes accepts K/M/G suffix (`2M` = 2 MiB).\nJSON: --format json returns {path, content, start_line, end_line, total_lines, …}.\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct FsReadArgs {
    /// File to read (relative to workspace).
    pub path: String,
    #[arg(long)]
    pub start_line: Option<u64>,
    #[arg(long)]
    pub end_line: Option<u64>,
    #[arg(long, default_value_t = 0)]
    pub offset: u64,
    #[arg(long, default_value_t = 0)]
    pub limit: u64,
    #[arg(long, value_enum, default_value = "utf-8")]
    pub encoding: Encoding,
    #[arg(long, default_value = "2M", value_name = "SIZE")]
    pub max_bytes: String,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn read_cmd(args: FsReadArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if matches!(fmt, ReportFormat::Csv | ReportFormat::Ndjson) {
        return reject_unsupported_format("fs read", fmt, args.common.quiet);
    }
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
    let opts = FsReadOptions {
        path: args.path,
        start_line: args.start_line,
        end_line: args.end_line,
        offset: args.offset,
        limit: args.limit,
        encoding: args.encoding,
        max_bytes,
    };
    let report = match read_file(&ctx, opts) {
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
            print!("{}", report.content);
            if !report.content.ends_with('\n') {
                println!();
            }
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            let s = if args.common.pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match s {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: serialize: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        ReportFormat::Csv | ReportFormat::Ndjson => {
            reject_unsupported_format("fs read", fmt, args.common.quiet)
        }
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "INCLUDE: `--include <GLOBS>` filters files by name glob. Directories are always traversed.\nEXCLUDE (`-I/--exclude <REGEX>`, repeatable): each expression is used as-is\n(never rewritten or stripped) and must match a whole candidate, i.e. it behaves as if\nwrapped in `^(?:...)$`. Candidates use `/` separators on every platform: the full\nrelative path; every parent directory prefix ending in `/` (e.g. `target/`); the\nfull path plus `/` for directories; and any single path component, with `/` appended\nfor directories. Consequences: `target` or `target/` excludes every directory named\n`target` at any depth; `^src/target/` pins a path; `vendor/` matches any `vendor`\ndirectory. `.` and other regex metacharacters keep their regex meaning (`\\.git`\nmatches a literal `.git`). Patterns are case-sensitive; use `(?i)` to ignore case.\nAn empty pattern matches nothing; an invalid regex is an error. Quote patterns in\nyour shell. On Windows PowerShell, single quotes prevent `|` from being a pipeline.\nDEFAULT EXCLUDES: `.git`, `target`, `node_modules` are skipped unless `--no-default-excludes` is passed.\n\nExamples (Unix / Windows PowerShell):\n  rtools fs list . --recursive -I 'target/'\n  rtools fs list . --recursive -I 'target/|node_modules/'\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct FsListArgs {
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long)]
    pub recursive: bool,
    #[arg(long)]
    pub max_depth: Option<u64>,
    #[arg(long, value_name = "GLOBS")]
    pub include: Vec<String>,
    /// Exclude regex (repeatable) matched against the relative path,
    /// directory prefixes and components. See EXCLUDE below.
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,
    #[arg(long, default_value_t = 10_000)]
    pub max_entries: u64,
    #[arg(long)]
    pub hidden: bool,
    #[arg(long)]
    pub no_ignore: bool,
    #[arg(long)]
    pub no_default_excludes: bool,
    #[arg(long)]
    pub with_metadata: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn list_cmd(args: FsListArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if matches!(fmt, ReportFormat::Csv | ReportFormat::Ndjson) {
        return reject_unsupported_format("fs list", fmt, args.common.quiet);
    }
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
    let mut excludes: Vec<String> = if args.no_default_excludes {
        Vec::new()
    } else {
        TreeOptions::default().excludes
    };
    excludes.extend(args.exclude.iter().cloned());

    let opts = FsListOptions {
        path: args.path,
        recursive: args.recursive,
        max_depth: args.max_depth,
        include: includes,
        exclude: excludes,
        max_entries: args.max_entries,
        include_hidden: args.hidden,
        respect_gitignore: !args.no_ignore,
        with_metadata: args.with_metadata,
    };
    let report = match list_files(&ctx, opts) {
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
            for e in &report.entries {
                let suffix = if e.kind == crate::filesystem::list::EntryKind::Dir {
                    "/"
                } else {
                    ""
                };
                println!("{}{}", e.path, suffix);
            }
            ExitCode::SUCCESS
        }
        ReportFormat::Json => {
            let s = if args.common.pretty {
                serde_json::to_string_pretty(&report)
            } else {
                serde_json::to_string(&report)
            };
            match s {
                Ok(s) => {
                    println!("{s}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: serialize: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        ReportFormat::Csv | ReportFormat::Ndjson => {
            reject_unsupported_format("fs list", fmt, args.common.quiet)
        }
    }
}

#[derive(Debug, Args)]
#[command(
    after_help = "PATH: relative to --workspace.\nMODE: create (default; fails if exists) | overwrite (atomic) | append.\nDIRS: --create-dirs creates missing parent directories.\nATOMIC: overwrites are atomic; no `.tmp.*` leftovers on success.\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct FsWriteArgs {
    pub path: String,
    #[arg(long)]
    pub content: String,
    #[arg(long, value_enum, default_value = "create")]
    pub mode: WriteMode,
    #[arg(long)]
    pub create_dirs: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn write_cmd(args: FsWriteArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if matches!(fmt, ReportFormat::Csv | ReportFormat::Ndjson) {
        return reject_unsupported_format("fs write", fmt, args.common.quiet);
    }
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = FsWriteOptions {
        path: args.path,
        content: args.content,
        mode: args.mode,
        create_dirs: args.create_dirs,
    };
    let report = match write_file(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_fs_simple("fs write", fmt, &args.common, &report, || {
        format!(
            "wrote {} bytes to {} ({})",
            report.bytes_written,
            report.path,
            match report.mode {
                WriteMode::Create => "created",
                WriteMode::Overwrite => "overwrote",
                WriteMode::Append => "appended",
            },
        )
    })
}

#[derive(Debug, Args)]
#[command(
    after_help = "MODES:\n  replace    --old-string <S> --new-string <S> [--replace-all]\n  line_range --start-line <N> --end-line <N> --new-content <S>\n  insert     --anchor <S> | --line <N>  (--position before|after)  --new-content <S>\n  delete     --start-line <N> --end-line <N>\nGUARD: --expected-content <S> aborts if the file no longer contains <S>.\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct FsPatchArgs {
    pub path: String,
    #[arg(long, value_enum, default_value = "replace")]
    pub mode: PatchMode,
    #[arg(long)]
    pub old_string: Option<String>,
    #[arg(long)]
    pub new_string: Option<String>,
    #[arg(long)]
    pub replace_all: bool,
    #[arg(long)]
    pub start_line: Option<u64>,
    #[arg(long)]
    pub end_line: Option<u64>,
    #[arg(long)]
    pub new_content: Option<String>,
    #[arg(long)]
    pub anchor: Option<String>,
    #[arg(long)]
    pub line: Option<u64>,
    #[arg(long, value_enum, default_value = "before")]
    pub position: InsertPosition,
    #[arg(long)]
    pub expected_content: Option<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn patch_cmd(args: FsPatchArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if matches!(fmt, ReportFormat::Csv | ReportFormat::Ndjson) {
        return reject_unsupported_format("fs patch", fmt, args.common.quiet);
    }
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = FsPatchOptions {
        path: args.path,
        mode: args.mode,
        old_string: args.old_string,
        new_string: args.new_string,
        replace_all: args.replace_all,
        start_line: args.start_line,
        end_line: args.end_line,
        new_content: args.new_content,
        anchor: args.anchor,
        line: args.line,
        position: args.position,
        expected_content: args.expected_content,
    };
    let report = match patch_file(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_fs_simple("fs patch", fmt, &args.common, &report, || {
        format!(
            "patched {} ({} mode, {} -> {} bytes)",
            report.path,
            match report.mode {
                PatchMode::Replace => "replace",
                PatchMode::LineRange => "line_range",
                PatchMode::Insert => "insert",
                PatchMode::Delete => "delete",
            },
            report.bytes_before,
            report.bytes_after
        )
    })
}

#[derive(Debug, Args)]
#[command(
    after_help = "PATH: relative to --workspace.\nRECURSE: --recursive required to remove a non-empty directory.\nPREVIEW: --preview prints what would be deleted; nothing is removed.\nSAFETY: --missing-ok treats `not found` as success (exit 0).\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct FsDeleteArgs {
    pub path: String,
    #[arg(long)]
    pub recursive: bool,
    #[arg(long)]
    pub missing_ok: bool,
    #[arg(long)]
    pub preview: bool,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn delete_cmd(args: FsDeleteArgs) -> ExitCode {
    let fmt = match validate_format(&args.common.format, args.common.pretty) {
        Ok(f) => f,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    if matches!(fmt, ReportFormat::Csv | ReportFormat::Ndjson) {
        return reject_unsupported_format("fs delete", fmt, args.common.quiet);
    }
    let ctx = match ToolContext::new(&args.common.workspace) {
        Ok(c) => c,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let opts = FsDeleteOptions {
        path: args.path,
        recursive: args.recursive,
        missing_ok: args.missing_ok,
        preview: args.preview,
    };
    let report = match delete_path(&ctx, opts) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    emit_fs_simple("fs delete", fmt, &args.common, &report, || {
        if report.deleted {
            format!("deleted {}", report.path)
        } else if let Some(p) = &report.preview {
            format!(
                "would delete {} ({} entries, {} bytes)",
                report.path, p.total_entries, p.total_bytes
            )
        } else {
            format!("no-op: {}", report.path)
        }
    })
}

/// Common tail for `fs.write`/`fs.patch`/`fs.delete` output.
fn emit_fs_simple<T: serde::Serialize>(
    sub: &str,
    fmt: ReportFormat,
    common: &CommonArgs,
    report: &T,
    text: impl FnOnce() -> String,
) -> ExitCode {
    match fmt {
        ReportFormat::Text => {
            println!("{}", text());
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
            reject_unsupported_format(sub, fmt, common.quiet)
        }
    }
}
