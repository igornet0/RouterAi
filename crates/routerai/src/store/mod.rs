//! Persistence abstraction.

use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::adapter::SinkTarget;
use crate::agent::Agent;
use crate::audit::AuditEntry;
use routerai_errors::{Result, UnifiedError};
use crate::eval::{Dataset, TestCase};
use crate::event::Event;
use crate::handler::Handler;
use crate::ids::{AgentId, EventId, HandlerId, RunId, ScheduleId};
use crate::run::AgentRun;
use crate::scheduler::Schedule;

/// Storage for platform entities.
#[async_trait]
pub trait Store: Send + Sync {
    /// Save event.
    async fn save_event(&self, event: &Event) -> Result<()>;
    /// List events.
    async fn list_events(&self, limit: usize) -> Result<Vec<Event>>;
    /// Get event.
    async fn get_event(&self, id: &EventId) -> Result<Option<Event>>;

    /// Save handler.
    async fn save_handler(&self, handler: &Handler) -> Result<()>;
    /// List handlers.
    async fn list_handlers(&self) -> Result<Vec<Handler>>;
    /// Get handler.
    async fn get_handler(&self, id: &HandlerId) -> Result<Option<Handler>>;
    /// Delete handler.
    async fn delete_handler(&self, id: &HandlerId) -> Result<()>;

    /// Save agent.
    async fn save_agent(&self, agent: &Agent) -> Result<()>;
    /// List agents.
    async fn list_agents(&self) -> Result<Vec<Agent>>;
    /// Get agent.
    async fn get_agent(&self, id: &AgentId) -> Result<Option<Agent>>;
    /// Delete agent.
    async fn delete_agent(&self, id: &AgentId) -> Result<()>;

    /// Save run.
    async fn save_run(&self, run: &AgentRun) -> Result<()>;
    /// List runs.
    async fn list_runs(&self, limit: usize) -> Result<Vec<AgentRun>>;
    /// Get run.
    async fn get_run(&self, id: &RunId) -> Result<Option<AgentRun>>;

    /// Save schedule.
    async fn save_schedule(&self, schedule: &Schedule) -> Result<()>;
    /// List schedules.
    async fn list_schedules(&self) -> Result<Vec<Schedule>>;
    /// Delete schedule.
    async fn delete_schedule(&self, id: &ScheduleId) -> Result<()>;

    /// Save webhook / sink target.
    async fn save_sink_target(&self, target: &SinkTarget) -> Result<()>;
    /// List sink targets.
    async fn list_sink_targets(&self) -> Result<Vec<SinkTarget>>;
    /// Delete sink target.
    async fn delete_sink_target(&self, id: &str) -> Result<()>;

    /// Save test case.
    async fn save_test_case(&self, case: &TestCase) -> Result<()>;
    /// List test cases.
    async fn list_test_cases(&self) -> Result<Vec<TestCase>>;
    /// Delete test case.
    async fn delete_test_case(&self, id: &str) -> Result<()>;

    /// Save dataset.
    async fn save_dataset(&self, dataset: &Dataset) -> Result<()>;
    /// List datasets.
    async fn list_datasets(&self) -> Result<Vec<Dataset>>;
    /// Delete dataset.
    async fn delete_dataset(&self, id: &str) -> Result<()>;

    /// Append audit entry.
    async fn save_audit(&self, entry: &AuditEntry) -> Result<()>;
    /// List audit entries (newest first).
    async fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>>;

    /// Read a settings key.
    async fn get_setting(&self, key: &str) -> Result<Option<String>>;
    /// Write a settings key.
    async fn set_setting(&self, key: &str, value: &str) -> Result<()>;
}

/// Kill-switch settings key.
pub const SETTING_KILL_SWITCH: &str = "kill_switch";

/// In-memory store.
#[derive(Clone, Default)]
pub struct MemoryStore {
    events: Arc<RwLock<Vec<Event>>>,
    handlers: Arc<RwLock<HashMap<String, Handler>>>,
    agents: Arc<RwLock<HashMap<String, Agent>>>,
    runs: Arc<RwLock<HashMap<String, AgentRun>>>,
    schedules: Arc<RwLock<HashMap<String, Schedule>>>,
    sink_targets: Arc<RwLock<HashMap<String, SinkTarget>>>,
    test_cases: Arc<RwLock<HashMap<String, TestCase>>>,
    datasets: Arc<RwLock<HashMap<String, Dataset>>>,
    audit: Arc<RwLock<Vec<AuditEntry>>>,
    settings: Arc<RwLock<HashMap<String, String>>>,
}

