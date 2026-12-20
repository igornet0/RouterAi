//! Server-Sent Events for IDE runs and sessions (Phase 2).
//!
//! `GET /api/v1/runs/{id}/events` streams one run (closing after its terminal
//! event); `GET /api/v1/sessions/{id}/events` streams every event of a session
//! and stays open. Both replay persisted events from the cursor given by
//! `Last-Event-ID` (an event id, preferred) or `?after_seq=` (an opaque cursor
//! token, see [`encode_cursor`]; a legacy bare integer is still accepted) and
//! then follow live broadcasts.
//!
//! The broadcast channel is only a wake-up hint: every wake-up (including
//! `Lagged`) reloads persisted events after the last delivered cursor, so events
//! are never skipped or duplicated. Each event is persisted before delivery.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::stream;
use routerai::ide::IdeEvent;
use routerai::{EventId, RouterRuntime, RunId, RunStatus, SessionId, UnifiedError};
use serde::Deserialize;
use tokio::sync::{broadcast, watch};

use crate::ide::error::ApiError;
use crate::ide::routes::IdeState;

/// Number of persisted events fetched per replay batch.
const REPLAY_BATCH: usize = 256;
/// SSE reconnect hint sent with every real event.
const RETRY: Duration = Duration::from_millis(2000);
/// Heartbeat interval when the stream is idle.
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
pub(crate) struct EventsQuery {
    #[serde(default)]
    after_seq: Option<String>,
}

enum Scope {
    Run(RunId),
    Session(SessionId),
}

/// Decrements the runtime's live SSE subscriber gauge when the stream is
/// dropped (client disconnect, terminal event, shutdown).
struct SubscriberGuard {
    runtime: Arc<RouterRuntime>,
}

impl SubscriberGuard {
    fn new(runtime: Arc<RouterRuntime>) -> Self {
        runtime.metrics().sse_subscriber_opened();
        Self { runtime }
    }
}

impl Drop for SubscriberGuard {
    fn drop(&mut self) {
        self.runtime.metrics().sse_subscriber_closed();
    }
}

struct StreamState {
    runtime: Arc<RouterRuntime>,
    scope: Scope,
    /// Opaque resume cursor (see [`encode_cursor`]).
    cursor: String,
    rx: broadcast::Receiver<IdeEvent>,
    shutdown: watch::Receiver<bool>,
    buffer: VecDeque<IdeEvent>,
    replay_pending: bool,
    terminal_seen: bool,
    run_post_checked: bool,
    reset_pending: bool,
    _subscriber: SubscriberGuard,
}

/// Encode a resume cursor for `?after_seq=` as an opaque token.
///
/// The wire format is versioned so the underlying sequence (`seq` for a run
/// stream, the hidden `session_seq` for a session stream) is an implementation
/// detail of the server:
///
/// * `seq.<n>` — plaintext integer cursor (no client-visible relation to
///   internal ordering).
/// * `s<hex>` — XOR-obfuscated integer, e.g. persisted client cursors stay
///   opaque even at rest in browser history/logs.
///
/// [`decode_cursor`] accepts the token, the legacy bare integer (backward
/// compatibility with clients written against Phase 2 builds) and a
/// `Last-Event-ID` event id prefix.
pub(crate) fn encode_cursor(seq: i64) -> String {
    const MASK: u64 = 0x5a5a_f00d_1357_9bdf;
    let mixed = (seq as u64) ^ MASK;
    format!("s{mixed:016x}")
}

/// Parse a cursor token produced by [`encode_cursor`] or a legacy bare
/// integer. Returns `None` for malformed input.
pub(crate) fn decode_cursor(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    if let Ok(value) = raw.parse::<i64>() {
        return Some(value.max(0));
    }
    if let Some(hex) = raw.strip_prefix('s') {
        if let Ok(mixed) = u64::from_str_radix(hex, 16) {
            const MASK: u64 = 0x5a5a_f00d_1357_9bdf;
            let value = (mixed ^ MASK) as i64;
            return Some(value.max(0));
        }
    }
    None
}

fn scope_seq(scope: &Scope, event: &IdeEvent) -> i64 {
    match scope {
        Scope::Run(_) => event.seq,
        Scope::Session(_) => event.session_seq(),
    }
}

fn parse_cursor(_scope: &Scope, cursor: &str) -> i64 {
    decode_cursor(cursor).unwrap_or(0)
}

