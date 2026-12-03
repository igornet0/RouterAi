//! Shared security primitives for RouterAI core and extensions.
//!
//! This crate deliberately has no dependency on the runtime, plugins or skills.
//! It defines the single permission vocabulary used by tools, plugins and skills,
//! the operator security policy, and a small async execution sandbox.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod permission;
pub mod policy;
pub mod sandbox;

pub use permission::{Permission, Permissions};
pub use policy::{PolicyDecision, SecurityPolicy};
pub use sandbox::{Sandbox, SandboxError, SandboxLimits};
