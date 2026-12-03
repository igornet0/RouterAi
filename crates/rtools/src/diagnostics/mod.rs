//! `diagnostics.*` — normalized errors, source context, structural health.

pub mod agent;
pub mod error;
pub mod errors;
pub mod explain;
pub mod health;

pub use error::DiagError;
pub use errors::{diag_errors, DiagEntry, DiagErrorsOptions, DiagErrorsReport, DiagSummary};
pub use explain::{diag_explain, DiagExplainOptions, DiagExplainReport};
pub use health::{diag_health, DiagHealthOptions, DiagHealthReport};
