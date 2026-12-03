//! RouterAI plugin system: manifests, lifecycle, registry, permissions and host API.
//!
//! # Scope
//!
//! This crate implements **in-process, compiled-in** plugins. A plugin is a Rust
//! value implementing [`Plugin`]; it is registered with a [`PluginFactory`], then
//! loaded, started, stopped and unloaded through [`PluginRegistry`].
//!
//! Dynamic loading of native libraries is intentionally not implemented: it would
//! require `unsafe` and a stable ABI. Out-of-process/WASM runners can implement the
//! same [`Plugin`] contract later without changing the core.
//!
//! Isolation today is cooperative: permission checks at the host boundary,
//! per-plugin sandboxes (timeout, concurrency, call budget) and a validated manifest.
//! There is no memory or OS-level sandbox.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

pub mod error;
pub mod host;
pub mod manifest;
pub mod plugin;
pub mod registry;

pub use error::{
    conflict, dependency_failed, invalid_manifest, load_failed, not_found, permission_denied,
};
pub use host::{MemoryPluginHost, PluginHost, PluginLogLevel, PluginLogRecord, ScopedHost};
pub use manifest::{PluginDependency, PluginManifest, PLUGIN_API_VERSION};
pub use plugin::{
    Plugin, PluginCallContext, PluginContext, PluginFactory, PluginState, PluginToolContribution,
    PluginToolHandler,
};
pub use registry::{LoadedPlugin, PluginRegistry};
