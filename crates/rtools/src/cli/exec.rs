//! `rtools exec` subcommands. P0 stubs; real options arrive in P3.

use std::process::ExitCode;

use clap::Subcommand;

use crate::cli::{not_implemented, StubArgs};

#[derive(Debug, Subcommand)]
pub enum ExecCmd {
    /// Run a command (planned for P3).
    Command(StubArgs),
    /// Build the project (planned for P3).
    Build(StubArgs),
    /// Collect diagnostics (planned for P3).
    Diagnostics(StubArgs),
}

pub fn run(cmd: ExecCmd) -> ExitCode {
    match cmd {
        ExecCmd::Command(_) => not_implemented("exec", "command"),
        ExecCmd::Build(_) => not_implemented("exec", "build"),
        ExecCmd::Diagnostics(_) => not_implemented("exec", "diagnostics"),
    }
}