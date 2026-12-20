//! `rtools tree` CLI.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;

use crate::filesystem::tree::filters::split_includes;
use crate::filesystem::tree::{
    format_text, scan, write_csv, write_json, write_ndjson, ScanWarnings, TokenizerKind, TreeError,
    TreeOptions, TreeReport, WarningKind,
};

#[derive(Debug, Args)]
#[command(
    after_help = "EXCLUDE (`-I/--exclude <REGEX>`, repeatable): each expression is used as-is\n(never rewritten or stripped) and must match a whole candidate, i.e. it behaves as if\nwrapped in `^(?:...)$`. Candidates use `/` separators on every platform: the full\nrelative path; every parent directory prefix ending in `/` (e.g. `target/`); the\nfull path plus `/` for directories; and any single path component, with `/` appended\nfor directories. Consequences: `target` or `target/` excludes every directory named\n`target` at any depth; `^src/target/` pins a path; `vendor/` matches any `vendor`\ndirectory. `.` and other regex metacharacters keep their regex meaning (`\\.git`\nmatches a literal `.git`). Patterns are case-sensitive; use `(?i)` to ignore case.\nAn empty pattern matches nothing; an invalid regex is an error. Quote patterns in\nyour shell. On Windows PowerShell, single quotes prevent `|` from being a pipeline.\nDEFAULT EXCLUDES: `.git`, `target`, `node_modules` are skipped unless `--no-default-excludes` is passed.\nINCLUDE: `--include <GLOBS>` filters files only; directories are always traversed.\n\nExamples (Unix / Windows PowerShell):\n  rtools tree . -I 'target/'\n  rtools tree . -I 'target/|\\.git/'\n  rtools tree . --hidden --no-default-excludes -I '\\.git/'\n\nExit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)"
)]
pub struct TreeArgs {
    /// Path to scan (must exist and be a directory).
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Exclude regex (repeatable). Matched as-is against the full relative
    /// path, trailing-slash directory prefixes, and path components. `.` and
    /// other metacharacters keep their regex meaning; use `\.git` for a
    /// literal `.git`. See EXCLUDE below.
    #[arg(short = 'I', long = "exclude", value_name = "REGEX")]
    pub exclude: Vec<String>,

    /// Include glob (repeatable, comma-separated at the top level). Only
    /// files are filtered; directories are always traversed.
    #[arg(long = "include", value_name = "GLOBS")]
    pub include: Vec<String>,

    /// Maximum directory depth (0 = root only; omitted = unlimited).
    #[arg(long = "depth", value_name = "N")]
    pub depth: Option<u64>,

    /// Tokenizer: approx | cl100k_base | o200k_base (aliases accepted).
    #[arg(long = "tokenizer", default_value = "cl100k_base", value_name = "NAME")]
    pub tokenizer: String,

    /// Output format: text | json | csv | ndjson.
    #[arg(long = "format", default_value = "text", value_name = "FMT")]
    pub format: String,

    /// Only print statistics (no tree lines).
    #[arg(long = "summary")]
    pub summary: bool,

    /// Show hidden files and directories.
    #[arg(long = "hidden")]
    pub hidden: bool,

    /// Do not respect .gitignore / .ignore / global gitignore.
    #[arg(long = "no-ignore")]
    pub no_ignore: bool,

    /// Follow symlinks (cycle-safe, confined to the scan root).
    #[arg(long = "follow-links")]
    pub follow_links: bool,

    /// Max file size in bytes (supports K/M/G suffixes; 0 = unlimited).
    #[arg(long = "max-file-size", default_value = "2M", value_name = "SIZE")]
    pub max_file_size: String,

    /// Max number of nodes (0 = unlimited).
    #[arg(long = "max-nodes", default_value = "100000", value_name = "N")]
    pub max_nodes: u64,

    /// Drop the built-in default excludes (.git/target/node_modules).
    #[arg(long = "no-default-excludes")]
    pub no_default_excludes: bool,

    /// Pretty JSON (only with --format json).
    #[arg(long = "pretty")]
    pub pretty: bool,

    /// Suppress diagnostics on stderr.
    #[arg(long = "quiet")]
    pub quiet: bool,
}

pub fn run(args: TreeArgs) -> ExitCode {
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    run_with(args, &mut out, &mut err)
}

pub fn run_with(args: TreeArgs, out: &mut dyn Write, err: &mut dyn Write) -> ExitCode {
    match try_run(&args, out, err) {
        Ok(()) => ExitCode::SUCCESS,
        Err(RunError::Usage(msg)) => {
            let _ = writeln!(err, "error: {msg}");
            ExitCode::from(2)
        }
        Err(RunError::Runtime(msg)) => {
            let _ = writeln!(err, "error: {msg}");
            ExitCode::from(1)
        }
    }
}

enum RunError {
    Usage(String),
    Runtime(String),
}

