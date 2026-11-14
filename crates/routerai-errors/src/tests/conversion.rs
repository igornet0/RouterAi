use crate::{
    conversion::IntoUnifiedError,
    ErrorCode,
};

#[test]
fn io_error_conversion() {
    let original = std::io::Error::from(
        std::io::ErrorKind::NotFound
    );

    let error = original.into_unified_error();

    assert_eq!(error.code, ErrorCode::FsNotFound);
    assert!(error.source.is_some());
}

#[test]
fn json_error_conversion() {
    let original = serde_json::from_str::<serde_json::Value>(
        "{ invalid json"
    )
    .unwrap_err();

    let error = original.into_unified_error();

    assert_eq!(error.code, ErrorCode::ToolInvalidInput);
}