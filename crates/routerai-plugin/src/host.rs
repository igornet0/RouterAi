//! Host boundary exposed to plugins.
//!
//! Plugins never receive the runtime, database or HTTP client directly. They see
//! this narrow interface, scoped to their id and granted permissions.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::RwLock;

use routerai_errors::Result;
use routerai_security::{Permission, Permissions};

use crate::error::permission_denied;

/// Log severity for plugin diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginLogLevel {
    /// Trace-level.
    Trace,
    /// Debug-level.
    Debug,
    /// Informational.
    Info,
    /// Warning.
    Warn,
    /// Error.
    Error,
}

/// One plugin log record.
#[derive(Debug, Clone)]
pub struct PluginLogRecord {
    /// Plugin id.
    pub plugin_id: String,
    /// Severity.
    pub level: PluginLogLevel,
    /// Message (must not contain secrets).
    pub message: String,
}

/// Operations a plugin may perform on the host.
#[async_trait]
pub trait PluginHost: Send + Sync {
    /// Emit a platform event. Requires [`Permission::EventEmit`].
    async fn emit_event(&self, plugin_id: &str, event_type: &str, payload: Value) -> Result<()>;

    /// Read a plugin-private setting.
    async fn get_setting(&self, plugin_id: &str, key: &str) -> Result<Option<String>>;

    /// Write a plugin-private setting.
    async fn set_setting(&self, plugin_id: &str, key: &str, value: &str) -> Result<()>;

    /// Record a diagnostic message.
    fn log(&self, record: PluginLogRecord) {
        match record.level {
            PluginLogLevel::Trace => {
                tracing::trace!(plugin = %record.plugin_id, "{}", record.message)
            }
            PluginLogLevel::Debug => {
                tracing::debug!(plugin = %record.plugin_id, "{}", record.message)
            }
            PluginLogLevel::Info => {
                tracing::info!(plugin = %record.plugin_id, "{}", record.message)
            }
            PluginLogLevel::Warn => {
                tracing::warn!(plugin = %record.plugin_id, "{}", record.message)
            }
            PluginLogLevel::Error => {
                tracing::error!(plugin = %record.plugin_id, "{}", record.message)
            }
        }
    }
}

fn check(granted: &Permissions, plugin_id: &str, permission: Permission) -> Result<()> {
    if granted.allows(permission) {
        Ok(())
    } else {
        Err(permission_denied(format!(
            "plugin {plugin_id} requires {permission:?}"
        )))
    }
}

/// A host view restricted to one plugin's granted permissions.
pub struct ScopedHost {
    inner: Arc<dyn PluginHost>,
    plugin_id: String,
    granted: Permissions,
}

impl ScopedHost {
    /// Wrap a host for one plugin.
    pub fn new(
        inner: Arc<dyn PluginHost>,
        plugin_id: impl Into<String>,
        granted: Permissions,
    ) -> Self {
        Self {
            inner,
            plugin_id: plugin_id.into(),
            granted,
        }
    }

    /// Granted permissions.
    pub fn granted(&self) -> &Permissions {
        &self.granted
    }

    /// Plugin id.
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }
}

#[async_trait]
impl PluginHost for ScopedHost {
    async fn emit_event(&self, _plugin_id: &str, event_type: &str, payload: Value) -> Result<()> {
        check(&self.granted, &self.plugin_id, Permission::EventEmit)?;
        self.inner
            .emit_event(&self.plugin_id, event_type, payload)
            .await
    }

    async fn get_setting(&self, _plugin_id: &str, key: &str) -> Result<Option<String>> {
        self.inner.get_setting(&self.plugin_id, key).await
    }

    async fn set_setting(&self, _plugin_id: &str, key: &str, value: &str) -> Result<()> {
        self.inner.set_setting(&self.plugin_id, key, value).await
    }

    fn log(&self, mut record: PluginLogRecord) {
        record.plugin_id = self.plugin_id.clone();
        self.inner.log(record);
    }
}

/// In-memory host used by tests and embedded deployments.
#[derive(Default)]
pub struct MemoryPluginHost {
    events: RwLock<Vec<(String, String, Value)>>,
    settings: RwLock<HashMap<(String, String), String>>,
    logs: RwLock<Vec<PluginLogRecord>>,
}

impl MemoryPluginHost {
    /// Empty host.
    pub fn new() -> Self {
        Self::default()
    }

    /// Emitted events (`plugin_id`, `event_type`, payload).
    pub async fn events(&self) -> Vec<(String, String, Value)> {
        self.events.read().await.clone()
    }

    /// Settings visible to a plugin.
    pub async fn settings_of(&self, plugin_id: &str) -> HashMap<String, String> {
        self.settings
            .read()
            .await
            .iter()
            .filter(|((owner, _), _)| owner == plugin_id)
            .map(|((_, key), value)| (key.clone(), value.clone()))
            .collect()
    }

    /// Captured logs.
    pub async fn logs(&self) -> Vec<PluginLogRecord> {
        self.logs.read().await.clone()
    }
}

#[async_trait]
impl PluginHost for MemoryPluginHost {
    async fn emit_event(&self, plugin_id: &str, event_type: &str, payload: Value) -> Result<()> {
        self.events
            .write()
            .await
            .push((plugin_id.to_string(), event_type.to_string(), payload));
        Ok(())
    }

    async fn get_setting(&self, plugin_id: &str, key: &str) -> Result<Option<String>> {
        Ok(self
            .settings
            .read()
            .await
            .get(&(plugin_id.to_string(), key.to_string()))
            .cloned())
    }

    async fn set_setting(&self, plugin_id: &str, key: &str, value: &str) -> Result<()> {
        self.settings
            .write()
            .await
            .insert((plugin_id.to_string(), key.to_string()), value.to_string());
        Ok(())
    }

    fn log(&self, record: PluginLogRecord) {
        // Memory host is polled by tests; avoid an unbounded background task.
        if let Ok(mut logs) = self.logs.try_write() {
            logs.push(record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoped_host_blocks_emit_without_permission() {
        let inner: Arc<dyn PluginHost> = Arc::new(MemoryPluginHost::new());
        let host = ScopedHost::new(inner, "p", Permissions::none());
        let err = host
            .emit_event("p", "x", serde_json::json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::PluginPermissionDenied);
    }

    #[tokio::test]
    async fn scoped_host_isolates_settings() {
        let memory = Arc::new(MemoryPluginHost::new());
        let a: Arc<dyn PluginHost> = memory.clone();
        let b: Arc<dyn PluginHost> = memory.clone();
        let a = ScopedHost::new(a, "a", Permissions::none());
        let b = ScopedHost::new(b, "b", Permissions::none());
        a.set_setting("ignored", "k", "from-a").await.unwrap();
        assert_eq!(
            a.get_setting("ignored", "k").await.unwrap().as_deref(),
            Some("from-a")
        );
        assert!(b.get_setting("ignored", "k").await.unwrap().is_none());
    }
}
