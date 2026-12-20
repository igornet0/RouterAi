pub mod category;
pub mod code;
pub mod context;
pub mod conversion;
pub mod error;
pub mod reporting;
pub mod retry;
pub mod severity;
pub mod source;
pub mod transport;

#[cfg(test)]
mod tests;

pub use category::ErrorCategory;
pub use code::ErrorCode;
pub use context::ErrorContext;
pub use error::{ErrorId, Result, UnifiedError};
pub use retry::RetryPolicy;
pub use severity::ErrorSeverity;
pub use transport::{ErrorEnvelope, ErrorResponse};
