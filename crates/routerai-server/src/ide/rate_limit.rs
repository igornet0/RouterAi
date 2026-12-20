//! In-process sliding-window rate limiter for run creation (Phase 5).
//!
//! `POST /api/v1/sessions/{id}/runs` and `POST /api/v1/sessions/{id}/regenerate`
//! are the only endpoints that spend provider budget and occupy a run slot, so
//! they are the ones rate-limited. The limiter is keyed per client (the bearer
//! token hash when auth is enabled, otherwise the peer address) and keeps at
//! most [`MAX_RATE_LIMIT_CLIENTS`] keys, evicting the least recently used one
//! to bound memory. A limit of `0` disables limiting.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;

use crate::ide::routes::IdeState;

/// Counts acquisitions per client inside a sliding window.
#[derive(Debug)]
pub struct RunRateLimiter {
    max_requests: u64,
    window: Duration,
    clients: Mutex<Clients>,
}

#[derive(Debug, Default)]
struct Clients {
    entries: HashMap<String, VecDeque<Instant>>,
    /// Insertion order for LRU eviction (oldest first). A key is re-pushed
    /// when it is used, so stale duplicates are skipped during eviction.
    order: VecDeque<String>,
}

/// Outcome of a rate-limit check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitDecision {
    /// Whether the request may proceed.
    pub allowed: bool,
    /// Seconds until the oldest request leaves the window (for `Retry-After`).
    pub retry_after_secs: u64,
    /// Requests remaining in the current window after this one.
    pub remaining: u64,
}

impl RunRateLimiter {
    /// Create a limiter allowing `max_requests` per `window`. `max_requests ==
    /// 0` disables limiting (every call is allowed).
    pub fn new(max_requests: u64, window: Duration) -> Self {
        Self {
            max_requests,
            window: window.max(Duration::from_secs(1)),
            clients: Mutex::new(Clients::default()),
        }
    }

    /// Whether limiting is active.
    pub fn is_enabled(&self) -> bool {
        self.max_requests > 0
    }

    /// Check and count one request for `key` at `now`.
    pub fn check_at(&self, key: &str, now: Instant) -> RateLimitDecision {
        if self.max_requests == 0 {
            return RateLimitDecision {
                allowed: true,
                retry_after_secs: 0,
                remaining: 0,
            };
        }
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let window = self.window;
        let max = self.max_requests;
        if !clients.entries.contains_key(key)
            && clients.entries.len() >= routerai::ide::MAX_RATE_LIMIT_CLIENTS
        {
            evict_oldest(&mut clients);
        }
        let entries = clients.entries.entry(key.to_string()).or_default();
        while let Some(oldest) = entries.front() {
            if now.duration_since(*oldest) >= window {
                entries.pop_front();
            } else {
                break;
            }
        }
        let decision = if (entries.len() as u64) < max {
            entries.push_back(now);
            RateLimitDecision {
                allowed: true,
                retry_after_secs: 0,
                remaining: max.saturating_sub(entries.len() as u64),
            }
        } else {
            let oldest = entries.front().copied().unwrap_or(now);
            let elapsed = now.duration_since(oldest);
            let wait = window.saturating_sub(elapsed);
            RateLimitDecision {
                allowed: false,
                retry_after_secs: wait.as_secs().max(1),
                remaining: 0,
            }
        };
        clients.order.push_back(key.to_string());
        decision
    }

    /// Number of tracked client keys (for tests/diagnostics).
    #[cfg(test)]
    pub fn tracked_clients(&self) -> usize {
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entries
            .len()
    }
}

fn evict_oldest(clients: &mut Clients) {
    while let Some(candidate) = clients.order.pop_front() {
        if clients.entries.remove(&candidate).is_some() {
            break;
        }
    }
    // Defensive: if the order queue and the map ever diverge, drop an
    // arbitrary key so the map stays bounded.
    while clients.entries.len() >= routerai::ide::MAX_RATE_LIMIT_CLIENTS {
        let Some(key) = clients.entries.keys().next().cloned() else {
            break;
        };
        clients.entries.remove(&key);
    }
}

/// Shared limiter handle stored in [`IdeState`].
pub type SharedRateLimiter = Arc<RunRateLimiter>;

/// Derive the rate-limit key for a request: the bearer token (hashed so the
/// raw token is never retained) when present, otherwise the client address.
pub fn client_key(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    if let Some(token) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        return format!("token:{:016x}", fnv1a(token.as_bytes()));
    }
    match peer {
        Some(addr) => format!("peer:{}", addr.ip()),
        None => "peer:unknown".to_string(),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Enforce the run-start rate limit for one request. Returns the decision; the
/// caller responds with 429 + `Retry-After` when `!decision.allowed`.
pub fn check_run_rate_limit(state: &IdeState, headers: &HeaderMap) -> RateLimitDecision {
    if !state.rate_limiter.is_enabled() {
        return RateLimitDecision {
            allowed: true,
            retry_after_secs: 0,
            remaining: 0,
        };
    }
    state
        .rate_limiter
        .check_at(&client_key(headers, state.peer_addr), Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_up_to_limit_then_rejects_with_retry_after() {
        let limiter = RunRateLimiter::new(3, Duration::from_secs(60));
        let t0 = Instant::now();
        for i in 0..3 {
            let decision = limiter.check_at("c1", t0);
            assert!(decision.allowed, "request {i}");
            assert_eq!(decision.remaining, 2 - i);
        }
        let blocked = limiter.check_at("c1", t0 + Duration::from_secs(10));
        assert!(!blocked.allowed);
        assert_eq!(blocked.retry_after_secs, 50);
        // A different client is unaffected.
        assert!(limiter.check_at("c2", t0 + Duration::from_secs(10)).allowed);
        // After the window passes the client is allowed again.
        assert!(limiter.check_at("c1", t0 + Duration::from_secs(60)).allowed);
    }

    #[test]
    fn zero_limit_disables_limiting() {
        let limiter = RunRateLimiter::new(0, Duration::from_secs(60));
        assert!(!limiter.is_enabled());
        let t0 = Instant::now();
        for _ in 0..100 {
            assert!(limiter.check_at("c1", t0).allowed);
        }
        assert_eq!(limiter.tracked_clients(), 0);
    }

    #[test]
    fn tracked_clients_are_bounded() {
        let limiter = RunRateLimiter::new(1, Duration::from_secs(60));
        let t0 = Instant::now();
        let max = routerai::ide::MAX_RATE_LIMIT_CLIENTS;
        for i in 0..(max + 25) {
            assert!(limiter.check_at(&format!("client-{i}"), t0).allowed);
        }
        assert!(limiter.tracked_clients() <= max);
        assert_eq!(limiter.tracked_clients(), max);
    }

    #[test]
    fn client_key_prefers_bearer_token() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer secret-token"),
        );
        let with_token = client_key(&headers, Some("127.0.0.1:1234".parse().unwrap()));
        assert!(with_token.starts_with("token:"));
        assert!(!with_token.contains("secret-token"));
        let without = client_key(&HeaderMap::new(), Some("127.0.0.1:1234".parse().unwrap()));
        assert_eq!(without, "peer:127.0.0.1");
    }
}
