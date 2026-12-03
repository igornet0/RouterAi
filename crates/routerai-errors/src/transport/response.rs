use serde::Serialize;

use super::envelope::ErrorEnvelope;

#[derive(Debug, Clone, Serialize)]
pub struct ErrorResponse {
    pub error: ErrorEnvelope,
}

impl From<ErrorEnvelope> for ErrorResponse {
    fn from(error: ErrorEnvelope) -> Self {
        Self { error }
    }
}
