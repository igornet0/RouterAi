//! Skill-specific error constructors.

use routerai_errors::{ErrorCategory, ErrorCode, ErrorSeverity, UnifiedError};

fn make(code: ErrorCode, message: impl Into<String>) -> UnifiedError {
    UnifiedError::new(code, ErrorCategory::Skill, ErrorSeverity::Warning, message)
}

/// Manifest failed validation.
pub fn invalid_manifest(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::SkillInvalidManifest, message)
}

/// Skill id is not registered.
pub fn not_found(id: impl Into<String>) -> UnifiedError {
    make(
        ErrorCode::SkillNotFound,
        format!("skill not found: {}", id.into()),
    )
}

/// Instructions or resources could not be loaded.
pub fn load_failed(id: impl Into<String>, message: impl Into<String>) -> UnifiedError {
    make(
        ErrorCode::SkillLoadFailed,
        format!("skill {} failed to load: {}", id.into(), message.into()),
    )
}

/// Missing dependency, version mismatch or cycle.
pub fn dependency_failed(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::SkillDependencyFailed, message)
}

/// Agent permissions do not cover the skill's requirements.
pub fn permission_denied(message: impl Into<String>) -> UnifiedError {
    make(ErrorCode::SkillPermissionDenied, message)
}
