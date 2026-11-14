use serde::{Deserialize, Serialize};

use crate::error::{Result, UnifiedError};

use super::envelope::ErrorEnvelope;

pub fn serialize_error(
    error: &UnifiedError,
) -> Result<String> {
    let envelope = ErrorEnvelope::from(error);

    serde_json::to_string(&envelope)
        .map_err(|e| UnifiedError::internal(
            format!("Failed to serialize error: {e}")
        ))
}

pub fn deserialize_error(
    json: &str,
) -> Result<ErrorEnvelope> {
    serde_json::from_str(json)
        .map_err(|e| UnifiedError::internal(
            format!("Failed to deserialize error envelope: {e}")
        ))
}

pub fn serialize_pretty<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value)
        .map_err(|e| UnifiedError::internal(
            format!("Serialization failed: {e}")
        ))
}

pub fn deserialize<T: for<'de> Deserialize<'de>>(
    json: &str,
) -> Result<T> {
    serde_json::from_str(json)
        .map_err(|e| UnifiedError::internal(
            format!("Deserialization failed: {e}")
        ))
}