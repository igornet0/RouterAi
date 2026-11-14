//! Runtime-backed plugin host (events + plugin-private settings).
//!
//! Plugin events are written to the bus, persisted (when configured) and fanned
//! out to sinks, but are not re-dispatched to handlers. This mirrors the existing
//! `EventEmit` action policy and prevents plugin/handler loops.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use routerai_errors::Result;
use routerai_plugin::{PluginHost, PluginLogRecord};

use crate::adapter::SinkRegistry;
use crate::event::{Event, EventBus};
use crate::store::Store;

pub(crate) struct RuntimePluginHost {
    bus: EventBus,
    store: Arc<dyn Store>,
    sinks: SinkRegistry,
    persist_events: bool,
}

impl RuntimePluginHost {
    pub(crate) fn new(
        bus: EventBus,
        store: Arc<dyn Store>,
        sinks: SinkRegistry,
        persist_events: bool,
    ) -> Self {
        Self {
            bus,
            store,
            sinks,
            persist_events,
        }
    }
}

fn setting_key(plugin_id: &str, key: &str) -> String {
    format!("plugin:{plugin_id}:{key}")
}

#[async_trait]
impl PluginHost for RuntimePluginHost {
    async fn emit_event(&self, plugin_id: &str, event_type: &str, payload: Value) -> Result<()> {
        let event = Event::new(event_type, format!("plugin:{plugin_id}"), payload);
        let event = self.bus.emit(event).await?;
        if self.persist_events {
            self.store.save_event(&event).await?;
        }
        self.sinks.deliver_all(&event).await;
        Ok(())
    }

    async fn get_setting(&self, plugin_id: &str, key: &str) -> Result<Option<String>> {
        self.store.get_setting(&setting_key(plugin_id, key)).await
    }

    async fn set_setting(&self, plugin_id: &str, key: &str, value: &str) -> Result<()> {
        self.store
            .set_setting(&setting_key(plugin_id, key), value)
            .await
    }

    fn log(&self, record: PluginLogRecord) {
        tracing::info!(
            plugin = %record.plugin_id,
            level = ?record.level,
            "{}",
            record.message
        );
    }
}
