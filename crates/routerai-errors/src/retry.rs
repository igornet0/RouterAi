use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum RetryPolicy {
    #[default]
    Never,

    Immediate {
        max_attempts: u32,
    },

    Exponential {
        max_attempts: u32,
        initial_delay_ms: u64,
        max_delay_ms: u64,
    },

    Conditional {
        reason: String,
    },
}

impl RetryPolicy {
    pub fn retryable(&self) -> bool {
        !matches!(self, Self::Never)
    }
}