impl MemoryStore {
    /// Create.
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl Store for MemoryStore {
    async fn save_event(&self, event: &Event) -> Result<()> {
        self.events.write().await.push(event.clone());
        Ok(())
    }
    async fn list_events(&self, limit: usize) -> Result<Vec<Event>> {
        let g = self.events.read().await;
        Ok(g.iter()
            .rev()
            .take(limit)
            .cloned()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect())
    }
    async fn get_event(&self, id: &EventId) -> Result<Option<Event>> {
        Ok(self
            .events
            .read()
            .await
            .iter()
            .find(|e| &e.id == id)
            .cloned())
    }
    async fn save_handler(&self, handler: &Handler) -> Result<()> {
        self.handlers
            .write()
            .await
            .insert(handler.id.to_string(), handler.clone());
        Ok(())
    }
    async fn list_handlers(&self) -> Result<Vec<Handler>> {
        Ok(self.handlers.read().await.values().cloned().collect())
    }
    async fn get_handler(&self, id: &HandlerId) -> Result<Option<Handler>> {
        Ok(self.handlers.read().await.get(id.as_str()).cloned())
    }
    async fn delete_handler(&self, id: &HandlerId) -> Result<()> {
        self.handlers.write().await.remove(id.as_str());
        Ok(())
    }
    async fn save_agent(&self, agent: &Agent) -> Result<()> {
        self.agents
            .write()
            .await
            .insert(agent.id.to_string(), agent.clone());
        Ok(())
    }
    async fn list_agents(&self) -> Result<Vec<Agent>> {
        Ok(self.agents.read().await.values().cloned().collect())
    }
    async fn get_agent(&self, id: &AgentId) -> Result<Option<Agent>> {
        Ok(self.agents.read().await.get(id.as_str()).cloned())
    }
    async fn delete_agent(&self, id: &AgentId) -> Result<()> {
        self.agents.write().await.remove(id.as_str());
        Ok(())
    }
    async fn save_run(&self, run: &AgentRun) -> Result<()> {
        self.runs
            .write()
            .await
            .insert(run.id.to_string(), run.clone());
        Ok(())
    }
    async fn list_runs(&self, limit: usize) -> Result<Vec<AgentRun>> {
        let mut v: Vec<_> = self.runs.read().await.values().cloned().collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.started_at));
        v.truncate(limit);
        Ok(v)
    }
    async fn get_run(&self, id: &RunId) -> Result<Option<AgentRun>> {
        Ok(self.runs.read().await.get(id.as_str()).cloned())
    }
    async fn save_schedule(&self, schedule: &Schedule) -> Result<()> {
        self.schedules
            .write()
            .await
            .insert(schedule.id.to_string(), schedule.clone());
        Ok(())
    }
    async fn list_schedules(&self) -> Result<Vec<Schedule>> {
        Ok(self.schedules.read().await.values().cloned().collect())
    }
    async fn delete_schedule(&self, id: &ScheduleId) -> Result<()> {
        self.schedules.write().await.remove(id.as_str());
        Ok(())
    }
    async fn save_sink_target(&self, target: &SinkTarget) -> Result<()> {
        self.sink_targets
            .write()
            .await
            .insert(target.id.clone(), target.clone());
        Ok(())
    }
    async fn list_sink_targets(&self) -> Result<Vec<SinkTarget>> {
        Ok(self.sink_targets.read().await.values().cloned().collect())
    }
    async fn delete_sink_target(&self, id: &str) -> Result<()> {
        self.sink_targets.write().await.remove(id);
        Ok(())
    }
    async fn save_test_case(&self, case: &TestCase) -> Result<()> {
        self.test_cases
            .write()
            .await
            .insert(case.id.clone(), case.clone());
        Ok(())
    }
    async fn list_test_cases(&self) -> Result<Vec<TestCase>> {
        Ok(self.test_cases.read().await.values().cloned().collect())
    }
    async fn delete_test_case(&self, id: &str) -> Result<()> {
        self.test_cases.write().await.remove(id);
        Ok(())
    }
    async fn save_dataset(&self, dataset: &Dataset) -> Result<()> {
        self.datasets
            .write()
            .await
            .insert(dataset.id.clone(), dataset.clone());
        Ok(())
    }
    async fn list_datasets(&self) -> Result<Vec<Dataset>> {
        Ok(self.datasets.read().await.values().cloned().collect())
    }
    async fn delete_dataset(&self, id: &str) -> Result<()> {
        self.datasets.write().await.remove(id);
        Ok(())
    }
    async fn save_audit(&self, entry: &AuditEntry) -> Result<()> {
        self.audit.write().await.push(entry.clone());
        Ok(())
    }
    async fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>> {
        let g = self.audit.read().await;
        Ok(g.iter().rev().take(limit).cloned().collect())
    }
    async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.settings.read().await.get(key).cloned())
    }
    async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.settings
            .write()
            .await
            .insert(key.to_string(), value.to_string());
        Ok(())
    }
}

#[cfg(feature = "sqlite")]
mod sqlite;
#[cfg(feature = "sqlite")]
pub use sqlite::SqliteStore;

/// Map storage errors.
pub fn storage_err(e: impl std::fmt::Display) -> UnifiedError {
    UnifiedError::Storage(e.to_string())
}