fn try_run(args: &TreeArgs, out: &mut dyn Write, err: &mut dyn Write) -> Result<(), RunError> {
    let format = args.format.to_ascii_lowercase();
    if !matches!(format.as_str(), "text" | "json" | "csv" | "ndjson") {
        return Err(RunError::Usage(format!(
            "invalid --format {:?}; expected text|json|csv|ndjson",
            args.format
        )));
    }
    if args.pretty && format != "json" {
        return Err(RunError::Usage(
            "--pretty is only valid with --format json".into(),
        ));
    }
    if args.summary && args.depth.is_some() {
        return Err(RunError::Usage(
            "--summary cannot be combined with --depth".into(),
        ));
    }

    let max_file_size = parse_size(&args.max_file_size)?;

    let tokenizer: TokenizerKind = args
        .tokenizer
        .parse()
        .map_err(|e: TreeError| RunError::Usage(format!("invalid --tokenizer: {e}")))?;

    let mut includes: Vec<String> = Vec::new();
    for raw in &args.include {
        includes.extend(split_includes(raw));
    }
    if !args.include.is_empty() && includes.is_empty() {
        return Err(RunError::Usage(
            "--include requires at least one non-empty pattern".into(),
        ));
    }

    let default = TreeOptions::default();
    let mut excludes: Vec<String> = if args.no_default_excludes {
        Vec::new()
    } else {
        default.excludes.clone()
    };
    excludes.extend(args.exclude.iter().cloned());

    let options = TreeOptions {
        excludes,
        includes,
        max_depth: args.depth,
        tokenizer,
        follow_symlinks: args.follow_links,
        include_hidden: args.hidden,
        respect_gitignore: !args.no_ignore,
        max_file_size,
        max_nodes: args.max_nodes,
        summary: args.summary,
    };

    let report = scan(&args.path, options).map_err(map_scan_error)?;

    match format.as_str() {
        "text" => {
            let s = format_text(&report);
            out.write_all(s.as_bytes())
                .map_err(|e| RunError::Runtime(format!("write: {e}")))?;
        }
        "json" => write_json(&report, args.pretty, out)
            .map_err(|e| RunError::Runtime(format!("json: {e}")))?,
        "csv" => write_csv(&report, out).map_err(|e| RunError::Runtime(format!("csv: {e}")))?,
        "ndjson" => {
            write_ndjson(&report, out).map_err(|e| RunError::Runtime(format!("ndjson: {e}")))?
        }
        other => {
            return Err(RunError::Usage(format!(
                "invalid --format {other:?}; expected text|json|csv|ndjson"
            )));
        }
    }

    if !args.quiet {
        emit_warnings(&report, err);
        emit_filter_matched_nothing(&report, args, err);
    }

    Ok(())
}

fn map_scan_error(e: TreeError) -> RunError {
    match e {
        TreeError::NotFound { path } => RunError::Runtime(format!("path does not exist: {path}")),
        TreeError::NotADirectory { path } => RunError::Runtime(format!("not a directory: {path}")),
        TreeError::RootUnreadable { path, source } => {
            RunError::Runtime(format!("cannot access {path}: {source}"))
        }
        TreeError::InvalidExclude { pattern, source } => {
            RunError::Usage(format!("invalid exclude regex {pattern:?}: {source}"))
        }
        TreeError::InvalidInclude { pattern, source } => {
            RunError::Usage(format!("invalid include glob {pattern:?}: {source}"))
        }
        TreeError::InvalidTokenizer(s) => RunError::Usage(format!("invalid tokenizer {s:?}")),
        TreeError::InvalidMaxFileSize(s) => {
            RunError::Usage(format!("invalid --max-file-size {s:?}"))
        }
        TreeError::InvalidMaxNodes(s) => RunError::Usage(format!("invalid --max-nodes {s:?}")),
        TreeError::Output(e) => RunError::Runtime(format!("output error: {e}")),
        TreeError::Json(e) => RunError::Runtime(format!("json error: {e}")),
        TreeError::Csv(e) => RunError::Runtime(format!("csv error: {e}")),
    }
}

fn emit_warnings(report: &TreeReport, err: &mut dyn Write) {
    let warnings: &ScanWarnings = &report.warnings;
    let max = 20usize;
    for w in warnings.items.iter().take(max) {
        let path = w.path.as_deref().unwrap_or("-");
        let _ = writeln!(
            err,
            "warning: [{}] {}: {}",
            kind_str(w.kind),
            path,
            w.message
        );
    }
    let remaining = warnings.total.saturating_sub(max as u64);
    if remaining > 0 {
        let _ = writeln!(err, "warning: ... and {remaining} more");
    }
}

/// `FilterMatchedNothing` is CLI-only. Emitted when a
/// user-supplied `--include` glob or `--exclude` regex matched nothing.
/// Default excludes are never treated as user filters.
fn emit_filter_matched_nothing(report: &TreeReport, args: &TreeArgs, err: &mut dyn Write) {
    if !args.include.is_empty() && report.filter_matches.included_files == 0 {
        let _ = writeln!(
            err,
            "warning: [filter_matched_nothing] include patterns matched no files"
        );
    }
    if !args.exclude.is_empty() && report.filter_matches.excluded_paths == 0 {
        let _ = writeln!(
            err,
            "warning: [filter_matched_nothing] exclude patterns matched no paths"
        );
    }
}

fn kind_str(k: WarningKind) -> &'static str {
    match k {
        WarningKind::PermissionDenied => "permission_denied",
        WarningKind::Vanished => "vanished",
        WarningKind::SymlinkCycle => "symlink_cycle",
        WarningKind::SymlinkOutsideRoot => "symlink_outside_root",
        WarningKind::GitignoreParse => "gitignore_parse",
        WarningKind::NodeLimit => "node_limit",
        WarningKind::FilterMatchedNothing => "filter_matched_nothing",
        WarningKind::Other => "other",
    }
}

fn parse_size(s: &str) -> Result<u64, RunError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(RunError::Usage("empty --max-file-size".into()));
    }
    let (num, mult) = match s.chars().last() {
        Some('k') | Some('K') => (&s[..s.len() - 1], 1024u64),
        Some('m') | Some('M') => (&s[..s.len() - 1], 1024u64 * 1024),
        Some('g') | Some('G') => (&s[..s.len() - 1], 1024u64 * 1024 * 1024),
        _ => (s, 1u64),
    };
    let n: u64 = num
        .parse()
        .map_err(|_| RunError::Usage(format!("invalid --max-file-size {s:?}")))?;
    n.checked_mul(mult)
        .ok_or_else(|| RunError::Usage(format!("--max-file-size overflow: {s:?}")))
}
