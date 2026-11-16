//! `rtools git` subcommands. P0 stubs; real options arrive in P4.

use std::process::ExitCode;

use clap::Subcommand;

use crate::cli::{not_implemented, StubArgs};

#[derive(Debug, Subcommand)]
pub enum GitCmd {
    /// Repository status (planned for P4).
    Status(StubArgs),
    /// Diff (planned for P4).
    Diff(StubArgs),
    /// Commit history (planned for P4).
    History(StubArgs),
}

pub fn run(cmd: GitCmd) -> ExitCode {
    match cmd {
        GitCmd::Status(_) => not_implemented("git", "status"),
        GitCmd::Diff(_) => not_implemented("git", "diff"),
        GitCmd::History(_) => not_implemented("git", "history"),
    }
}