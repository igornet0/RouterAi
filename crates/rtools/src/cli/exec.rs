//! `rtools exec` subcommands — command/build/test/check.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Subcommand};

use crate::cli::{validate_format, CommonArgs};
use crate::common::format::ReportFormat;
use crate::context::ToolContext;
use crate::execution::build::{exec_build, ExecBuildOptions};
use crate::execution::check::{exec_check, ExecCheckOptions};
use crate::execution::command::{
    format_command_json, format_command_text, resolve_cwd, run_command, CommandResult,
};
use crate::execution::policy::ShellPolicy;
use crate::execution::test::{exec_test, ExecTestOptions};

#[derive(Debug, Subcommand)]
pub enum ExecCmd {
    /// Run a subprocess under ShellPolicy.
    Command(ExecCommandArgs),
    /// Build the project (cargo / npm / make).
    Build(ExecBuildArgs),
    /// Run tests (cargo / pytest / npm).
    Test(ExecTestArgs),
    /// Orchestrate build/test/deps (lint/format — P8).
    Check(ExecCheckArgs),
}

pub fn run(cmd: ExecCmd) -> ExitCode {
    match cmd {
        ExecCmd::Command(a) => command_cmd(a),
        ExecCmd::Build(a) => build_cmd(a),
        ExecCmd::Test(a) => test_cmd(a),
        ExecCmd::Check(a) => check_cmd(a),
    }
}

fn parse_env_pairs(pairs: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut m = BTreeMap::new();
    for p in pairs {
        let (k, v) = p
            .split_once('=')
            .ok_or_else(|| format!("invalid --env {p:?}; expected KEY=VALUE"))?;
        m.insert(k.to_string(), v.to_string());
    }
    Ok(m)
}

/// Verbose help for `exec command` — documents ShellPolicy behavior
/// (D3) plus exit codes without leaking secrets.
const EXEC_COMMAND_AFTER_HELP: &str = "\
ShellPolicy — which commands are allowed:\n  * allowlist: pass --allow-cmd <BIN> (repeatable), or set RTOOLS_ALLOW_CMDS\n    env (comma-separated). Empty allowlist denies every binary.\n  * denylist: argv joined with spaces is rejected if it contains dangerous\n    substrings (e.g. `rm -rf /`, `sudo`, `mkfs`, `dd of=/dev/`).\n  * workspace confinement: --cwd must resolve inside --workspace.\n  * env sanitization: keys matching AWS_, AZURE_, GOOGLE_, SSH_, *_TOKEN,\n    *_KEY, *_SECRET or known secret names (GITHUB_TOKEN, OPENAI_API_KEY,\n    ANTHROPIC_API_KEY, ROUTERAI_SECRETS_KEY) are stripped.\n\nFor file/read/search operations, prefer the dedicated subcommands\n(`rtools fs read`, `rtools search text`, …) over shelling out.\n\nExit codes:\n  0    success\n  1    runtime error (io, parse, domain error)\n  2    invalid arguments / unsupported format (incl. deprecated features)\n  N    the executed command exited with code N (1-255); 124 on timeout\n       (the report is still printed before exiting)";

