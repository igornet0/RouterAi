use crate::{
    ErrorCategory,
    ErrorCode,
    ErrorSeverity,
    UnifiedError,
};

#[test]
fn error_classification() {
    let error = UnifiedError::tool_not_found("filesystem.read");

    assert_eq!(error.code, ErrorCode::ToolNotFound);
    assert_eq!(error.category, ErrorCategory::Tool);
    assert_eq!(error.severity, ErrorSeverity::Warning);
}

#[test]
fn error_context_is_preserved() {
    let error = UnifiedError::internal("Test")
        .with_context(
            crate::ErrorContext::new()
                .component("routerai")
                .operation("execute"),
        );

    assert_eq!(
        error.context.component.as_deref(),
        Some("routerai")
    );
}