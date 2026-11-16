//! `rtools project` subcommands.
//!
//! `tree` is an alias for `rtools tree` (stable, P0).
//! Other subcommands are stubs; real options arrive in P5.

use std::process::ExitCode;

use clap::Subcommand;

use crate::cli::tree::{self as tree_cli, TreeArgs};
use crate::cli::{not_implemented, StubArgs};

#[derive(Debug, Subcommand)]
pub enum ProjectCmd {
    /// Scan a directory tree (alias for `rtools tree`).
    Tree(TreeArgs),
    /// Project scan (planned for P5).
    Scan(StubArgs),
    /// Project structure (planned for P5).
    Structure(StubArgs),
    /// Dependency list (planned for P5).
    Dependencies(StubArgs),
    /// Symbols (planned for P5).
    Symbols(StubArgs),
    /// Project kind detection (planned for P5).
    Detect(StubArgs),
}

pub fn run(cmd: ProjectCmd) -> ExitCode {
    match cmd {
        ProjectCmd::Tree(args) => tree_cli::run(args),
        ProjectCmd::Scan(_) => not_implemented("project", "scan"),
        ProjectCmd::Structure(_) => not_implemented("project", "structure"),
        ProjectCmd::Dependencies(_) => not_implemented("project", "dependencies"),
        ProjectCmd::Symbols(_) => not_implemented("project", "symbols"),
        ProjectCmd::Detect(_) => not_implemented("project", "detect"),
    }
}