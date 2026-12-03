pub mod agent;
pub mod error;
pub mod files;
pub mod references;
pub mod references_ast;
pub mod symbols;
pub mod symbols_ast;
pub mod text;

pub use error::SearchError;
pub use files::{SearchFileHit, SearchFilesOptions, SearchFilesReport};
pub use references::{Reference, SearchReferencesOptions, SearchReferencesReport};
pub use symbols::{SearchSymbolsOptions, SearchSymbolsReport, Symbol};
pub use text::{SearchTextOptions, SearchTextReport, TextMatch};
