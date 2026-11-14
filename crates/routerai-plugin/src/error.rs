//! Plugin-specific error constructors.

use routerai_errors::{ErrorCategory, ErrorCode, ErrorSeverity, UnifiedError};

fn make(code: ErrorCode, message: impl Into<String>) -> UnifiedError {
    UnifiedError::new(code, ErrorCategory::Plugin, ErrorSeverity::Warning, message)
}

/// Manifest failed validation.
pub fn invalid_manifest(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::PluginInvalidManifest, message)
}

/// Plugin id is not registered.
pub fn not_found(id: impl Into<String>) -> UnifiedError {
    make(
        ErrorCode::PluginNotFound,
        format!("plugin not found: {}", id.into()),
    )
}

/// Loading or lifecycle hook failed.
pub fn load_failed(id: impl Into<String>, message: impl Into<String>) -> UnifiedError {
    make(
        ErrorCode::PluginLoadFailed,
        format!("plugin {} failed to load: {}", id.into(), message.into()),
    )
}

/// Dependency missing, version mismatch or cycle.
pub fn dependency_failed(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::PluginDependencyFailed, message)
}

/// Requested permission denied by the security policy.
pub fn permission_denied(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::PluginPermissionDenied, message)
}

/// Duplicate registration or unsafe unload.
pub fn conflict(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::PluginConflict, message)
}
