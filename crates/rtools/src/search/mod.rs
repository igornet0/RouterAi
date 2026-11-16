pub mod agent;
pub mod error;
pub mod files;
pub mod text;

pub use error::SearchError;
pub use files::{SearchFileHit, SearchFilesOptions, SearchFilesReport};
pub use text::{SearchTextOptions, SearchTextReport, TextMatch};