#[derive(Debug, Args)]
#[command(after_help = EXEC_COMMAND_AFTER_HELP)]
pub struct ExecCommandArgs {
    /// Allowed binaries (repeatable). If empty, uses RTOOLS_ALLOW_CMDS env.
    #[arg(long = "allow-cmd", value_name = "BIN")]
    pub allow_cmds: Vec<String>,
    #[arg(long, default_value = ".")]
    pub cwd: String,
    #[arg(long, default_value_t = 60)]
    pub timeout_seconds: u64,
    /// Environment variable overrides (KEY=VALUE, repeatable).
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// argv (everything after `--`).
    #[arg(trailing_var_arg = true, required = true)]
    pub command: Vec<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn command_cmd(args: ExecCommandArgs) -> ExitCode {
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
    let policy = if args.allow_cmds.is_empty() {
        ShellPolicy::from_env()
    } else {
        ShellPolicy::with_allowed(args.allow_cmds.iter().cloned())
    };
    let cwd_abs = match resolve_cwd(ctx.workspace(), &args.cwd) {
        Ok(p) => p,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let env = match parse_env_pairs(&args.env) {
        Ok(m) => m,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let timeout = Duration::from_secs(args.timeout_seconds.max(1));
    let result = match run_command(
        &policy,
        ctx.workspace(),
        &cwd_abs,
        &args.command,
        timeout,
        &env,
        None,
    ) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    print_command(&result, fmt, args.common.pretty, args.common.quiet)
}

/// Translate a child command's result into the CLI exit code (BUG-04): a
/// non-zero child exit code or a timeout is reported as a non-zero CLI exit
/// code, while the report itself is still printed.
fn command_exit_code(exit_code: i32, timed_out: bool) -> ExitCode {
    if timed_out {
        ExitCode::from(124)
    } else if exit_code == 0 {
        ExitCode::SUCCESS
    } else if (1..=255).contains(&exit_code) {
        ExitCode::from(exit_code as u8)
    } else {
        ExitCode::from(1)
    }
}

fn print_command(result: &CommandResult, fmt: ReportFormat, pretty: bool, quiet: bool) -> ExitCode {
    let child_exit = command_exit_code(result.exit_code, result.timed_out);
    match fmt {
        ReportFormat::Text => {
            print!("{}", format_command_text(result));
            child_exit
        }
        ReportFormat::Json => match format_command_json(result, pretty) {
            Ok(s) => {
                println!("{s}");
                child_exit
            }
            Err(e) => {
                if !quiet {
                    eprintln!("error: {e}");
                }
                ExitCode::from(1)
            }
        },
        ReportFormat::Csv | ReportFormat::Ndjson => {
            crate::cli::reject_unsupported_format("exec command", fmt, quiet)
        }
    }
}

#[derive(Debug, Args)]
pub struct ExecBuildArgs {
    #[arg(long = "allow-cmd", value_name = "BIN")]
    pub allow_cmds: Vec<String>,
    #[arg(long, default_value = ".")]
    pub path: String,
    #[arg(long, default_value = "auto")]
    pub kind: String,
    #[arg(long)]
    pub target: Option<String>,
    #[arg(long)]
    pub release: bool,
    #[arg(long = "feature", value_name = "FEATURE")]
    pub features: Vec<String>,
    #[arg(long, default_value_t = 300)]
    pub timeout_seconds: u64,
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn build_cmd(args: ExecBuildArgs) -> ExitCode {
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
    let policy = if args.allow_cmds.is_empty() {
        ShellPolicy::from_env()
    } else {
        ShellPolicy::with_allowed(args.allow_cmds.iter().cloned())
    };
    let env = match parse_env_pairs(&args.env) {
        Ok(m) => m,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let opts = ExecBuildOptions {
        path: args.path,
        kind: args.kind,
        target: args.target,
        release: args.release,
        features: args.features,
        timeout_seconds: args.timeout_seconds,
        cwd: String::new(),
        env,
    };
    let report = match exec_build(&ctx, opts, &policy) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let child_exit = command_exit_code(report.result.exit_code, report.result.timed_out);
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::execution::build::format_text(&report));
            child_exit
        }
        ReportFormat::Json => {
            match crate::execution::build::format_json(&report, args.common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    child_exit
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        ReportFormat::Csv | ReportFormat::Ndjson => {
            crate::cli::reject_unsupported_format("exec build", fmt, args.common.quiet)
        }
    }
}

#[derive(Debug, Args)]
pub struct ExecTestArgs {
    #[arg(long = "allow-cmd", value_name = "BIN")]
    pub allow_cmds: Vec<String>,
    #[arg(long, default_value = ".")]
    pub path: String,
    #[arg(long, default_value = "auto")]
    pub kind: String,
    #[arg(long)]
    pub filter: Option<String>,
    #[arg(long, default_value_t = 300)]
    pub timeout_seconds: u64,
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn test_cmd(args: ExecTestArgs) -> ExitCode {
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
    let policy = if args.allow_cmds.is_empty() {
        ShellPolicy::from_env()
    } else {
        ShellPolicy::with_allowed(args.allow_cmds.iter().cloned())
    };
    let env = match parse_env_pairs(&args.env) {
        Ok(m) => m,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(2);
        }
    };
    let opts = ExecTestOptions {
        path: args.path,
        kind: args.kind,
        filter: args.filter,
        timeout_seconds: args.timeout_seconds,
        cwd: String::new(),
        env,
    };
    let report = match exec_test(&ctx, opts, &policy) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let child_exit = command_exit_code(report.exit_code, report.timed_out);
    match fmt {
        ReportFormat::Text => {
            print!("{}", crate::execution::test::format_text(&report));
            child_exit
        }
        ReportFormat::Json => {
            match crate::execution::test::format_json(&report, args.common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    child_exit
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        ReportFormat::Csv | ReportFormat::Ndjson => {
            crate::cli::reject_unsupported_format("exec test", fmt, args.common.quiet)
        }
    }
}

#[derive(Debug, Args)]
pub struct ExecCheckArgs {
    #[arg(long = "allow-cmd", value_name = "BIN")]
    pub allow_cmds: Vec<String>,
    #[arg(default_value = ".")]
    pub path: String,
    #[arg(long = "check", value_name = "NAME")]
    pub checks: Vec<String>,
    #[arg(long, default_value_t = 600)]
    pub timeout_seconds: u64,
    #[command(flatten)]
    pub common: CommonArgs,
}

fn check_cmd(args: ExecCheckArgs) -> ExitCode {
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
    let policy = if args.allow_cmds.is_empty() {
        ShellPolicy::from_env()
    } else {
        ShellPolicy::with_allowed(args.allow_cmds.iter().cloned())
    };
    let opts = ExecCheckOptions {
        path: args.path,
        checks: args.checks,
        timeout_seconds: args.timeout_seconds,
    };
    let report = match exec_check(&ctx, opts, &policy) {
        Ok(r) => r,
        Err(e) => {
            if !args.common.quiet {
                eprintln!("error: {e}");
            }
            return ExitCode::from(1);
        }
    };
    let ok = report.passed;
    let code = match fmt {
        ReportFormat::Text => {
            print!("{}", crate::execution::check::format_text(&report));
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        ReportFormat::Json => {
            match crate::execution::check::format_json(&report, args.common.pretty) {
                Ok(s) => {
                    println!("{s}");
                    if ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(e) => {
                    if !args.common.quiet {
                        eprintln!("error: {e}");
                    }
                    ExitCode::from(1)
                }
            }
        }
        ReportFormat::Csv | ReportFormat::Ndjson => {
            crate::cli::reject_unsupported_format("exec check", fmt, args.common.quiet)
        }
    };
    code
}
