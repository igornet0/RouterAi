use crate::error::UnifiedError;

pub struct ErrorFormatter;

impl ErrorFormatter {
    pub fn compact(error: &UnifiedError) -> String {
        format!(
            "[{}] {}",
            error.code.as_str(),
            error.message
        )
    }

    pub fn detailed(error: &UnifiedError) -> String {
        format!(
            "Error ID: {}\n\
             Code: {}\n\
             Category: {:?}\n\
             Severity: {:?}\n\
             Message: {}\n\
             Component: {:?}\n\
             Operation: {:?}\n\
             Trace ID: {:?}\n\
             Retryable: {}",
            error.id,
            error.code.as_str(),
            error.category,
            error.severity,
            error.message,
            error.context.component,
            error.context.operation,
            error.context.trace_id,
            error.is_retryable(),
        )
    }
}