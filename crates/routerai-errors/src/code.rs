use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    // Runtime
    RuntimeExecutionFailed,
    RuntimeTimeout,
    RuntimeCancelled,

    // Generic lookup
    NotFound,

    // Tools
    ToolNotFound,
    ToolExecutionFailed,
    ToolPermissionDenied,
    ToolInvalidInput,
    ToolOutputInvalid,

    // Filesystem
    FsNotFound,
    FsPermissionDenied,
    FsReadFailed,
    FsWriteFailed,
    FsDeleteFailed,

    // Execution
    CommandFailed,
    CommandTimeout,

    // Git
    GitNotRepository,
    GitOperationFailed,
    GitConflict,

    // Request / state conflicts (e.g. active run already exists)
    Conflict,

    // Network
    NetworkUnavailable,
    NetworkTimeout,
    NetworkRequestFailed,

    // Providers
    ProviderUnavailable,
    ProviderRateLimited,
    ProviderInvalidResponse,
    ProviderAuthenticationFailed,

    // Storage
    StorageUnavailable,
    StorageCorrupted,
    StorageOperationFailed,

    // Budget
    BudgetExceeded,

    // Security
    SecurityViolation,
    AccessDenied,

    // Extensions
    PluginNotFound,
    PluginInvalidManifest,
    PluginLoadFailed,
    PluginDependencyFailed,
    PluginPermissionDenied,
    PluginConflict,
    SkillNotFound,
    SkillInvalidManifest,
    SkillLoadFailed,
    SkillDependencyFailed,
    SkillPermissionDenied,

    // Configuration
    ConfigurationInvalid,

    // Internal
    InternalError,
}
