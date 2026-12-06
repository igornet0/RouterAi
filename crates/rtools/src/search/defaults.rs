//! Per-subcommand default `--include` filters.
//!
//! Historically, only `search symbols` had default extension globs; the other
//! three subcommands had none. That behavior is preserved here so the
//! single source of truth is one module. Any future change to a default
//! must happen in exactly one place.

/// Default `--include` globs for `search symbols`.
///
/// Only `search symbols` applies default extension filters, matching the
/// pre-PR-4 behavior. Pass `--include <GLOBS>` to override.
pub const DEFAULT_INCLUDE_SYMBOLS: &[&str] = &["*.rs", "*.py", "*.js", "*.ts", "*.tsx"];

/// Default `--include` globs for `search text`.
///
/// `search text` deliberately applies **no** default include filter — every
/// file (subject to gitignore / hidden rules) is a candidate. Pass
/// `--include <GLOBS>` to restrict.
pub const DEFAULT_INCLUDE_TEXT: &[&str] = &[];

/// Default `--include` globs for `search references`.
///
/// `search references` deliberately applies **no** default extension filter
/// — symbols may appear in any language. Pass `--include <GLOBS>` to
/// restrict.
pub const DEFAULT_INCLUDE_REFERENCES: &[&str] = &[];

/// Sentinel for `search files`.
///
/// `search files` has no `--include` flag — scoping is done via `--name`
/// (glob) and `--extension`. This constant exists only to keep the four
/// subcommands documented consistently.
pub const DEFAULT_INCLUDE_FILES: &[&str] = &[];
