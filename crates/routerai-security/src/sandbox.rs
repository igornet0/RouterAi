//! Bounded execution for extension calls.
//!
//! This is cooperative resource control, not an OS sandbox: it enforces per-call
//! timeouts, concurrency and call budgets. Memory/CPU/FS isolation still requires
//! an out-of-process or WASM runner.

use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio::time::Instant;

/// Limits applied to every extension call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxLimits {
    /// Maximum wall-clock time per call.
    #[serde(with = "millis")]
    pub timeout: Duration,
    /// Maximum concurrent calls.
    pub max_concurrent: usize,
    /// Total calls allowed for the lifetime of this sandbox (0 = unlimited).
    pub max_calls: usize,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_concurrent: 4,
            max_calls: 10_000,
        }
    }
}

mod millis {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S>(d: &Duration, s: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        s.serialize_u64(d.as_millis() as u64)
    }

    pub fn deserialize<'de, D>(d: D) -> Result<Duration, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Duration::from_millis(u64::deserialize(d)?))
    }
}

/// Sandbox rejection or wrapped extension failure.
#[derive(Debug, thiserror::Error)]
pub enum SandboxError<E> {
    /// The call exceeded the per-call timeout.
    #[error("extension call timed out after {0:?}")]
    Timeout(Duration),
    /// The call budget is exhausted.
    #[error("extension call budget exhausted")]
    CallBudgetExceeded,
    /// All concurrency slots are busy and the caller chose non-blocking acquisition.
    #[error("extension concurrency limit reached")]
    Busy,
    /// The extension itself failed.
    #[error("extension call failed: {0}")]
    Operation(E),
}

impl<E: fmt::Display> SandboxError<E> {
    /// True when retrying outside the sandbox could succeed.
    pub fn is_capacity(&self) -> bool {
        matches!(self, SandboxError::CallBudgetExceeded | SandboxError::Busy)
    }
}

/// Per-extension execution guard. Cheap to clone (shared counters).
#[derive(Clone)]
pub struct Sandbox {
    limits: SandboxLimits,
    semaphore: Arc<Semaphore>,
    calls: Arc<AtomicUsize>,
    deadline: Option<Instant>,
}

impl Sandbox {
    /// Create a sandbox with the given limits.
    pub fn new(limits: SandboxLimits) -> Self {
        let semaphore = Arc::new(Semaphore::new(limits.max_concurrent.max(1)));
        Self {
            limits,
            semaphore,
            calls: Arc::new(AtomicUsize::new(0)),
            deadline: None,
        }
    }

    /// Create a sandbox with an absolute deadline (e.g. the agent run deadline).
    pub fn with_deadline(limits: SandboxLimits, deadline: Instant) -> Self {
        let mut sandbox = Self::new(limits);
        sandbox.deadline = Some(deadline);
        sandbox
    }

    /// Limits in use.
    pub fn limits(&self) -> &SandboxLimits {
        &self.limits
    }

    /// Calls started so far.
    pub fn calls_used(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    /// Run one call under timeout, concurrency and call-budget limits.
    pub async fn run<F, T, E>(&self, future: F) -> Result<T, SandboxError<E>>
    where
        F: Future<Output = Result<T, E>>,
        E: fmt::Display,
    {
        if self.limits.max_calls > 0 {
            let used = self.calls.fetch_add(1, Ordering::SeqCst);
            if used >= self.limits.max_calls {
                return Err(SandboxError::CallBudgetExceeded);
            }
        }

        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| SandboxError::Busy)?;

        let timeout = match self.deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                remaining.min(self.limits.timeout)
            }
            None => self.limits.timeout,
        };

        match tokio::time::timeout(timeout, future).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => Err(SandboxError::Operation(err)),
            Err(_) => Err(SandboxError::Timeout(timeout)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn timeout_is_enforced() {
        let sandbox = Sandbox::new(SandboxLimits {
            timeout: Duration::from_millis(10),
            ..SandboxLimits::default()
        });
        let result: Result<(), SandboxError<&str>> = sandbox
            .run(async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok(())
            })
            .await;
        assert!(matches!(result, Err(SandboxError::Timeout(_))));
    }

    #[tokio::test]
    async fn call_budget_is_enforced() {
        let sandbox = Sandbox::new(SandboxLimits {
            max_calls: 1,
            ..SandboxLimits::default()
        });
        let ok: Result<u8, SandboxError<&str>> = sandbox.run(async { Ok(1) }).await;
        assert_eq!(ok.unwrap(), 1);
        let denied: Result<u8, SandboxError<&str>> = sandbox.run(async { Ok(2) }).await;
        assert!(matches!(denied, Err(SandboxError::CallBudgetExceeded)));
    }

    #[tokio::test]
    async fn inner_error_is_preserved() {
        let sandbox = Sandbox::new(SandboxLimits::default());
        let result: Result<(), SandboxError<&str>> = sandbox.run(async { Err("boom") }).await;
        match result {
            Err(SandboxError::Operation("boom")) => {}
            other => panic!("unexpected: {other:?}"),
        }
    }
}