impl StreamState {
    async fn fetch(&self, limit: usize) -> Result<Vec<IdeEvent>, UnifiedError> {
        let cursor = parse_cursor(&self.scope, &self.cursor);
        match &self.scope {
            Scope::Run(run_id) => {
                self.runtime
                    .store()
                    .list_ide_run_events(run_id, cursor, limit)
                    .await
            }
            Scope::Session(session_id) => {
                self.runtime
                    .store()
                    .list_ide_session_events(session_id, cursor, limit)
                    .await
            }
        }
    }

    async fn is_run_terminal(&self, run_id: &RunId) -> Result<bool, UnifiedError> {
        let run = self.runtime.store().get_run(run_id).await?;
        Ok(run.is_some_and(|run| {
            matches!(
                run.status,
                RunStatus::Completed
                    | RunStatus::Failed
                    | RunStatus::Cancelled
                    | RunStatus::TimedOut
            )
        }))
    }

    /// Produce the next SSE event, or `None` when the stream should close.
    async fn next_event(&mut self) -> Option<Event> {
        loop {
            if *self.shutdown.borrow() {
                return None;
            }
            if self.reset_pending {
                self.reset_pending = false;
                // Synthetic reset marker: no SSE id, not persisted.
                return Some(
                    Event::default()
                        .event("stream.reset")
                        .data(r#"{"reason":"unknown_last_event_id"}"#),
                );
            }
            // Buffered events are delivered in cursor order before any reload.
            if let Some(event) = self.buffer.pop_front() {
                self.cursor = encode_cursor(scope_seq(&self.scope, &event));
                if matches!(self.scope, Scope::Run(_)) && event.is_terminal() {
                    self.terminal_seen = true;
                }
                if let Some(sse) = sse_event(&event) {
                    return Some(sse);
                }
                continue;
            }
            // Terminal always closes the run stream once the buffer is drained.
            if self.terminal_seen {
                return None;
            }
            if self.replay_pending {
                match self.fetch(REPLAY_BATCH).await {
                    Ok(events) => {
                        if events.len() < REPLAY_BATCH {
                            self.replay_pending = false;
                        }
                        if !events.is_empty() {
                            self.buffer.extend(events);
                        } else if let Scope::Run(run_id) = &self.scope {
                            // A full replay batch may have stopped just before
                            // the events written by a finishing run (the run
                            // row turns terminal before its last events are
                            // persisted). Only an empty fetch proves there is
                            // nothing left to deliver, so keep reloading after
                            // each batch instead of closing early.
                            if !self.run_post_checked {
                                match self.is_run_terminal(run_id).await {
                                    Ok(true) => {
                                        // One extra fetch right after the
                                        // terminal status was observed catches a
                                        // terminal event persisted between the
                                        // lookup and this check.
                                        match self.fetch(REPLAY_BATCH).await {
                                            Ok(events) if !events.is_empty() => {
                                                if events.len() >= REPLAY_BATCH {
                                                    self.replay_pending = true;
                                                }
                                                self.buffer.extend(events);
                                                continue;
                                            }
                                            _ => {
                                                self.run_post_checked = true;
                                                return None;
                                            }
                                        }
                                    }
                                    Ok(false) => {}
                                    Err(err) => {
                                        tracing::error!(error = %err, "IDE SSE run lookup failed; closing stream");
                                        return None;
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    Err(err) => {
                        tracing::error!(error = %err, "IDE SSE replay failed; closing stream");
                        return None;
                    }
                }
            }
            // After replay drains, a run that is already terminal in the store
            // gets one extra fetch (to catch a racing terminal event) and then
            // closes even if no terminal event was ever persisted.
            if let Scope::Run(run_id) = &self.scope {
                if !self.run_post_checked {
                    self.run_post_checked = true;
                    match self.is_run_terminal(run_id).await {
                        Ok(true) => match self.fetch(REPLAY_BATCH).await {
                            Ok(events) if !events.is_empty() => {
                                if events.len() >= REPLAY_BATCH {
                                    self.replay_pending = true;
                                }
                                self.buffer.extend(events);
                                continue;
                            }
                            Ok(_) => return None,
                            Err(err) => {
                                tracing::error!(
                                    error = %err,
                                    "IDE SSE terminal fetch failed; closing stream"
                                );
                                return None;
                            }
                        },
                        Ok(false) => {}
                        Err(err) => {
                            tracing::error!(error = %err, "IDE SSE run lookup failed; closing stream");
                            return None;
                        }
                    }
                }
            }
            // Idle: wait for a broadcast wake-up (any event type/scope) or shutdown.
            tokio::select! {
                biased;
                changed = self.shutdown.changed() => {
                    match changed {
                        Ok(()) => {
                            if *self.shutdown.borrow() {
                                return None;
                            }
                        }
                        Err(_) => return None,
                    }
                }
                received = self.rx.recv() => {
                    match received {
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            // Hint only: reload persisted events after our cursor.
                            self.replay_pending = true;
                        }
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        }
    }
}

fn sse_event(event: &IdeEvent) -> Option<Event> {
    match Event::default()
        .id(event.id.to_string())
        .event(event.event_type.clone())
        .retry(RETRY)
        .json_data(event)
    {
        Ok(sse) => Some(sse),
        Err(err) => {
            tracing::error!(
                event_id = %event.id,
                error = %err,
                "failed to serialize IDE event for SSE; skipping"
            );
            None
        }
    }
}

fn sse_response(state: StreamState) -> Response {
    let stream = stream::unfold(state, |mut state| async move {
        let next = state.next_event().await;
        next.map(|event| (Ok::<Event, Infallible>(event), state))
    });
    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(KEEP_ALIVE_INTERVAL)
                .text("keep-alive"),
        )
        .into_response()
}

/// Resolve the replay cursor from `Last-Event-ID` (preferred) or `?after_seq=`.
///
/// Returns `(cursor, reset)` where `reset = true` means the header referenced
/// an unknown or out-of-scope event: replay starts from the beginning and a
/// synthetic `stream.reset` event is sent first.
async fn resolve_cursor(
    state: &IdeState,
    scope: &Scope,
    query: &EventsQuery,
    headers: &HeaderMap,
) -> Result<(String, bool), ApiError> {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|raw| !raw.is_empty());
    if let Some(raw) = last_event_id {
        let id = EventId::from_string(raw.to_string());
        let event = state
            .runtime
            .store()
            .get_ide_event(&id)
            .await
            .map_err(ApiError::from)?;
        let cursor = match event {
            Some(event) => match scope {
                Scope::Run(run_id) if event.run_id.as_ref() == Some(run_id) => Some(event.seq),
                Scope::Session(session_id) if event.session_id.as_ref() == Some(session_id) => {
                    Some(event.session_seq())
                }
                _ => None,
            },
            None => None,
        };
        return Ok(match cursor {
            Some(cursor) => (encode_cursor(cursor), false),
            None => (encode_cursor(0), true),
        });
    }
    let cursor = match query.after_seq.as_deref().map(str::trim) {
        None | Some("") => 0,
        Some(raw) => decode_cursor(raw).ok_or_else(|| {
            ApiError::bad_request(format!(
                "invalid after_seq cursor '{raw}': expected an opaque cursor token or a non-negative integer"
            ))
        })?,
    };
    Ok((encode_cursor(cursor), false))
}

/// `GET /api/v1/runs/{id}/events` — SSE stream of one run (replay + live).
pub(crate) async fn run_events(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let run_id = RunId::from_string(id.clone());
    if state
        .runtime
        .store()
        .get_run(&run_id)
        .await
        .map_err(ApiError::from)?
        .is_none()
    {
        return Err(ApiError::not_found(format!("run {id} not found")));
    }
    let scope = Scope::Run(run_id);
    let (cursor, reset_pending) = resolve_cursor(&state, &scope, &query, &headers).await?;
    // Subscribe before the stream starts replaying so nothing is missed.
    let rx = state.runtime.subscribe_ide_events();
    let shutdown = state.shutdown.clone();
    let runtime = Arc::clone(&state.runtime);
    Ok(sse_response(StreamState {
        runtime,
        scope,
        cursor,
        rx,
        shutdown,
        buffer: VecDeque::new(),
        replay_pending: true,
        terminal_seen: false,
        run_post_checked: false,
        reset_pending,
        _subscriber: SubscriberGuard::new(Arc::clone(&state.runtime)),
    }))
}

/// `GET /api/v1/sessions/{id}/events` — SSE stream of a session (replay + live).
pub(crate) async fn session_events(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let session_id = SessionId::from_string(id.clone());
    if state
        .runtime
        .store()
        .get_session(&session_id)
        .await
        .map_err(ApiError::from)?
        .is_none()
    {
        return Err(ApiError::not_found(format!("session {id} not found")));
    }
    let scope = Scope::Session(session_id);
    let (cursor, reset_pending) = resolve_cursor(&state, &scope, &query, &headers).await?;
    let rx = state.runtime.subscribe_ide_events();
    let shutdown = state.shutdown.clone();
    let runtime = Arc::clone(&state.runtime);
    Ok(sse_response(StreamState {
        runtime,
        scope,
        cursor,
        rx,
        shutdown,
        buffer: VecDeque::new(),
        replay_pending: true,
        terminal_seen: false,
        run_post_checked: false,
        reset_pending,
        _subscriber: SubscriberGuard::new(Arc::clone(&state.runtime)),
    }))
}
