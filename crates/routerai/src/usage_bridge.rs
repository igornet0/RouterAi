//! Bridge types from universal-ai usage/cost into runs.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

/// Token usage on a run (subset of universal-ai Usage).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunUsage {
    /// Prompt tokens.
    pub prompt_tokens: u64,
    /// Completion tokens.
    pub completion_tokens: u64,
    /// Total.
    pub total_tokens: u64,
    /// Prompt tokens served from the provider cache (subset of `prompt_tokens`).
    #[serde(default)]
    pub cached_tokens: u64,
    /// Prompt tokens written to the provider cache (subset of `prompt_tokens`).
    #[serde(default)]
    pub cache_creation_tokens: u64,
    /// Reasoning tokens (subset of `completion_tokens`).
    #[serde(default)]
    pub reasoning_tokens: u64,
}

impl From<&universal_ai::Usage> for RunUsage {
    fn from(u: &universal_ai::Usage) -> Self {
        Self {
            prompt_tokens: u.prompt_tokens,
            completion_tokens: u.completion_tokens,
            total_tokens: u.total_tokens,
            cached_tokens: u.cached_tokens.unwrap_or(0),
            cache_creation_tokens: u.cache_creation_tokens.unwrap_or(0),
            reasoning_tokens: u.reasoning_tokens.unwrap_or(0),
        }
    }
}

impl RunUsage {
    /// Add another usage report into this total (saturating at `u64::MAX`).
    pub fn add(&mut self, other: &RunUsage) {
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(other.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(other.cached_tokens);
        self.cache_creation_tokens = self
            .cache_creation_tokens
            .saturating_add(other.cache_creation_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
    }
}

/// Cost amount for a run step / total.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunCost {
    /// USD amount.
    pub amount: Decimal,
}

impl From<&universal_ai::Cost> for RunCost {
    fn from(c: &universal_ai::Cost) -> Self {
        Self { amount: c.amount }
    }
}
