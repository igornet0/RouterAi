use std::process::ExitCode;

use clap::{Parser, Subcommand};
use rtools::cli::tree::{self as tree_cli, TreeArgs};

#[derive(Parser)]
#[command(
    name = "rtools",
    version,
    about = "RouterAi developer tools",
    long_about = "Developer tools for the RouterAi workspace.\n\nSee docs/Tools/Tree.md for the full `tree` reference."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Scan a directory tree and report per-file stats.
    Tree(TreeArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Tree(args) => tree_cli::run(args),
    }
}