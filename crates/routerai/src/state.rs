//! Long-lived agent state (separate from Event / Run / Memory).
//!
//! [`StateStore`] keeps a hot in-memory cache of [`AgentState`] documents and,
//! when attached to a [`Store`](crate::store::Store) via
//! [`StateStore::with_store`], writes every mutation through to the backing
//! persistence. [`StateStore::hydrate`] (also called by
//! [`RouterRuntime::hydrate_from_store`](crate::RouterRuntime::hydrate_from_store))
//! loads persisted documents back into the cache on startup.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::ids::AgentId;
use crate::store::Store;
use routerai_errors::Result;

/// Current state of a long-lived subject under an agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentState {
    /// Agent lineage or version id.
    pub agent_id: AgentId,
    /// Subject (e.g. customer id, chat id).
    pub subject_id: String,
    /// Free-form state document.
    pub data: Value,
    /// Updated.
    pub updated_at: DateTime<Utc>,
}

impl AgentState {
    /// New empty state.
    pub fn new(agent_id: AgentId, subject_id: impl Into<String>) -> Self {
        Self {
            agent_id,
            subject_id: subject_id.into(),
            data: Value::Object(Default::default()),
            updated_at: Utc::now(),
        }
    }
}

/// Agent state store: in-memory cache with optional write-through persistence.
#[derive(Clone, Default)]
pub struct StateStore {
    map: Arc<RwLock<HashMap<String, AgentState>>>,
    /// Backing store; `None` keeps the store purely in memory.
    store: Option<Arc<dyn Store>>,
}

impl StateStore {
    /// Empty in-memory store.
    pub fn new() -> Self {
        Self::default()
    }

    /// In-memory cache backed by write-through persistence in `store`.
    pub fn with_store(store: Arc<dyn Store>) -> Self {
        Self {
            map: Arc::new(RwLock::new(HashMap::new())),
            store: Some(store),
        }
    }

    /// The backing store, when persistence is attached.
    pub fn store(&self) -> Option<&Arc<dyn Store>> {
        self.store.as_ref()
    }

    /// Key of a state document inside the cache / store.
    pub fn state_key(agent_id: &AgentId, subject_id: &str) -> String {
        format!("{agent_id}:{subject_id}")
    }

    /// Replace the hot cache with every state document persisted in the
    /// backing store. No-op without a backing store.
    pub async fn hydrate(&self) -> Result<usize> {
        let Some(store) = &self.store else {
            return Ok(0);
        };
        let agents = store.list_agents().await?;
        let mut loaded = HashMap::new();
        for agent in agents {
            for state in store.list_agent_states(&agent.id).await? {
                loaded.insert(Self::state_key(&state.agent_id, &state.subject_id), state);
            }
        }
        let count = loaded.len();
        *self.map.write().await = loaded;
        Ok(count)
    }

    /// Get a state document (cache first, then the backing store).
    pub async fn get(&self, agent_id: &AgentId, subject_id: &str) -> Option<AgentState> {
        let key = Self::state_key(agent_id, subject_id);
        if let Some(state) = self.map.read().await.get(&key).cloned() {
            return Some(state);
        }
        let store = self.store.as_ref()?;
        match store.get_agent_state(agent_id, subject_id).await {
            Ok(Some(state)) => {
                self.map.write().await.insert(key, state.clone());
                Some(state)
            }
            Ok(None) => None,
            Err(err) => {
                tracing::warn!(error = %err, "failed to load agent state from store");
                None
            }
        }
    }

    /// Upsert a state document (write-through when a backing store is attached).
    pub async fn upsert(&self, mut state: AgentState) -> Result<AgentState> {
        state.updated_at = Utc::now();
        if let Some(store) = &self.store {
            store.save_agent_state(&state).await?;
        }
        let k = Self::state_key(&state.agent_id, &state.subject_id);
        self.map.write().await.insert(k, state.clone());
        Ok(state)
    }

    /// Delete a state document. Returns `true` when a document was removed.
    pub async fn delete(&self, agent_id: &AgentId, subject_id: &str) -> Result<bool> {
        let key = Self::state_key(agent_id, subject_id);
        let removed = self.map.write().await.remove(&key).is_some();
        if let Some(store) = &self.store {
            store.delete_agent_state(agent_id, subject_id).await?;
            return Ok(removed);
        }
        Ok(removed)
    }

    /// List state documents for an agent (cache, falling back to the backing
    /// store when persistence is attached).
    pub async fn list_for_agent(&self, agent_id: &AgentId) -> Vec<AgentState> {
        if let Some(store) = &self.store {
            match store.list_agent_states(agent_id).await {
                Ok(mut states) => {
                    states.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
                    return states;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "failed to list agent state from store; using cache");
                }
            }
        }
        let mut states: Vec<AgentState> = self
            .map
            .read()
            .await
            .values()
            .filter(|s| &s.agent_id == agent_id)
            .cloned()
            .collect();
        states.sort_by(|a, b| a.subject_id.cmp(&b.subject_id));
        states
    }
}
