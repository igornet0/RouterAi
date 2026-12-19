pub mod actions;
pub mod code;
pub mod diagnostics;
pub mod exec;
pub mod fs;
pub mod git;
pub mod github;
pub mod pr;
pub mod project;
pub mod release;
pub mod search;
pub mod tag;
pub mod tree;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;

use crate::common::format::ReportFormat;

/// Exit-code legend embedded in `after_help` of the CLI.
pub const EXIT_CODE_HELP: &str = "\
Exit codes:\n  0  success\n  1  runtime error (io, parse, domain error)\n  2  invalid arguments / unsupported format (incl. deprecated features)";

/// Reject `--format csv|ndjson` consistently with a message that names
/// the subcommand. Only call for `Csv`/`Ndjson`; returns `SUCCESS`
/// otherwise so the contract is hard to misuse.
pub fn reject_unsupported_format(sub: &str, fmt: ReportFormat, quiet: bool) -> ExitCode {
    let name = match fmt {
        ReportFormat::Csv => "csv",
        ReportFormat::Ndjson => "ndjson",
        ReportFormat::Text | ReportFormat::Json => return ExitCode::SUCCESS,
    };
    if !quiet {
        eprintln!("error: --format {name} is not supported for `{sub}` yet");
    }
    ExitCode::from(2)
}

/// Common flags shared by every per-subcommand `run` handler.
#[derive(Debug, Args, Clone)]
pub struct CommonArgs {
    /// Workspace root (canonicalized). Defaults to `.`.
    #[arg(long, default_value = ".")]
    pub workspace: PathBuf,
    /// Output format: text | json.
    #[arg(long, default_value = "text")]
    pub format: String,
    /// Pretty JSON (only with --format json).
    #[arg(long)]
    pub pretty: bool,
    /// Suppress diagnostics on stderr.
    #[arg(long)]
    pub quiet: bool,
}

/// Placeholder for subcommands that are scheduled but not implemented yet.
#[derive(Debug, Args)]
pub struct StubArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub rest: Vec<String>,
}

/// Return exit code 2 with a "not yet implemented" message.
pub fn not_implemented(domain: &str, sub: &str) -> ExitCode {
    eprintln!("error: `rtools {domain} {sub}` is not yet implemented or use domain help");
    ExitCode::from(2)
}

/// Parse a byte-size string with an optional `K`/`M`/`G` suffix (×1024).
pub fn parse_size(s: &str) -> Result<u64, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty size".into());
    }
    let (num, mult) = match s.chars().last() {
        Some('k') | Some('K') => (&s[..s.len() - 1], 1024u64),
        Some('m') | Some('M') => (&s[..s.len() - 1], 1024u64 * 1024),
        Some('g') | Some('G') => (&s[..s.len() - 1], 1024u64 * 1024 * 1024),
        _ => (s, 1u64),
    };
    let n: u64 = num.parse().map_err(|_| format!("invalid size {s:?}"))?;
    n.checked_mul(mult)
        .ok_or_else(|| format!("size overflow {s:?}"))
}

/// Validate `--format` + `--pretty` and produce a `ReportFormat`.
pub fn validate_format(format: &str, pretty: bool) -> Result<ReportFormat, String> {
    let fmt = match format.to_ascii_lowercase().as_str() {
        "text" => ReportFormat::Text,
        "json" => ReportFormat::Json,
        "csv" => ReportFormat::Csv,
        "ndjson" => ReportFormat::Ndjson,
        other => {
            return Err(format!(
                "invalid --format {other:?}; expected text|json|csv|ndjson"
            ))
        }
    };
    if pretty && fmt != ReportFormat::Json {
        return Err("--pretty is only valid with --format json".into());
    }
    Ok(fmt)
}
