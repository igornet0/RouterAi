use crate::{
    transport::serialization::serialize_error,
    UnifiedError,
};

#[test]
fn transport_does_not_expose_source() {
    let error = UnifiedError::internal("Internal failure")
        .with_source(
            std::io::Error::other("SECRET_INTERNAL_DETAILS")
        );

    let json = serialize_error(&error).unwrap();

    assert!(!json.contains("SECRET_INTERNAL_DETAILS"));
    assert!(json.contains("INTERNAL_ERROR"));
}