//! Agent memory — facts the agent may use (separate from State / Run / Event).
//!
//! [`AgentMemoryStore`] keeps a hot in-memory view of [`MemoryItem`]s and,
//! when attached to a [`Store`](crate::store::Store) via
//! [`AgentMemoryStore::with_store`], writes every mutation through to the
//! backing persistence. [`AgentMemoryStore::hydrate`] loads persisted items
//! back into the cache on startup.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::ids::AgentId;
use crate::store::Store;
use routerai_errors::Result;

/// One memory item.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryItem {
    /// Id.
    pub id: String,
    /// Agent.
    pub agent_id: AgentId,
    /// Optional subject scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject_id: Option<String>,
    /// Content.
    pub content: String,
    /// Optional tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Created.
    pub created_at: DateTime<Utc>,
}

/// Agent memory store: in-memory cache with optional write-through persistence.
#[derive(Clone, Default)]
pub struct AgentMemoryStore {
    items: Arc<RwLock<HashMap<String, MemoryItem>>>,
    /// Backing store; `None` keeps the store purely in memory.
    store: Option<Arc<dyn Store>>,
}

impl AgentMemoryStore {
    /// Empty in-memory store.
    pub fn new() -> Self {
        Self::default()
    }

    /// In-memory cache backed by write-through persistence in `store`.
    pub fn with_store(store: Arc<dyn Store>) -> Self {
        Self {
            items: Arc::new(RwLock::new(HashMap::new())),
            store: Some(store),
        }
    }

    /// The backing store, when persistence is attached.
    pub fn store(&self) -> Option<&Arc<dyn Store>> {
        self.store.as_ref()
    }

    /// Replace the hot cache with every memory item persisted in the backing
    /// store. No-op without a backing store.
    pub async fn hydrate(&self) -> Result<usize> {
        let Some(store) = &self.store else {
            return Ok(0);
        };
        let agents = store.list_agents().await?;
        let mut loaded = HashMap::new();
        for agent in agents {
            for item in store.list_memory_items(&agent.id, None).await? {
                loaded.insert(item.id.clone(), item);
            }
        }
        let count = loaded.len();
        *self.items.write().await = loaded;
        Ok(count)
    }

    /// Add a memory item (write-through when a backing store is attached).
    pub async fn add(
        &self,
        agent_id: AgentId,
        content: impl Into<String>,
        subject_id: Option<String>,
        tags: Vec<String>,
    ) -> Result<MemoryItem> {
        let item = MemoryItem {
            id: format!("mem_{}", Uuid::new_v4().simple()),
            agent_id,
            subject_id,
            content: content.into(),
            tags,
            created_at: Utc::now(),
        };
        if let Some(store) = &self.store {
            store.save_memory_item(&item).await?;
        }
        self.items
            .write()
            .await
            .insert(item.id.clone(), item.clone());
        Ok(item)
    }

    /// List memory items for an agent (optionally filtered by subject).
    pub async fn list(&self, agent_id: &AgentId, subject_id: Option<&str>) -> Vec<MemoryItem> {
        if let Some(store) = &self.store {
            match store.list_memory_items(agent_id, subject_id).await {
                Ok(items) => {
                    let mut items = items;
                    items.sort_by(|a, b| {
                        a.created_at
                            .cmp(&b.created_at)
                            .then_with(|| a.id.cmp(&b.id))
                    });
                    return items;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "failed to list agent memory from store; using cache");
                }
            }
        }
        let mut items: Vec<MemoryItem> = self
            .items
            .read()
            .await
            .values()
            .filter(|m| &m.agent_id == agent_id)
            .filter(|m| match subject_id {
                Some(s) => m.subject_id.as_deref() == Some(s),
                None => true,
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    /// Remove a memory item. Returns `true` when an item was removed.
    pub async fn remove(&self, id: &str) -> bool {
        let removed = self.items.write().await.remove(id).is_some();
        if let Some(store) = &self.store {
            match store.delete_memory_item(id).await {
                Ok(deleted) => {
                    self.items.write().await.remove(id);
                    return removed || deleted;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "failed to delete agent memory item from store");
                }
            }
        }
        removed
    }
}
