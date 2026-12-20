//! Shared security primitives for RouterAI core and extensions.
//!
//! This crate deliberately has no dependency on the runtime, plugins or skills.
//! It defines the single permission vocabulary used by tools, plugins and skills,
//! the operator security policy, and a small async execution sandbox.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod approval;
pub mod command;
pub mod context;
pub mod fs_guard;
pub mod path;
pub mod permission;
pub mod policy;
pub mod sandbox;

pub use approval::{
    ApprovalMode, PermissionDecision, PermissionGrant, PermissionRequest, PermissionRequestStatus,
    PermissionResource, PermissionRisk, ResourceKind,
};
pub use command::{check_url, should_sanitize_env, CommandGuard, CommandGuardError};
pub use context::{CancelSignal, ProgressReporter, ToolCallContext};
pub use fs_guard::{is_secret_relative, FsGuard, FsGuardError};
pub use path::{PathGuard, PathGuardError};
pub use permission::{Permission, Permissions};
pub use policy::{PolicyDecision, SecurityPolicy};
pub use sandbox::{Sandbox, SandboxError, SandboxLimits};
