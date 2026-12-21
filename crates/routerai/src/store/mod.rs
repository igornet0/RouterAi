//! Persistence abstraction.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::adapter::SinkTarget;
use crate::agent::Agent;
use crate::audit::AuditEntry;
use crate::eval::{Dataset, TestCase};
use crate::event::Event;
use crate::handler::Handler;
use crate::ide::{IdeEvent, Message, MessageRole, Project, Session};
use crate::ids::{AgentId, EventId, HandlerId, MessageId, ProjectId, RunId, ScheduleId, SessionId};
use crate::run::{AgentRun, RunStatus};
use crate::scheduler::Schedule;
use routerai_errors::{Result, UnifiedError};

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
    /// Delete a terminal run and its persisted IDE events.
    async fn delete_run(&self, _id: &RunId) -> Result<()> {
        Err(unsupported_store("delete_run"))
    }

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

    /// Schema version currently stored in the database.
    ///
    /// Default implementation reports `0` for stores without a schema
    /// (e.g. [`MemoryStore`]); [`SqliteStore`] overrides it with
    /// `PRAGMA user_version`.
    async fn schema_version(&self) -> Result<i64> {
        Ok(0)
    }

    // ---- IDE domain (projects / sessions / messages) -----------------------
    //
    // Default implementations return `Unsupported` so third-party `Store`
    // implementors keep compiling; the bundled stores override all of them.

    /// Save (insert or replace) an IDE project.
    async fn save_project(&self, _project: &Project) -> Result<()> {
        Err(unsupported_store("save_project"))
    }
    /// List IDE projects (newest first).
    async fn list_projects(&self) -> Result<Vec<Project>> {
        Err(unsupported_store("list_projects"))
    }
    /// Get an IDE project by id.
    async fn get_project(&self, _id: &ProjectId) -> Result<Option<Project>> {
        Err(unsupported_store("get_project"))
    }
    /// Delete an IDE project (cascades to its sessions/messages).
    async fn delete_project(&self, _id: &ProjectId) -> Result<()> {
        Err(unsupported_store("delete_project"))
    }

    /// Save (insert or replace) an IDE session.
    async fn save_session(&self, _session: &Session) -> Result<()> {
        Err(unsupported_store("save_session"))
    }
    /// List IDE sessions, optionally filtered by project, newest updated first.
    async fn list_sessions(
        &self,
        _project_id: Option<&ProjectId>,
        _limit: usize,
        _offset: usize,
    ) -> Result<Vec<Session>> {
        Err(unsupported_store("list_sessions"))
    }
    /// Get an IDE session by id.
    async fn get_session(&self, _id: &SessionId) -> Result<Option<Session>> {
        Err(unsupported_store("get_session"))
    }
    /// Delete an IDE session (cascades to its messages).
    async fn delete_session(&self, _id: &SessionId) -> Result<()> {
        Err(unsupported_store("delete_session"))
    }

    /// Append a message to a session atomically: assigns the next per-session
    /// `seq`, stores the message, touches the session and derives an untitled
    /// session's title from the first user message.
    async fn append_message(&self, _message: &mut Message) -> Result<()> {
        Err(unsupported_store("append_message"))
    }
    /// Save (insert or replace) a message.
    async fn save_message(&self, _message: &Message) -> Result<()> {
        Err(unsupported_store("save_message"))
    }
    /// List messages of a session ordered by `seq` ascending.
    async fn list_messages(
        &self,
        _session_id: &SessionId,
        _after_seq: i64,
        _limit: usize,
    ) -> Result<Vec<Message>> {
        Err(unsupported_store("list_messages"))
    }
    /// Get a message by id.
    async fn get_message(&self, _id: &MessageId) -> Result<Option<Message>> {
        Err(unsupported_store("get_message"))
    }
    /// Delete all messages of a session.
    async fn delete_messages(&self, _session_id: &SessionId) -> Result<()> {
        Err(unsupported_store("delete_messages"))
    }

    /// List every non-terminal run (`pending` / `running` /
    /// `waiting_for_permission`) regardless of age, for startup recovery.
    /// Default falls back to the newest `limit` runs.
    async fn list_active_runs(&self, limit: usize) -> Result<Vec<AgentRun>> {
        let runs = self.list_runs(limit).await?;
        Ok(runs
            .into_iter()
            .filter(|r| {
                matches!(
                    r.status,
                    RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
                )
            })
            .collect())
    }

    /// Downcast hook used by the runtime's deep health check to reach
    /// backend-specific diagnostics (e.g. SQLite `PRAGMA quick_check`).
    /// Implementations should return `self`; the default returns `None`.
    fn as_any(&self) -> &dyn std::any::Any {
        &()
    }

    /// List non-terminal runs belonging to one session, oldest first.
    ///
    /// Default implementation filters [`Store::list_active_runs`] in memory;
    /// [`SqliteStore`] answers it with an indexed JSON query.
    async fn list_active_runs_for_session(&self, session_id: &SessionId) -> Result<Vec<AgentRun>> {
        let runs = self.list_active_runs(usize::MAX).await?;
        Ok(runs
            .into_iter()
            .filter(|r| {
                r.input.get("session_id").and_then(|v| v.as_str()) == Some(session_id.as_str())
            })
            .collect())
    }

    /// List every run belonging to one session (any status), oldest first.
    ///
    /// Default implementation filters [`Store::list_runs`] in memory;
    /// [`SqliteStore`] answers it with an indexed JSON query.
    async fn list_runs_for_session(&self, session_id: &SessionId) -> Result<Vec<AgentRun>> {
        let runs = self.list_runs(usize::MAX).await?;
        Ok(runs
            .into_iter()
            .filter(|r| r.session_id() == Some(session_id.as_str()))
            .collect())
    }

    // ---- IDE events (sequenced, replayable SSE stream) --------------------

    /// Append an IDE event, assigning `seq` (per run, or per session for
    /// session-only events) and `session_seq` (per session) atomically inside
    /// the store. The event must have a `session_id` or a `run_id`.
    async fn append_ide_event(&self, _event: &mut IdeEvent) -> Result<()> {
        Err(unsupported_store("append_ide_event"))
    }

    /// Get an IDE event by id (used to resolve `Last-Event-ID`).
    async fn get_ide_event(&self, _id: &EventId) -> Result<Option<IdeEvent>> {
        Err(unsupported_store("get_ide_event"))
    }

    /// List events of one run with `seq > after_seq`, ordered by `seq`.
    async fn list_ide_run_events(
        &self,
        _run_id: &RunId,
        _after_seq: i64,
        _limit: usize,
    ) -> Result<Vec<IdeEvent>> {
        Err(unsupported_store("list_ide_run_events"))
    }

    /// List events of one session with `session_seq > after_session_seq`,
    /// ordered by `session_seq` (all runs plus session-scoped events).
    async fn list_ide_session_events(
        &self,
        _session_id: &SessionId,
        _after_session_seq: i64,
        _limit: usize,
    ) -> Result<Vec<IdeEvent>> {
        Err(unsupported_store("list_ide_session_events"))
    }

    /// Prune old IDE events and return the number deleted.
    ///
    /// Events older than `older_than` are deleted regardless of type. Ephemeral
    /// events (`message.delta`, `tool_call.updated`, `plan.updated`) older than
    /// `ephemeral_older_than` are deleted early only when their run is terminal;
    /// all other types are retained until `older_than`.
    async fn prune_ide_events(
        &self,
        _older_than: DateTime<Utc>,
        _ephemeral_older_than: DateTime<Utc>,
    ) -> Result<u64> {
        Err(unsupported_store("prune_ide_events"))
    }

    // ---- Permission requests and grants (Phase 4) -------------------------

    /// Save (insert or replace) a permission request.
    async fn save_permission_request(
        &self,
        _request: &routerai_security::PermissionRequest,
    ) -> Result<()> {
        Err(unsupported_store("save_permission_request"))
    }

    /// Get a permission request by id.
    async fn get_permission_request(
        &self,
        _id: &str,
    ) -> Result<Option<routerai_security::PermissionRequest>> {
        Err(unsupported_store("get_permission_request"))
    }

    /// List permission requests, optionally filtered by status and/or session,
    /// newest first.
    async fn list_permission_requests(
        &self,
        _status: Option<routerai_security::PermissionRequestStatus>,
        _session_id: Option<&SessionId>,
        _limit: usize,
    ) -> Result<Vec<routerai_security::PermissionRequest>> {
        Err(unsupported_store("list_permission_requests"))
    }

    /// Save (insert or replace) a permission grant.
    async fn save_permission_grant(
        &self,
        _grant: &routerai_security::PermissionGrant,
    ) -> Result<()> {
        Err(unsupported_store("save_permission_grant"))
    }

    /// Get a permission grant by id.
    async fn get_permission_grant(
        &self,
        _id: &str,
    ) -> Result<Option<routerai_security::PermissionGrant>> {
        Err(unsupported_store("get_permission_grant"))
    }

    /// List every persisted permission grant, newest first.
    async fn list_permission_grants(&self) -> Result<Vec<routerai_security::PermissionGrant>> {
        Err(unsupported_store("list_permission_grants"))
    }

    /// Delete a permission grant. Returns `true` when a grant was removed.
    async fn delete_permission_grant(&self, _id: &str) -> Result<bool> {
        Err(unsupported_store("delete_permission_grant"))
    }

    // ---- Long-lived agent state and memory (Phase 6) ----------------------

    /// Save (insert or replace) a long-lived agent state document,
    /// keyed by `(agent_id, subject_id)`.
    async fn save_agent_state(&self, _state: &crate::state::AgentState) -> Result<()> {
        Err(unsupported_store("save_agent_state"))
    }
    /// Get the state document of one `(agent_id, subject_id)` pair.
    async fn get_agent_state(
        &self,
        _agent_id: &AgentId,
        _subject_id: &str,
    ) -> Result<Option<crate::state::AgentState>> {
        Err(unsupported_store("get_agent_state"))
    }
    /// List every state document belonging to an agent.
    async fn list_agent_states(
        &self,
        _agent_id: &AgentId,
    ) -> Result<Vec<crate::state::AgentState>> {
        Err(unsupported_store("list_agent_states"))
    }
    /// Delete the state document of one `(agent_id, subject_id)` pair.
    async fn delete_agent_state(&self, _agent_id: &AgentId, _subject_id: &str) -> Result<()> {
        Err(unsupported_store("delete_agent_state"))
    }

    /// Save (insert or replace) one agent memory item.
    async fn save_memory_item(&self, _item: &crate::memory::MemoryItem) -> Result<()> {
        Err(unsupported_store("save_memory_item"))
    }
    /// List memory items of an agent, optionally filtered by subject.
    async fn list_memory_items(
        &self,
        _agent_id: &AgentId,
        _subject_id: Option<&str>,
    ) -> Result<Vec<crate::memory::MemoryItem>> {
        Err(unsupported_store("list_memory_items"))
    }
    /// Delete one memory item. Returns `true` when an item was removed.
    async fn delete_memory_item(&self, _id: &str) -> Result<bool> {
        Err(unsupported_store("delete_memory_item"))
    }
}

