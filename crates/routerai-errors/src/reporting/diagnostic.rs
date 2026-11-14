use crate::error::UnifiedError;

#[derive(Debug, Clone)]
pub struct ErrorDiagnostic {
    pub error_id: String,
    pub code: String,
    pub message: String,
    pub source_message: Option<String>,
}

impl ErrorDiagnostic {
    pub fn from_error(error: &UnifiedError) -> Self {
        Self {
            error_id: error.id.to_string(),
            code: error.code.as_str().to_string(),
            message: error.message.clone(),
            source_message: error
                .source
                .as_ref()
                .map(|source| source.to_string()),
        }
    }
}