use std::process::ExitCode;

use clap::{Parser, Subcommand};
use rtools::cli::tree::{self as tree_cli, TreeArgs};
use rtools::cli::{code, diagnostics, exec, fs, git, project, search};

#[derive(Parser)]
#[command(
    name = "rtools",
    version,
    about = "RouterAi developer tools",
    long_about = "Developer tools for the RouterAi workspace.\n\n\
                  See docs/Tools/Tree.md for the `tree` subcommand reference."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Scan a directory tree and report per-file stats.
    Tree(TreeArgs),
    /// Filesystem tools (read/list/write/patch/delete).
    #[command(subcommand)]
    Fs(fs::FsCmd),
    /// Search tools (text/files/symbols/references).
    #[command(subcommand)]
    Search(search::SearchCmd),
    /// Code analysis tools (analyze/lint/format/diff).
    #[command(subcommand)]
    Code(code::CodeCmd),
    /// Execution tools (command/build/test/check).
    #[command(subcommand)]
    Exec(exec::ExecCmd),
    /// Git tools (status/diff/log/blame/branch/commit).
    #[command(subcommand)]
    Git(git::GitCmd),
    /// Project tools (scan/stats/anomalies/detect/structure/dependencies).
    #[command(subcommand)]
    Project(project::ProjectCmd),
    /// Diagnostics tools (errors/explain/health).
    #[command(subcommand)]
    Diagnostics(diagnostics::DiagnosticsCmd),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Tree(args) => tree_cli::run(args),
        Command::Fs(cmd) => fs::run(cmd),
        Command::Search(cmd) => search::run(cmd),
        Command::Code(cmd) => code::run(cmd),
        Command::Exec(cmd) => exec::run(cmd),
        Command::Git(cmd) => git::run(cmd),
        Command::Project(cmd) => project::run(cmd),
        Command::Diagnostics(cmd) => diagnostics::run(cmd),
    }
}
