use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    category::ErrorCategory,
    code::ErrorCode,
    context::ErrorContext,
    error::{ErrorId, UnifiedError},
    severity::ErrorSeverity,
};

use super::super::retry::RetryPolicy;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorEnvelope {
    pub id: ErrorId,

    pub code: ErrorCode,
    pub category: ErrorCategory,
    pub severity: ErrorSeverity,

    pub message: String,

    pub retryable: bool,
    pub retry: RetryPolicy,

    pub context: ErrorContext,

    pub timestamp: DateTime<Utc>,
}

impl From<&UnifiedError> for ErrorEnvelope {
    fn from(error: &UnifiedError) -> Self {
        Self {
            id: error.id.clone(),

            code: error.code,
            category: error.category,
            severity: error.severity,

            message: error.message.clone(),

            retryable: error.is_retryable(),
            retry: (*error.retry).clone(),

            context: (*error.context).clone(),

            timestamp: error.timestamp,
        }
    }
}
