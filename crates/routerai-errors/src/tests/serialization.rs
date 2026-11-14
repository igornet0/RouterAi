use crate::{
    ErrorEnvelope,
    UnifiedError,
};

#[test]
fn error_serialization() {
    let error = UnifiedError::tool_not_found("git.diff");

    let envelope = ErrorEnvelope::from(&error);

    let json = serde_json::to_string(&envelope).unwrap();

    assert!(json.contains("TOOL_NOT_FOUND"));
    assert!(json.contains("git.diff"));
}