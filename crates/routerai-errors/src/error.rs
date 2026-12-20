use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    category::ErrorCategory, code::ErrorCode, context::ErrorContext, retry::RetryPolicy,
    severity::ErrorSeverity, source::BoxError,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ErrorId(pub Uuid);

impl ErrorId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ErrorId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ErrorId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub struct UnifiedError {
    pub id: ErrorId,

    pub code: ErrorCode,
    pub category: ErrorCategory,
    pub severity: ErrorSeverity,

    pub message: String,

    pub context: Box<ErrorContext>,

    pub retry: Box<RetryPolicy>,

    pub timestamp: DateTime<Utc>,

    pub source: Option<BoxError>,
}

impl fmt::Debug for UnifiedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnifiedError")
            .field("id", &self.id)
            .field("code", &self.code)
            .field("category", &self.category)
            .field("severity", &self.severity)
            .field("message", &self.message)
            .field("context", &self.context)
            .field("retry", &self.retry)
            .finish()
    }
}

impl fmt::Display for UnifiedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{:?}] {}: {}",
            self.category,
            self.code.as_str(),
            self.message
        )
    }
}

impl std::error::Error for UnifiedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_deref().map(|e| e as _)
    }
}

impl UnifiedError {
    pub fn new(
        code: ErrorCode,
        category: ErrorCategory,
        severity: ErrorSeverity,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id: ErrorId::new(),
            code,
            category,
            severity,
            message: message.into(),
            context: Box::default(),
            retry: Box::default(),
            timestamp: Utc::now(),
            source: None,
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::ConfigurationInvalid,
            ErrorCategory::Configuration,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::NotFound,
            ErrorCategory::Runtime,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::AccessDenied,
            ErrorCategory::Security,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn policy_violation(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::SecurityViolation,
            ErrorCategory::Security,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn budget_exceeded(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::BudgetExceeded,
            ErrorCategory::Budget,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn cancelled() -> Self {
        Self::new(
            ErrorCode::RuntimeCancelled,
            ErrorCategory::Runtime,
            ErrorSeverity::Info,
            "Operation cancelled",
        )
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::RuntimeTimeout,
            ErrorCategory::Runtime,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::StorageOperationFailed,
            ErrorCategory::Storage,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn tool_failed(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::ToolExecutionFailed,
            ErrorCategory::Tool,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn model_failed(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::ProviderUnavailable,
            ErrorCategory::Provider,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn serialization(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::InternalError,
            ErrorCategory::Internal,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn with_context(mut self, context: ErrorContext) -> Self {
        *self.context = context;
        self
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        *self.retry = retry;
        self
    }

    pub fn with_source<E>(mut self, source: E) -> Self
    where
        E: std::error::Error + Send + Sync + 'static,
    {
        self.source = Some(Box::new(source));
        self
    }

    pub fn with_boxed_source(mut self, source: BoxError) -> Self {
        self.source = Some(source);
        self
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::InternalError,
            ErrorCategory::Internal,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn tool_not_found(tool_id: impl Into<String>) -> Self {
        let tool_id = tool_id.into();

        Self::new(
            ErrorCode::ToolNotFound,
            ErrorCategory::Tool,
            ErrorSeverity::Warning,
            format!("Tool not found: {tool_id}"),
        )
        .with_context(
            ErrorContext::new()
                .component("rtools.registry")
                .operation("lookup_tool")
                .tool_id(tool_id),
        )
    }

    pub fn permission_denied(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::ToolPermissionDenied,
            ErrorCategory::Security,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::ProviderRateLimited,
            ErrorCategory::Runtime,
            ErrorSeverity::Warning,
            message,
        )
        .with_retry(RetryPolicy::Exponential {
            max_attempts: 3,
            initial_delay_ms: 1_000,
            max_delay_ms: 10_000,
        })
    }

    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::ProviderUnavailable,
            ErrorCategory::Runtime,
            ErrorSeverity::Error,
            message,
        )
        .with_retry(RetryPolicy::Exponential {
            max_attempts: 3,
            initial_delay_ms: 250,
            max_delay_ms: 5_000,
        })
    }

    pub fn storage_corrupted(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::StorageCorrupted,
            ErrorCategory::Storage,
            ErrorSeverity::Critical,
            message,
        )
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::Conflict,
            ErrorCategory::Runtime,
            ErrorSeverity::Warning,
            message,
        )
    }

    pub fn git_not_repository(path: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::GitNotRepository,
            ErrorCategory::Git,
            ErrorSeverity::Warning,
            format!("not a git repository: {}", path.into()),
        )
    }

    pub fn git_failed(message: impl Into<String>) -> Self {
        Self::new(
            ErrorCode::GitOperationFailed,
            ErrorCategory::Git,
            ErrorSeverity::Error,
            message,
        )
    }

    pub fn is_retryable(&self) -> bool {
        self.retry.retryable()
    }

    /// True for cooperative cancellation (`ErrorCode::RuntimeCancelled`).
    pub fn is_cancelled(&self) -> bool {
        self.code == ErrorCode::RuntimeCancelled
    }

    /// True for any timeout-class failure.
    pub fn is_timeout(&self) -> bool {
        matches!(
            self.code,
            ErrorCode::RuntimeTimeout | ErrorCode::NetworkTimeout | ErrorCode::CommandTimeout
        )
    }
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        use ErrorCode::*;

        match self {
            RuntimeExecutionFailed => "RUNTIME_EXECUTION_FAILED",
            RuntimeTimeout => "RUNTIME_TIMEOUT",
            RuntimeCancelled => "RUNTIME_CANCELLED",

            NotFound => "NOT_FOUND",

            ToolNotFound => "TOOL_NOT_FOUND",
            ToolExecutionFailed => "TOOL_EXECUTION_FAILED",
            ToolPermissionDenied => "TOOL_PERMISSION_DENIED",
            ToolInvalidInput => "TOOL_INVALID_INPUT",
            ToolOutputInvalid => "TOOL_OUTPUT_INVALID",

            FsNotFound => "FS_NOT_FOUND",
            FsPermissionDenied => "FS_PERMISSION_DENIED",
            FsReadFailed => "FS_READ_FAILED",
            FsWriteFailed => "FS_WRITE_FAILED",
            FsDeleteFailed => "FS_DELETE_FAILED",

            CommandFailed => "COMMAND_FAILED",
            CommandTimeout => "COMMAND_TIMEOUT",

            GitNotRepository => "GIT_NOT_REPOSITORY",
            GitOperationFailed => "GIT_OPERATION_FAILED",
            GitConflict => "GIT_CONFLICT",

            Conflict => "CONFLICT",

            NetworkUnavailable => "NETWORK_UNAVAILABLE",
            NetworkTimeout => "NETWORK_TIMEOUT",
            NetworkRequestFailed => "NETWORK_REQUEST_FAILED",

            ProviderUnavailable => "PROVIDER_UNAVAILABLE",
            ProviderRateLimited => "PROVIDER_RATE_LIMITED",
            ProviderInvalidResponse => "PROVIDER_INVALID_RESPONSE",
            ProviderAuthenticationFailed => "PROVIDER_AUTHENTICATION_FAILED",

            StorageUnavailable => "STORAGE_UNAVAILABLE",
            StorageCorrupted => "STORAGE_CORRUPTED",
            StorageOperationFailed => "STORAGE_OPERATION_FAILED",

            BudgetExceeded => "BUDGET_EXCEEDED",

            SecurityViolation => "SECURITY_VIOLATION",
            AccessDenied => "ACCESS_DENIED",

            PluginNotFound => "PLUGIN_NOT_FOUND",
            PluginInvalidManifest => "PLUGIN_INVALID_MANIFEST",
            PluginLoadFailed => "PLUGIN_LOAD_FAILED",
            PluginDependencyFailed => "PLUGIN_DEPENDENCY_FAILED",
            PluginPermissionDenied => "PLUGIN_PERMISSION_DENIED",
            PluginConflict => "PLUGIN_CONFLICT",

            SkillNotFound => "SKILL_NOT_FOUND",
            SkillInvalidManifest => "SKILL_INVALID_MANIFEST",
            SkillLoadFailed => "SKILL_LOAD_FAILED",
            SkillDependencyFailed => "SKILL_DEPENDENCY_FAILED",
            SkillPermissionDenied => "SKILL_PERMISSION_DENIED",

            ConfigurationInvalid => "CONFIGURATION_INVALID",

            InternalError => "INTERNAL_ERROR",
        }
    }
}

pub type Result<T> = std::result::Result<T, UnifiedError>;
