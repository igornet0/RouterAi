use std::io;

use crate::{
    category::ErrorCategory,
    code::ErrorCode,
    error::{Result, UnifiedError},
    retry::RetryPolicy,
    severity::ErrorSeverity,
};

pub trait IntoUnifiedError {
    fn into_unified_error(self) -> UnifiedError;
}

impl IntoUnifiedError for io::Error {
    fn into_unified_error(self) -> UnifiedError {
        let code = match self.kind() {
            io::ErrorKind::NotFound => ErrorCode::FsNotFound,
            io::ErrorKind::PermissionDenied => ErrorCode::FsPermissionDenied,
            io::ErrorKind::TimedOut => ErrorCode::NetworkTimeout,
            _ => ErrorCode::FsReadFailed,
        };

        let message = self.to_string();

        UnifiedError::new(
            code,
            ErrorCategory::Filesystem,
            ErrorSeverity::Error,
            message,
        )
        .with_source(self)
    }
}

impl IntoUnifiedError for serde_json::Error {
    fn into_unified_error(self) -> UnifiedError {
        UnifiedError::new(
            ErrorCode::ToolInvalidInput,
            ErrorCategory::Tool,
            ErrorSeverity::Warning,
            "JSON serialization or deserialization failed",
        )
        .with_source(self)
    }
}

pub fn map_io_error<T>(result: io::Result<T>) -> Result<T> {
    result.map_err(IntoUnifiedError::into_unified_error)
}

pub fn map_json_error<T>(
    result: serde_json::Result<T>,
) -> Result<T> {
    result.map_err(IntoUnifiedError::into_unified_error)
}

pub fn network_timeout(message: impl Into<String>) -> UnifiedError {
    UnifiedError::new(
        ErrorCode::NetworkTimeout,
        ErrorCategory::Network,
        ErrorSeverity::Error,
        message,
    )
    .with_retry(RetryPolicy::Exponential {
        max_attempts: 3,
        initial_delay_ms: 500,
        max_delay_ms: 10_000,
    })
}