fn unsupported_store(op: &str) -> UnifiedError {
    UnifiedError::new(
        routerai_errors::ErrorCode::StorageUnavailable,
        routerai_errors::ErrorCategory::Storage,
        routerai_errors::ErrorSeverity::Error,
        format!("store does not support {op}"),
    )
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
    projects: Arc<RwLock<HashMap<String, Project>>>,
    sessions: Arc<RwLock<HashMap<String, Session>>>,
    messages: Arc<RwLock<HashMap<String, Message>>>,
    ide_events: Arc<RwLock<Vec<IdeEvent>>>,
    permission_requests: Arc<RwLock<HashMap<String, routerai_security::PermissionRequest>>>,
    permission_grants: Arc<RwLock<HashMap<String, routerai_security::PermissionGrant>>>,
    agent_states: Arc<RwLock<HashMap<String, crate::state::AgentState>>>,
    memory_items: Arc<RwLock<HashMap<String, crate::memory::MemoryItem>>>,
}

impl MemoryStore {
    /// Create.
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl Store for MemoryStore {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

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
    async fn delete_run(&self, id: &RunId) -> Result<()> {
        self.runs.write().await.remove(id.as_str());
        self.ide_events
            .write()
            .await
            .retain(|event| event.run_id.as_ref() != Some(id));
        self.permission_requests
            .write()
            .await
            .retain(|_, request| request.run_id != id.as_str());
        Ok(())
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

    async fn save_project(&self, project: &Project) -> Result<()> {
        self.projects
            .write()
            .await
            .insert(project.id.to_string(), project.clone());
        Ok(())
    }
    async fn list_projects(&self) -> Result<Vec<Project>> {
        let mut v: Vec<_> = self.projects.read().await.values().cloned().collect();
        v.sort_by_key(|p| std::cmp::Reverse(p.created_at));
        Ok(v)
    }
    async fn get_project(&self, id: &ProjectId) -> Result<Option<Project>> {
        Ok(self.projects.read().await.get(id.as_str()).cloned())
    }
    async fn delete_project(&self, id: &ProjectId) -> Result<()> {
        self.projects.write().await.remove(id.as_str());
        let session_ids: Vec<String> = self
            .sessions
            .read()
            .await
            .values()
            .filter(|s| s.project_id.as_ref() == Some(id))
            .map(|s| s.id.to_string())
            .collect();
        for sid in session_ids {
            self.delete_session(&SessionId::from_string(sid)).await?;
        }
        // Project-scoped grants die with the project.
        self.permission_grants
            .write()
            .await
            .retain(|_, grant| grant.project_id.as_deref() != Some(id.as_str()));
        Ok(())
    }

    async fn save_session(&self, session: &Session) -> Result<()> {
        self.sessions
            .write()
            .await
            .insert(session.id.to_string(), session.clone());
        Ok(())
    }
    async fn list_sessions(
        &self,
        project_id: Option<&ProjectId>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Session>> {
        let mut v: Vec<_> = self
            .sessions
            .read()
            .await
            .values()
            .filter(|s| project_id.is_none_or(|p| s.project_id.as_ref() == Some(p)))
            .cloned()
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        Ok(v.into_iter().skip(offset).take(limit).collect())
    }
    async fn get_session(&self, id: &SessionId) -> Result<Option<Session>> {
        Ok(self.sessions.read().await.get(id.as_str()).cloned())
    }
    async fn delete_session(&self, id: &SessionId) -> Result<()> {
        self.sessions.write().await.remove(id.as_str());
        self.delete_messages(id).await?;
        self.ide_events
            .write()
            .await
            .retain(|event| event.session_id.as_ref() != Some(id));
        // Permission requests are session-scoped (cascade like SQLite).
        self.permission_requests
            .write()
            .await
            .retain(|_, request| request.session_id != id.as_str());
        Ok(())
    }

    async fn append_message(&self, message: &mut Message) -> Result<()> {
        let mut sessions = self.sessions.write().await;
        let session = sessions
            .get_mut(message.session_id.as_str())
            .ok_or_else(|| UnifiedError::not_found(format!("session {}", message.session_id)))?;
        let mut messages = self.messages.write().await;
        let next_seq = messages
            .values()
            .filter(|m| m.session_id == message.session_id)
            .map(|m| m.seq)
            .max()
            .unwrap_or(0)
            + 1;
        message.seq = next_seq;
        if session.is_untitled() && message.role == MessageRole::User {
            session.title = Session::title_from_message(&message.content);
        }
        session.touch();
        messages.insert(message.id.to_string(), message.clone());
        Ok(())
    }
    async fn save_message(&self, message: &Message) -> Result<()> {
        // Upsert in place, preserving identity/ordering columns assigned when
        // the message was first appended.
        let value = if let Some(existing) = self.messages.read().await.get(message.id.as_str()) {
            let mut preserved = message.clone();
            preserved.session_id = existing.session_id.clone();
            preserved.seq = existing.seq;
            preserved.created_at = existing.created_at;
            preserved
        } else {
            message.clone()
        };
        self.messages
            .write()
            .await
            .insert(value.id.to_string(), value);
        Ok(())
    }
    async fn list_messages(
        &self,
        session_id: &SessionId,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<Message>> {
        let mut v: Vec<_> = self
            .messages
            .read()
            .await
            .values()
            .filter(|m| &m.session_id == session_id && m.seq > after_seq)
            .cloned()
            .collect();
        v.sort_by_key(|m| m.seq);
        v.truncate(limit);
        Ok(v)
    }
    async fn get_message(&self, id: &MessageId) -> Result<Option<Message>> {
        Ok(self.messages.read().await.get(id.as_str()).cloned())
    }
    async fn delete_messages(&self, session_id: &SessionId) -> Result<()> {
        self.messages
            .write()
            .await
            .retain(|_, m| &m.session_id != session_id);
        Ok(())
    }
    async fn list_active_runs(&self, _limit: usize) -> Result<Vec<AgentRun>> {
        Ok(self
            .runs
            .read()
            .await
            .values()
            .filter(|r| {
                matches!(
                    r.status,
                    RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
                )
            })
            .cloned()
            .collect())
    }
    async fn list_active_runs_for_session(&self, session_id: &SessionId) -> Result<Vec<AgentRun>> {
        Ok(self
            .runs
            .read()
            .await
            .values()
            .filter(|r| {
                matches!(
                    r.status,
                    RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
                ) && r.input.get("session_id").and_then(|v| v.as_str()) == Some(session_id.as_str())
            })
            .cloned()
            .collect())
    }
    async fn list_runs_for_session(&self, session_id: &SessionId) -> Result<Vec<AgentRun>> {
        let mut v: Vec<_> = self
            .runs
            .read()
            .await
            .values()
            .filter(|r| r.session_id() == Some(session_id.as_str()))
            .cloned()
            .collect();
        v.sort_by_key(|a| a.started_at);
        Ok(v)
    }

    async fn append_ide_event(&self, event: &mut IdeEvent) -> Result<()> {
        if event.session_id.is_none() && event.run_id.is_none() {
            return Err(UnifiedError::invalid(
                "IDE event requires a session_id or run_id",
            ));
        }
        if let Some(session_id) = &event.session_id {
            let exists = self.sessions.read().await.contains_key(session_id.as_str());
            if !exists {
                return Err(storage_err(format!(
                    "IDE event references unknown session {session_id}"
                )));
            }
        }
        let mut events = self.ide_events.write().await;
        if events.iter().any(|existing| existing.id == event.id) {
            return Err(storage_err(format!("duplicate IDE event id {}", event.id)));
        }
        let next_seq = match &event.run_id {
            Some(run_id) => {
                events
                    .iter()
                    .filter(|existing| existing.run_id.as_ref() == Some(run_id))
                    .map(|existing| existing.seq)
                    .max()
                    .unwrap_or(0)
                    + 1
            }
            None => {
                let session_id = event.session_id.as_ref().ok_or_else(|| {
                    UnifiedError::invalid("IDE event requires a session_id or run_id")
                })?;
                events
                    .iter()
                    .filter(|existing| {
                        existing.session_id.as_ref() == Some(session_id)
                            && existing.run_id.is_none()
                    })
                    .map(|existing| existing.seq)
                    .max()
                    .unwrap_or(0)
                    + 1
            }
        };
        let next_session_seq = match &event.session_id {
            Some(session_id) => {
                events
                    .iter()
                    .filter(|existing| existing.session_id.as_ref() == Some(session_id))
                    .map(|existing| existing.session_seq)
                    .max()
                    .unwrap_or(0)
                    + 1
            }
            None => 0,
        };
        event.seq = next_seq;
        event.session_seq = next_session_seq;
        events.push(event.clone());
        Ok(())
    }

    async fn get_ide_event(&self, id: &EventId) -> Result<Option<IdeEvent>> {
        Ok(self
            .ide_events
            .read()
            .await
            .iter()
            .find(|event| &event.id == id)
            .cloned())
    }

    async fn list_ide_run_events(
        &self,
        run_id: &RunId,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<IdeEvent>> {
        let events = self.ide_events.read().await;
        let mut out: Vec<IdeEvent> = events
            .iter()
            .filter(|event| event.run_id.as_ref() == Some(run_id) && event.seq > after_seq)
            .cloned()
            .collect();
        out.sort_by_key(|event| event.seq);
        out.truncate(limit);
        Ok(out)
    }

    async fn list_ide_session_events(
        &self,
        session_id: &SessionId,
        after_session_seq: i64,
        limit: usize,
    ) -> Result<Vec<IdeEvent>> {
        let events = self.ide_events.read().await;
        let mut out: Vec<IdeEvent> = events
            .iter()
            .filter(|event| {
                event.session_id.as_ref() == Some(session_id)
                    && event.session_seq > after_session_seq
            })
            .cloned()
            .collect();
        out.sort_by_key(|event| event.session_seq);
        out.truncate(limit);
        Ok(out)
    }

    async fn prune_ide_events(
        &self,
        older_than: DateTime<Utc>,
        ephemeral_older_than: DateTime<Utc>,
    ) -> Result<u64> {
        let runs = self.runs.read().await;
        let mut events = self.ide_events.write().await;
        let before = events.len();
        events.retain(|event| {
            if event.timestamp < older_than {
                return false;
            }
            if event.is_ephemeral() && event.timestamp < ephemeral_older_than {
                if let Some(run_id) = &event.run_id {
                    if let Some(run) = runs.get(run_id.as_str()) {
                        if is_terminal_status(run.status) {
                            return false;
                        }
                    }
                }
            }
            true
        });
        Ok((before - events.len()) as u64)
    }

    async fn save_permission_request(
        &self,
        request: &routerai_security::PermissionRequest,
    ) -> Result<()> {
        self.permission_requests
            .write()
            .await
            .insert(request.id.clone(), request.clone());
        Ok(())
    }

    async fn get_permission_request(
        &self,
        id: &str,
    ) -> Result<Option<routerai_security::PermissionRequest>> {
        Ok(self.permission_requests.read().await.get(id).cloned())
    }

    async fn list_permission_requests(
        &self,
        status: Option<routerai_security::PermissionRequestStatus>,
        session_id: Option<&SessionId>,
        limit: usize,
    ) -> Result<Vec<routerai_security::PermissionRequest>> {
        let mut v: Vec<_> = self
            .permission_requests
            .read()
            .await
            .values()
            .filter(|request| status.is_none_or(|s| request.status == s))
            .filter(|request| session_id.is_none_or(|s| request.session_id == s.as_str()))
            .cloned()
            .collect();
        v.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        v.truncate(limit);
        Ok(v)
    }

    async fn save_permission_grant(
        &self,
        grant: &routerai_security::PermissionGrant,
    ) -> Result<()> {
        self.permission_grants
            .write()
            .await
            .insert(grant.id.clone(), grant.clone());
        Ok(())
    }

    async fn get_permission_grant(
        &self,
        id: &str,
    ) -> Result<Option<routerai_security::PermissionGrant>> {
        Ok(self.permission_grants.read().await.get(id).cloned())
    }

    async fn list_permission_grants(&self) -> Result<Vec<routerai_security::PermissionGrant>> {
        let mut v: Vec<_> = self
            .permission_grants
            .read()
            .await
            .values()
            .cloned()
            .collect();
        v.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(v)
    }

    async fn delete_permission_grant(&self, id: &str) -> Result<bool> {
        Ok(self.permission_grants.write().await.remove(id).is_some())
    }

    async fn save_agent_state(&self, state: &crate::state::AgentState) -> Result<()> {
        self.agent_states.write().await.insert(
            crate::state::StateStore::state_key(&state.agent_id, &state.subject_id),
            state.clone(),
        );
        Ok(())
    }

    async fn get_agent_state(
        &self,
        agent_id: &AgentId,
        subject_id: &str,
    ) -> Result<Option<crate::state::AgentState>> {
        Ok(self
            .agent_states
            .read()
            .await
            .get(&crate::state::StateStore::state_key(agent_id, subject_id))
            .cloned())
    }

    async fn list_agent_states(&self, agent_id: &AgentId) -> Result<Vec<crate::state::AgentState>> {
        let mut v: Vec<_> = self
            .agent_states
            .read()
            .await
            .values()
            .filter(|state| &state.agent_id == agent_id)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
        Ok(v)
    }

    async fn delete_agent_state(&self, agent_id: &AgentId, subject_id: &str) -> Result<()> {
        self.agent_states
            .write()
            .await
            .remove(&crate::state::StateStore::state_key(agent_id, subject_id));
        Ok(())
    }

    async fn save_memory_item(&self, item: &crate::memory::MemoryItem) -> Result<()> {
        self.memory_items
            .write()
            .await
            .insert(item.id.clone(), item.clone());
        Ok(())
    }

    async fn list_memory_items(
        &self,
        agent_id: &AgentId,
        subject_id: Option<&str>,
    ) -> Result<Vec<crate::memory::MemoryItem>> {
        let mut v: Vec<_> = self
            .memory_items
            .read()
            .await
            .values()
            .filter(|item| &item.agent_id == agent_id)
            .filter(|item| match subject_id {
                Some(subject) => item.subject_id.as_deref() == Some(subject),
                None => true,
            })
            .cloned()
            .collect();
        v.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(v)
    }

    async fn delete_memory_item(&self, id: &str) -> Result<bool> {
        Ok(self.memory_items.write().await.remove(id).is_some())
    }
}

fn is_terminal_status(status: RunStatus) -> bool {
    matches!(
        status,
        RunStatus::Completed | RunStatus::Failed | RunStatus::Cancelled | RunStatus::TimedOut
    )
}

#[cfg(test)]
mod ide_event_tests {
    use super::*;
    use crate::ide::{ModelRef, Session};

    fn session() -> Session {
        Session::new(
            None,
            "Chat",
            ModelRef::new("deepseek", "deepseek-chat"),
            None,
        )
    }

    #[tokio::test]
    async fn memory_store_sequences_and_queries_ide_events() {
        let store = MemoryStore::new();
        let session = session();
        store.save_session(&session).await.unwrap();
        let run_a = RunId::new();
        let run_b = RunId::new();

        let mut first = IdeEvent::new(
            "run.started",
            Some(session.id.clone()),
            Some(run_a.clone()),
            serde_json::json!({"n": 1}),
        )
        .unwrap();
        store.append_ide_event(&mut first).await.unwrap();
        assert_eq!(first.seq, 1);
        assert_eq!(first.session_seq(), 1);

        let mut second = IdeEvent::new(
            "message.delta",
            Some(session.id.clone()),
            Some(run_a.clone()),
            serde_json::json!({"delta": "hi"}),
        )
        .unwrap();
        store.append_ide_event(&mut second).await.unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(second.session_seq(), 2);

        // Another run in the same session has its own run seq; session_seq continues.
        let mut b = IdeEvent::new(
            "run.started",
            Some(session.id.clone()),
            Some(run_b.clone()),
            serde_json::json!({}),
        )
        .unwrap();
        store.append_ide_event(&mut b).await.unwrap();
        assert_eq!(b.seq, 1);
        assert_eq!(b.session_seq(), 3);

        // Session-only events use their own per-session seq.
        let mut s1 = IdeEvent::new(
            "session.updated",
            Some(session.id.clone()),
            None,
            serde_json::json!({"title": "renamed"}),
        )
        .unwrap();
        store.append_ide_event(&mut s1).await.unwrap();
        assert_eq!(s1.seq, 1);
        assert_eq!(s1.session_seq(), 4);

        // Run-only event (no session): seq per run, session_seq 0.
        let mut orphan_run = IdeEvent::new(
            "run.failed",
            None,
            Some(run_b.clone()),
            serde_json::json!({}),
        )
        .unwrap();
        store.append_ide_event(&mut orphan_run).await.unwrap();
        assert_eq!(orphan_run.seq, 2);
        assert_eq!(orphan_run.session_seq(), 0);

        // Get + queries + cursors + limits.
        let fetched = store.get_ide_event(&first.id).await.unwrap().unwrap();
        assert_eq!(fetched.event_type, "run.started");
        assert_eq!(fetched.payload, serde_json::json!({"n": 1}));
        let run_events = store.list_ide_run_events(&run_a, 1, 10).await.unwrap();
        assert_eq!(run_events.len(), 1);
        assert_eq!(run_events[0].seq, 2);
        let sess_events = store
            .list_ide_session_events(&session.id, 0, 10)
            .await
            .unwrap();
        assert_eq!(
            sess_events
                .iter()
                .map(|e| e.session_seq())
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        let limited = store
            .list_ide_session_events(&session.id, 1, 2)
            .await
            .unwrap();
        assert_eq!(
            limited.iter().map(|e| e.session_seq()).collect::<Vec<_>>(),
            vec![2, 3]
        );

        // Invariants: scope required, session must exist, duplicate id rejected.
        // Bypass the constructor check to prove the store enforces scope too.
        let mut no_scope =
            IdeEvent::new("x.y", None, Some(RunId::new()), serde_json::json!({})).unwrap();
        no_scope.run_id = None;
        assert_eq!(
            store
                .append_ide_event(&mut no_scope)
                .await
                .unwrap_err()
                .code,
            routerai_errors::ErrorCode::ConfigurationInvalid
        );
        let mut missing_session = IdeEvent::new(
            "session.updated",
            Some(SessionId::from_string("ses_missing")),
            None,
            serde_json::json!({}),
        )
        .unwrap();
        assert_eq!(
            store
                .append_ide_event(&mut missing_session)
                .await
                .unwrap_err()
                .code,
            routerai_errors::ErrorCode::StorageOperationFailed
        );
        let mut duplicate = IdeEvent::new(
            "run.completed",
            Some(session.id.clone()),
            Some(run_a.clone()),
            serde_json::json!({}),
        )
        .unwrap();
        duplicate.id = first.id.clone();
        assert!(store.append_ide_event(&mut duplicate).await.is_err());
        // Failed appends must not have consumed a sequence number.
        assert_eq!(
            store
                .list_ide_run_events(&run_a, 0, 10)
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn memory_store_delete_run_removes_run_and_its_events() {
        let store = MemoryStore::new();
        let session = session();
        store.save_session(&session).await.unwrap();
        let agent_id = AgentId::new();
        let mut run = AgentRun::new(agent_id.clone(), serde_json::json!({}), None);
        run.status = RunStatus::Completed;
        let mut other = AgentRun::new(agent_id, serde_json::json!({}), None);
        other.status = RunStatus::Completed;
        store.save_run(&run).await.unwrap();
        store.save_run(&other).await.unwrap();
        for (run_id, kind) in [
            (&run.id, "run.started"),
            (&run.id, "run.completed"),
            (&other.id, "run.started"),
        ] {
            let mut event = IdeEvent::new(
                kind,
                Some(session.id.clone()),
                Some(run_id.clone()),
                serde_json::json!({}),
            )
            .unwrap();
            store.append_ide_event(&mut event).await.unwrap();
        }
        store.delete_run(&run.id).await.unwrap();
        assert!(store.get_run(&run.id).await.unwrap().is_none());
        assert!(store
            .list_ide_run_events(&run.id, 0, 100)
            .await
            .unwrap()
            .is_empty());
        assert!(store.get_run(&other.id).await.unwrap().is_some());
        assert_eq!(
            store
                .list_ide_run_events(&other.id, 0, 100)
                .await
                .unwrap()
                .len(),
            1
        );
        // Deleting an unknown run is a no-op.
        store.delete_run(&RunId::new()).await.unwrap();
    }

    #[tokio::test]
    async fn memory_store_save_message_preserves_identity_and_ordering() {
        let store = MemoryStore::new();
        let session = session();
        store.save_session(&session).await.unwrap();
        let mut message = Message::new(
            session.id.clone(),
            crate::ide::MessageRole::Assistant,
            "",
            crate::ide::MessageStatus::Streaming,
        );
        store.append_message(&mut message).await.unwrap();
        let original_seq = message.seq;
        let original_created = message.created_at;
        message.content = "final".to_string();
        message.status = crate::ide::MessageStatus::Done;
        message.session_id = SessionId::new();
        message.seq = 99;
        message.created_at = chrono::Utc::now() + chrono::Duration::hours(1);
        store.save_message(&message).await.unwrap();
        let stored = store.list_messages(&session.id, 0, 10).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].content, "final");
        assert_eq!(stored[0].status, crate::ide::MessageStatus::Done);
        assert_eq!(stored[0].session_id, session.id);
        assert_eq!(stored[0].seq, original_seq);
        assert_eq!(stored[0].created_at, original_created);
    }

    #[tokio::test]
    async fn memory_store_prunes_and_cascades_ide_events() {
        let store = MemoryStore::new();
        let project = Project::new("demo", "/tmp/demo-memory");
        store.save_project(&project).await.unwrap();
        let mut session = session();
        session.project_id = Some(project.id.clone());
        store.save_session(&session).await.unwrap();

        let now = Utc::now();
        let old = now - chrono::Duration::hours(2);
        let ancient = now - chrono::Duration::days(40);
        let agent_id = AgentId::new();

        let mut completed = AgentRun::new(agent_id.clone(), serde_json::json!({}), None);
        completed.status = RunStatus::Completed;
        let mut running = AgentRun::new(agent_id.clone(), serde_json::json!({}), None);
        running.status = RunStatus::Running;
        let mut timed_out = AgentRun::new(agent_id, serde_json::json!({}), None);
        timed_out.status = RunStatus::TimedOut;
        for run in [&completed, &running, &timed_out] {
            store.save_run(run).await.unwrap();
        }

        let add = |kind: &str, run: Option<&RunId>, ts: DateTime<Utc>| {
            let store = store.clone();
            let session_id = session.id.clone();
            let run = run.cloned();
            let kind = kind.to_string();
            async move {
                let mut event =
                    IdeEvent::new(&kind, Some(session_id), run, serde_json::json!({})).unwrap();
                event.timestamp = ts;
                store.append_ide_event(&mut event).await.unwrap();
                event.id
            }
        };

        // Deleted early: ephemeral events of terminal runs (completed + timed_out) past grace.
        let del_completed = add("message.delta", Some(&completed.id), old).await;
        let del_timed_out = add("tool_call.updated", Some(&timed_out.id), old).await;
        // Deleted by age.
        let del_ancient = add("run.completed", Some(&completed.id), ancient).await;
        // Kept: ephemeral of active run, critical of terminal run, recent ephemeral.
        let keep_running = add("plan.updated", Some(&running.id), old).await;
        let keep_critical = add("run.started", Some(&completed.id), old).await;
        let keep_recent = add("message.delta", Some(&completed.id), now).await;

        let pruned = store
            .prune_ide_events(
                now - chrono::Duration::days(30),
                now - chrono::Duration::hours(1),
            )
            .await
            .unwrap();
        assert_eq!(pruned, 3);
        for gone in [del_completed, del_timed_out, del_ancient] {
            assert!(store.get_ide_event(&gone).await.unwrap().is_none());
        }
        for kept in [keep_running, keep_critical, keep_recent] {
            assert!(store.get_ide_event(&kept).await.unwrap().is_some());
        }

        // Deleting the project cascades through the session to its events.
        let mut cascaded = IdeEvent::new(
            "session.updated",
            Some(session.id.clone()),
            None,
            serde_json::json!({}),
        )
        .unwrap();
        store.append_ide_event(&mut cascaded).await.unwrap();
        store.delete_project(&project.id).await.unwrap();
        assert!(store.get_ide_event(&cascaded.id).await.unwrap().is_none());
        assert!(store
            .list_ide_session_events(&session.id, 0, 10)
            .await
            .unwrap()
            .is_empty());

        // Run-only events survive session/project deletion.
        let mut run_only = IdeEvent::new(
            "run.failed",
            None,
            Some(completed.id.clone()),
            serde_json::json!({}),
        )
        .unwrap();
        store.append_ide_event(&mut run_only).await.unwrap();
        assert!(store.get_ide_event(&run_only.id).await.unwrap().is_some());
    }
}

#[cfg(feature = "sqlite")]
pub(crate) mod sqlite;
#[cfg(feature = "sqlite")]
pub use sqlite::{BackupInfo, SqliteStore, DEFAULT_BACKUP_RETENTION, SCHEMA_VERSION};

/// Map storage errors.
pub fn storage_err(e: impl std::fmt::Display) -> UnifiedError {
    UnifiedError::storage(e.to_string())
}

/// Storage error text of a SQLite `SQLITE_BUSY` / `SQLITE_BUSY_SNAPSHOT` /
/// `SQLITE_LOCKED` failure as produced by [`storage_err`], or `None` for
/// anything else. Used by the SQLite store to decide whether a failed
/// statement may be retried after a short backoff.
pub fn transient_sqlite_lock_code(err: &UnifiedError) -> Option<String> {
    const MARKER: &str = "error returned from database: (code: ";
    let message = &err.message;
    let start = message.find(MARKER)? + MARKER.len();
    let rest = &message[start..];
    let (code, _) = rest.split_once(')')?;
    let code = code.trim();
    matches!(code, "5" | "517" | "6").then(|| code.to_string())
}

/// Whether a storage error is a transient SQLite lock contention failure
/// (`SQLITE_BUSY`, `SQLITE_BUSY_SNAPSHOT`, `SQLITE_LOCKED`) that is safe to
/// retry.
pub fn is_transient_sqlite_lock(err: &UnifiedError) -> bool {
    transient_sqlite_lock_code(err).is_some()
}
