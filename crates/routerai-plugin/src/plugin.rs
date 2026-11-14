//! Plugin contract and tool contributions.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use routerai_errors::Result;
use routerai_security::{Permissions, Sandbox};

use crate::host::PluginHost;
use crate::manifest::PluginManifest;

/// Lifecycle state of a registered plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    /// Manifest and factory registered; no instance created.
    Registered,
    /// Instance created and `on_load` completed.
    Loaded,
    /// `on_start` completed; contributions are active.
    Started,
    /// `on_stop` completed; contributions are inactive.
    Stopped,
    /// Last lifecycle hook failed. The instance is not usable.
    Failed,
}

impl PluginState {
    /// Contributions are available only in this state.
    pub fn is_active(self) -> bool {
        matches!(self, PluginState::Started)
    }
}

/// Everything a lifecycle hook may use.
pub struct PluginContext {
    /// Validated manifest.
    pub manifest: Arc<PluginManifest>,
    /// Permissions granted by the operator policy.
    pub granted: Permissions,
    /// Scoped host (permission-checked).
    pub host: Arc<dyn PluginHost>,
    /// Per-plugin execution limits.
    pub sandbox: Sandbox,
    /// Optional per-plugin data directory prepared by the host.
    pub data_dir: Option<PathBuf>,
}

impl PluginContext {
    /// Plugin id shortcut.
    pub fn plugin_id(&self) -> &str {
        &self.manifest.id
    }
}

/// Context for one contributed tool call.
#[derive(Clone)]
pub struct PluginCallContext {
    /// Plugin id.
    pub plugin_id: String,
    /// Granted permissions.
    pub granted: Permissions,
    /// Scoped host.
    pub host: Arc<dyn PluginHost>,
    /// Sandbox for nested operations.
    pub sandbox: Sandbox,
}

/// Executable tool contributed by a plugin.
#[async_trait]
pub trait PluginToolHandler: Send + Sync {
    /// Execute one call. Input has already been size-checked by the host transport.
    async fn call(&self, ctx: &PluginCallContext, input: Value) -> Result<Value>;
}

/// Declarative tool metadata plus its handler.
#[derive(Clone)]
pub struct PluginToolContribution {
    /// Tool id (`vendor.tool`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Description shown to the model.
    pub description: String,
    /// JSON Schema for input.
    pub input_schema: Value,
    /// Optional JSON Schema for output.
    pub output_schema: Option<Value>,
    /// Permissions the tool itself requires (must be a subset of the plugin grant).
    pub permissions: Permissions,
    /// Handler.
    pub handler: Arc<dyn PluginToolHandler>,
}

impl std::fmt::Debug for PluginToolContribution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginToolContribution")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("permissions", &self.permissions)
            .finish_non_exhaustive()
    }
}

/// A RouterAI plugin.
///
/// Hooks are called in order: `on_load` → `on_start` → `on_stop` → `on_unload`.
/// Hooks must be idempotent enough to tolerate a failed start being followed by
/// `on_unload`.
#[async_trait]
pub trait Plugin: Send + Sync {
    /// Manifest registered for this plugin. Must match the manifest passed to the factory.
    fn manifest(&self) -> &PluginManifest;

    /// Prepare resources. Called once after instance creation.
    async fn on_load(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }

    /// Activate contributions. Called after `on_load`.
    async fn on_start(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }

    /// Deactivate contributions. Must not fail the unload path.
    async fn on_stop(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }

    /// Release resources. Called last.
    async fn on_unload(&mut self, _ctx: &PluginContext) -> Result<()> {
        Ok(())
    }

    /// Tools contributed while the plugin is started.
    fn tools(&self) -> Vec<PluginToolContribution> {
        Vec::new()
    }
}

/// Creates plugin instances at load time.
#[async_trait]
pub trait PluginFactory: Send + Sync {
    /// Instantiate a plugin for its manifest.
    async fn create(&self, manifest: Arc<PluginManifest>) -> Result<Box<dyn Plugin>>;
}

/// Factory for a plugin type whose constructor is infallible.
pub struct FnPluginFactory<F>(pub F);

#[async_trait]
impl<F, P> PluginFactory for FnPluginFactory<F>
where
    F: Fn() -> P + Send + Sync,
    P: Plugin + 'static,
{
    async fn create(&self, _manifest: Arc<PluginManifest>) -> Result<Box<dyn Plugin>> {
        Ok(Box::new((self.0)()))
    }
}
