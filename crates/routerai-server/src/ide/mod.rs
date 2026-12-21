//! IDE backend API layer (Phases 1–4).
//!
//! Provides the `/api/v1/*` IDE endpoints (health, settings, auth bootstrap,
//! projects, sessions, messages, model catalog, replayable SSE event streams,
//! tool catalogue and operator permission endpoints) with local bearer
//! authentication, a unified JSON error envelope and periodic event-retention
//! cleanup. The domain model and persistence live in [`routerai::ide`] /
//! [`routerai::store`].

pub mod auth;
pub mod backup;
pub mod cleanup;
pub mod error;
pub mod extensions;
pub mod fs_browser;
#[cfg(test)]
mod extensions_tests;
#[cfg(test)]
mod hardening_tests;
pub mod models;
#[cfg(test)]
mod permission_tests;
pub mod permissions;
pub mod providers;
#[cfg(test)]
mod phase6_tests;
pub mod rate_limit;
pub mod routes;
#[cfg(test)]
mod run_tests;
pub mod sse;
pub mod usage;
#[cfg(test)]
mod tests;

pub use auth::{auth_middleware, AuthState};
pub use error::error_envelope_middleware;
pub use routes::IdeState;
