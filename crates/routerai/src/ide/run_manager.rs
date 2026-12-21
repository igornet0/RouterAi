//! IDE run manager: background streaming agent runs over the Phase 2 SSE transport.
//!
//! [`RunManager`] owns the lifecycle of IDE runs: it validates a session, appends
//! the user/assistant messages, persists an [`AgentRun`], registers the run as
//! active (one active run per session), and spawns a Tokio task that streams the
//! model response and tool calls as [`IdeEvent`](crate::ide::IdeEvent)s.
//!
//! Concurrency is bounded by a semaphore; cancellation is cooperative through a
//! [`CancelSignal`] (shared with the tool-call context so long-running
//! terminal sessions are torn down when a run is cancelled); every terminal path
//! persists the assistant message (partial content included) before emitting
//! `message.completed` and the terminal `run.*` event.
//!
//! Phase 4: before executing a tool whose permission requires operator consent
//! (`Shell`, `GitWrite`, `FsWrite`, `Network`, `FsRead`) the run loop consults
//! persisted grants and, when none covers the call, parks in
//! [`RunStatus::WaitingForPermission`] until the operator approves, denies,
//! cancels or lets the request expire.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use futures::StreamExt;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use universal_ai::{
    AiClient, AiError, Capability, ChatBuilder, CostStatus, Message as AiMessage, RequestId,
    RequestUsage, StreamEvent, ToolCall, ToolResult, Usage,
};

use crate::agent::{Agent, RunMode};
use crate::agent_tools::AgentToolset;
use crate::event::Event;
use crate::ide::context::{DEFAULT_SYSTEM_PROMPT, MAX_TOOL_OUTPUT_CHARS};
use crate::ide::metrics::RunOutcome;
use crate::ide::permissions::{resource_for_call, risk_for, PermissionOutcome};
use crate::ide::{
    build_context, format_user_content, truncate_tool_output, ContextBudget, Message, MessageRole,
    MessageStatus, ModelRef, Session, SessionStatus,
};
use crate::ids::{AgentId, MessageId, RunId, SessionId};
use crate::run::{AgentRun, RunStatus, RunStepKind};
use crate::runtime::{logical_charge, tool_error_payload, RouterRuntime, MAX_TOOL_CALLS_PER_TURN};
use crate::tool::ToolDefinition;
use crate::usage_bridge::{RunCost, RunUsage};
use routerai_errors::{ErrorEnvelope, Result, UnifiedError};
use routerai_security::{CancelSignal, Permission, Permissions, ProgressReporter, ToolCallContext};

/// Default maximum number of agent runs executing concurrently.
pub const DEFAULT_MAX_CONCURRENT_RUNS: usize = 4;

/// A new user message supplied when starting a run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewRunMessage {
    /// Message text (must not be blank).
    pub content: String,
    /// Attachment metadata (inline text is extracted by the context engine).
    #[serde(default)]
    pub attachments: Vec<Value>,
}

/// Body of `POST /api/v1/sessions/{id}/runs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRunRequest {
    /// New user message. When omitted, the last user message of the session is
    /// re-run.
    #[serde(default)]
    pub message: Option<NewRunMessage>,
    /// Per-run model override; defaults to the session model.
    #[serde(default)]
    pub model: Option<ModelRef>,
    /// Per-run agent override; defaults to the session agent.
    #[serde(default)]
    pub agent_id: Option<String>,
}

/// Body of `POST /api/v1/sessions/{id}/regenerate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegenerateRequest {
    /// Per-run model override; defaults to the session model.
    #[serde(default)]
    pub model: Option<ModelRef>,
    /// Per-run agent override; defaults to the session agent.
    #[serde(default)]
    pub agent_id: Option<String>,
}

/// Response returned when a run is accepted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartedRun {
    /// Run id.
    pub run_id: RunId,
    /// Session the run belongs to.
    pub session_id: SessionId,
    /// Initial run status (`pending`).
    pub status: RunStatus,
    /// SSE stream URL for this run.
    pub events_url: String,
}

/// Result of a cancellation request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CancelResult {
    /// Run id.
    pub run_id: RunId,
    /// `"cancelling"` for a live run, `"cancelled"` for a legacy inactive run.
    pub status: String,
    /// Always `true` on success.
    pub cancelled: bool,
}

/// Outcome of [`RunManager::drain`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrainReport {
    /// Runs that were active (queued, running or waiting for permission) when
    /// draining started and were asked to cancel.
    pub cancelled: usize,
    /// Runs still active when the timeout elapsed (their tasks are still
    /// running; the process is about to exit and startup recovery will mark
    /// them failed).
    pub remaining: usize,
    /// How long draining took, in milliseconds.
    pub waited_ms: u64,
    /// `true` when every active run finished within the timeout.
    pub completed: bool,
}

/// Manages IDE run lifecycle and concurrency.
#[derive(Clone)]
pub struct RunManager {
    inner: Arc<RunManagerInner>,
    /// Optional MCP adapter (Phase 6). When present, the run loop resolves
    /// `mcp.*` tool definitions and executes tool calls through the universal
    /// [`crate::tool::ToolExecutor`] with the registry attached; `None` keeps
    /// the static/plugin executor of the runtime.
    mcp: Arc<std::sync::RwLock<Option<Arc<routerai_mcp::McpRegistry>>>>,
}

impl Default for RunManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RunManager {
    /// Create a manager with [`DEFAULT_MAX_CONCURRENT_RUNS`].
    pub fn new() -> Self {
        Self::with_max_concurrent(DEFAULT_MAX_CONCURRENT_RUNS)
    }

    /// Create a manager with an explicit concurrency limit (clamped to at least 1).
    pub fn with_max_concurrent(max: usize) -> Self {
        Self {
            inner: Arc::new(RunManagerInner::new(max.max(1))),
            mcp: Arc::new(std::sync::RwLock::new(None)),
        }
    }

    /// Attach the configured MCP registry (Phase 6). Used by the runtime
    /// during hydration and by in-crate tests.
    #[doc(hidden)]
    pub fn attach_mcp(&self, mcp: Option<Arc<routerai_mcp::McpRegistry>>) {
        let mut slot = self
            .mcp
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = mcp;
    }

    /// Tool executor for one run: the runtime executor plus the MCP adapter
    /// when one is configured.
    fn tool_executor(&self, runtime: &RouterRuntime) -> crate::tool::ToolExecutor {
        let executor = runtime.tools().clone();
        match self
            .mcp
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            Some(mcp) => executor.with_mcp(mcp),
            None => executor,
        }
    }

    /// Effective concurrency limit.
    pub fn max_concurrent_runs(&self) -> usize {
        lock_concurrency(&self.inner.concurrency).max
    }

    /// Replace the concurrency limit (clamped to at least 1) and return it.
    ///
    /// Permits already acquired stay valid on the previous semaphore; new runs
    /// wait on the replacement.
    pub fn configure_concurrency(&self, max: usize) -> usize {
        let max = max.max(1);
        let mut state = lock_concurrency_write(&self.inner.concurrency);
        if state.max != max {
            state.max = max;
            state.semaphore = Arc::new(Semaphore::new(max));
        }
        max
    }

    /// Number of runs currently queued/running in this process.
    pub fn active_run_count(&self) -> usize {
        lock_active(&self.inner.active).by_run.len()
    }

    /// Number of sessions that currently have an active run in this process.
    pub fn active_session_count(&self) -> usize {
        lock_active(&self.inner.active).by_session.len()
    }

    /// `true` once [`Self::drain`] has been called: new runs are rejected.
    pub fn is_draining(&self) -> bool {
        self.inner.draining.load(Ordering::SeqCst)
    }

    /// Stop accepting new runs, cancel every active run and wait until they
    /// finish (their terminal state is persisted) or `timeout` elapses.
    ///
    /// Idempotent: a second call only waits for whatever is still active.
    pub async fn drain(&self, timeout: Duration) -> DrainReport {
        let started = Instant::now();
        self.inner.draining.store(true, Ordering::SeqCst);
        let cancelled = {
            let maps = lock_active(&self.inner.active);
            for active in maps.by_run.values() {
                active.cancel.cancel();
            }
            maps.by_run.len()
        };
        let wait = async {
            loop {
                // Register the waiter before checking the map so a completion
                // between the check and the wait cannot be missed.
                let notified = self.inner.idle.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if lock_active(&self.inner.active).by_run.is_empty() {
                    break;
                }
                notified.await;
            }
        };
        let _ = tokio::time::timeout(timeout, wait).await;
        let remaining = lock_active(&self.inner.active).by_run.len();
        let waited_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        DrainReport {
            cancelled,
            remaining,
            waited_ms,
            completed: remaining == 0,
        }
    }

    /// True when the run is executing or queued in this process.
    pub fn is_run_active(&self, run_id: &RunId) -> bool {
        lock_active(&self.inner.active)
            .by_run
            .contains_key(run_id.as_str())
    }

    /// Active run id for a session, if any.
    pub fn active_run_id_for_session(&self, session_id: &SessionId) -> Option<RunId> {
        lock_active(&self.inner.active)
            .by_session
            .get(session_id.as_str())
            .map(|id| RunId::from_string(id.clone()))
    }

    /// Start a new run for a session.
    pub async fn start_session_run(
        &self,
        runtime: &RouterRuntime,
        session_id: SessionId,
        request: SessionRunRequest,
    ) -> Result<StartedRun> {
        let _start = self.inner.start_lock.lock().await;
        if self.is_draining() {
            return Err(draining_error());
        }
        if runtime.kill_switch() {
            return Err(UnifiedError::forbidden("kill switch enabled"));
        }
        let mut session = runtime
            .store()
            .get_session(&session_id)
            .await?
            .ok_or_else(|| UnifiedError::not_found(format!("session {session_id}")))?;
        let model = effective_model(&session, request.model)?;
        let agent = resolve_agent(
            runtime,
            request.agent_id.clone().or(session.agent_id.clone()),
            &model,
        )
        .await?;
        if self.has_active_run(runtime, &session_id).await? {
            return Err(UnifiedError::conflict(format!(
                "session {session_id} already has an active run"
            )));
        }

        let user_message = match request.message {
            Some(message) => {
                if message.content.trim().is_empty() {
                    return Err(UnifiedError::invalid("message content must not be empty"));
                }
                let mut user = Message::new(
                    session_id.clone(),
                    MessageRole::User,
                    message.content,
                    MessageStatus::Done,
                );
                user.attachments = message.attachments;
                runtime.store().append_message(&mut user).await?;
                user
            }
            None => {
                let messages = runtime
                    .store()
                    .list_messages(&session_id, 0, i64::MAX as usize)
                    .await?;
                let last = messages
                    .into_iter()
                    .last()
                    .ok_or_else(|| UnifiedError::invalid("session has no user message to run"))?;
                if last.role != MessageRole::User {
                    return Err(UnifiedError::invalid("last message must be a user message"));
                }
                last
            }
        };

        let run_id = RunId::new();
        let mut assistant = Message::new(
            session_id.clone(),
            MessageRole::Assistant,
            "",
            MessageStatus::Pending,
        );
        assistant.run_id = Some(run_id.clone());
        assistant.model = Some(model.display());
        runtime.store().append_message(&mut assistant).await?;
        if let Some(latest) = runtime.store().get_session(&session_id).await? {
            session = latest;
        }
        self.launch(
            runtime,
            run_id,
            session,
            user_message,
            assistant,
            model,
            agent,
        )
        .await
    }

    /// Regenerate the assistant answer for the last user message.
    pub async fn start_regenerate(
        &self,
        runtime: &RouterRuntime,
        session_id: SessionId,
        request: RegenerateRequest,
    ) -> Result<StartedRun> {
        let _start = self.inner.start_lock.lock().await;
        if self.is_draining() {
            return Err(draining_error());
        }
        if runtime.kill_switch() {
            return Err(UnifiedError::forbidden("kill switch enabled"));
        }
        let mut session = runtime
            .store()
            .get_session(&session_id)
            .await?
            .ok_or_else(|| UnifiedError::not_found(format!("session {session_id}")))?;
        let model = effective_model(&session, request.model)?;
        let agent = resolve_agent(
            runtime,
            request.agent_id.clone().or(session.agent_id.clone()),
            &model,
        )
        .await?;
        if self.has_active_run(runtime, &session_id).await? {
            return Err(UnifiedError::conflict(format!(
                "session {session_id} already has an active run"
            )));
        }

        let messages = runtime
            .store()
            .list_messages(&session_id, 0, i64::MAX as usize)
            .await?;
        let user_index = messages
            .iter()
            .rposition(|message| message.role == MessageRole::User)
            .ok_or_else(|| UnifiedError::invalid("session has no user message to regenerate"))?;
        let user_message = messages[user_index].clone();
        let run_id = RunId::new();
        let existing = messages[user_index + 1..]
            .iter()
            .rposition(|message| message.role == MessageRole::Assistant);
        let assistant = match existing {
            Some(offset) => {
                let index = user_index + 1 + offset;
                let mut assistant = messages[index].clone();
                assistant.content.clear();
                assistant.status = MessageStatus::Pending;
                assistant.run_id = Some(run_id.clone());
                assistant.model = Some(model.display());
                assistant.tool_calls.clear();
                assistant.attachments.clear();
                runtime.store().save_message(&assistant).await?;
                assistant
            }
            None => {
                let mut assistant = Message::new(
                    session_id.clone(),
                    MessageRole::Assistant,
                    "",
                    MessageStatus::Pending,
                );
                assistant.run_id = Some(run_id.clone());
                assistant.model = Some(model.display());
                runtime.store().append_message(&mut assistant).await?;
                assistant
            }
        };
        if let Some(latest) = runtime.store().get_session(&session_id).await? {
            session = latest;
        }
        self.launch(
            runtime,
            run_id,
            session,
            user_message,
            assistant,
            model,
            agent,
        )
        .await
    }

    /// Cancel a live run, or a legacy pending/running run not owned by this process.
    pub async fn cancel_run(
        &self,
        runtime: &RouterRuntime,
        run_id: &RunId,
    ) -> Result<CancelResult> {
        let signal = lock_active(&self.inner.active)
            .by_run
            .get(run_id.as_str())
            .map(|active| active.cancel.clone());
        if let Some(signal) = signal {
            signal.cancel();
            return Ok(CancelResult {
                run_id: run_id.clone(),
                status: "cancelling".to_string(),
                cancelled: true,
            });
        }
        let run = runtime
            .store()
            .get_run(run_id)
            .await?
            .ok_or_else(|| UnifiedError::not_found(format!("run {run_id}")))?;
        match run.status {
            RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission => {
                runtime.cancel_run(run_id).await?;
                Ok(CancelResult {
                    run_id: run_id.clone(),
                    status: "cancelled".to_string(),
                    cancelled: true,
                })
            }
            _ => Err(UnifiedError::conflict(format!(
                "run {run_id} is already terminal"
            ))),
        }
    }

    /// Delete a terminal run and its persisted events.
    pub async fn delete_run(&self, runtime: &RouterRuntime, run_id: &RunId) -> Result<()> {
        if self.is_run_active(run_id) {
            return Err(UnifiedError::conflict(format!("run {run_id} is active")));
        }
        let run = runtime
            .store()
            .get_run(run_id)
            .await?
            .ok_or_else(|| UnifiedError::not_found(format!("run {run_id}")))?;
        if matches!(
            run.status,
            RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
        ) {
            return Err(UnifiedError::conflict(format!("run {run_id} is active")));
        }
        runtime.store().delete_run(run_id).await
    }

    async fn has_active_run(
        &self,
        runtime: &RouterRuntime,
        session_id: &SessionId,
    ) -> Result<bool> {
        if self.active_run_id_for_session(session_id).is_some() {
            return Ok(true);
        }
        let runs = runtime
            .store()
            .list_active_runs_for_session(session_id)
            .await?;
        Ok(runs.iter().any(|run| {
            matches!(
                run.status,
                RunStatus::Pending | RunStatus::Running | RunStatus::WaitingForPermission
            )
        }))
    }

    fn register(
        &self,
        run_id: &RunId,
        session_id: &SessionId,
        cancel: &CancelSignal,
    ) -> ActiveGuard {
        {
            let mut maps = lock_active(&self.inner.active);
            maps.by_run.insert(
                run_id.to_string(),
                ActiveRun {
                    cancel: cancel.clone(),
                },
            );
            maps.by_session
                .insert(session_id.to_string(), run_id.to_string());
        }
        ActiveGuard {
            inner: Arc::clone(&self.inner),
            run_id: run_id.clone(),
            session_id: session_id.clone(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch(
        &self,
        runtime: &RouterRuntime,
        run_id: RunId,
        session: Session,
        user_message: Message,
        assistant_message: Message,
        model: ModelRef,
        agent: Agent,
    ) -> Result<StartedRun> {
        let input = json!({
            "message": format_user_content(&user_message.content, &user_message.attachments),
            "session_id": session.id.to_string(),
            "project_id": session.project_id.as_ref().map(|id| id.to_string()),
            "user_message_id": user_message.id.to_string(),
            "assistant_message_id": assistant_message.id.to_string(),
            "attachments": user_message.attachments,
            "model": model.display(),
            "context_level": model.context_level.as_str(),
        });
        let mut run = AgentRun::new(agent.id.clone(), input, None);
        run.id = run_id.clone();
        run.status = RunStatus::Pending;
        runtime.store().save_run(&run).await?;

        let cancel = CancelSignal::new();
        let guard = self.register(&run_id, &session.id, &cancel);
        runtime.metrics().record_run_started();

        let started_payload = json!({
            "status": "pending",
            "model": {
                "provider": model.provider,
                "model": model.model,
                "context_level": model.context_level,
            },
            "agent_id": agent.id.to_string(),
        });
        if let Err(err) = runtime
            .emit_ide_event(
                "run.started",
                Some(session.id.clone()),
                Some(run_id.clone()),
                started_payload,
            )
            .await
        {
            let mut failed = run;
            failed.fail(err.to_string());
            let _ = runtime.store().save_run(&failed).await;
            drop(guard);
            return Err(err);
        }

        let session_id = session.id.clone();
        let task_run_id = run_id.clone();
        let inner = Arc::clone(&self.inner);
        let runtime_task = runtime.clone();
        let tools = self.tool_executor(runtime);
        tokio::spawn(async move {
            run_background(
                runtime_task,
                inner,
                tools,
                guard,
                task_run_id,
                run,
                session,
                user_message,
                assistant_message,
                model,
                agent,
                cancel,
            )
            .await;
        });

        let events_url = format!("/api/v1/runs/{run_id}/events");
        Ok(StartedRun {
            run_id,
            session_id,
            status: RunStatus::Pending,
            events_url,
        })
    }
}

enum QueueOutcome {
    Permit(OwnedSemaphorePermit),
    Cancelled,
    TimedOut,
    Closed,
}

#[allow(clippy::too_many_arguments)]
async fn run_background(
    runtime: RouterRuntime,
    manager: Arc<RunManagerInner>,
    tools: crate::tool::ToolExecutor,
    guard: ActiveGuard,
    run_id: RunId,
    run: AgentRun,
    session: Session,
    user_message: Message,
    assistant_message: Message,
    model: ModelRef,
    agent: Agent,
    cancel: CancelSignal,
) {
    let span = tracing::info_span!(
        "ide.run",
        session_id = %session.id,
        run_id = %run_id,
        model = %model.display(),
    );
    let started = Instant::now();
    // Instrument the inner future so the span is entered at every poll and
    // leaves the thread when this task yields to another one.
    let metrics = Arc::clone(runtime.metrics());
    let (outcome, elapsed) = {
        let future = run_background_inner(
            runtime,
            manager,
            tools,
            guard,
            run_id,
            run,
            session,
            user_message,
            assistant_message,
            model,
            agent,
            cancel,
            started,
        );
        let instrumented = tracing::Instrument::instrument(future, span);
        instrumented.await
    };
    metrics.record_run_finished(outcome);
    tracing::info!(
        outcome = ?outcome,
        duration_ms = elapsed.as_millis() as u64,
        "ide run finished"
    );
}

#[allow(clippy::too_many_arguments)]
async fn run_background_inner(
    runtime: RouterRuntime,
    manager: Arc<RunManagerInner>,
    tools: crate::tool::ToolExecutor,
    guard: ActiveGuard,
    run_id: RunId,
    mut run: AgentRun,
    mut session: Session,
    user_message: Message,
    mut assistant_message: Message,
    model: ModelRef,
    agent: Agent,
    cancel: CancelSignal,
    started: Instant,
) -> (RunOutcome, Duration) {
    let deadline = Instant::now() + Duration::from_secs(agent.limits.max_runtime_seconds.max(1));
    let mut plan = vec![
        PlanStep::new("context", "Gather context", "pending"),
        PlanStep::new("generate", "Generate answer", "pending"),
    ];
    let mut tool_records: Vec<Value> = Vec::new();
    let mut accumulated_content = String::new();

    let semaphore = manager.semaphore();
    let queue = tokio::select! {
        biased;
        _ = cancel.cancelled() => QueueOutcome::Cancelled,
        _ = tokio::time::sleep_until(deadline) => QueueOutcome::TimedOut,
        permit = semaphore.acquire_owned() => match permit {
            Ok(permit) => QueueOutcome::Permit(permit),
            Err(_) => QueueOutcome::Closed,
        },
    };

    let (finish, _permit) = match queue {
        QueueOutcome::Permit(permit) => (
            run_agent_loop(
                &runtime,
                &tools,
                &run_id,
                &mut run,
                &mut session,
                &user_message,
                &mut assistant_message,
                &model,
                &agent,
                &cancel,
                deadline,
                &mut accumulated_content,
                &mut tool_records,
                &mut plan,
            )
            .await,
            Some(permit),
        ),
        QueueOutcome::Cancelled => (Finish::Cancelled, None),
        QueueOutcome::TimedOut => (
            Finish::Failed {
                error: UnifiedError::timeout("operation timed out"),
                timed_out: true,
            },
            None,
        ),
        QueueOutcome::Closed => (
            Finish::Failed {
                error: UnifiedError::internal("run queue closed"),
                timed_out: false,
            },
            None,
        ),
    };

    let outcome = match &finish {
        Finish::Completed { .. } => RunOutcome::Completed,
        Finish::Cancelled => RunOutcome::Cancelled,
        Finish::Failed {
            timed_out: true, ..
        } => RunOutcome::TimedOut,
        Finish::Failed {
            timed_out: false, ..
        } => RunOutcome::Failed,
    };
    finalize(
        &runtime,
        guard,
        run,
        assistant_message,
        session,
        accumulated_content,
        tool_records,
        plan,
        &model,
        finish,
    )
    .await;
    (outcome, started.elapsed())
}

#[allow(clippy::too_many_arguments)]
async fn run_agent_loop(
    runtime: &RouterRuntime,
    tools: &crate::tool::ToolExecutor,
    run_id: &RunId,
    run: &mut AgentRun,
    session: &mut Session,
    user_message: &Message,
    assistant_message: &mut Message,
    model: &ModelRef,
    agent: &Agent,
    cancel: &CancelSignal,
    deadline: Instant,
    accumulated_content: &mut String,
    tool_records: &mut Vec<Value>,
    plan: &mut Vec<PlanStep>,
) -> Finish {
    if let Ok(Some(latest)) = runtime.store().get_session(&session.id).await {
        *session = latest;
    }
    run.status = RunStatus::Running;
    if let Err(err) = runtime.store().save_run(run).await {
        return Finish::Failed {
            error: UnifiedError::internal(err.to_string()),
            timed_out: false,
        };
    }
    session.status = SessionStatus::Running;
    session.touch();
    if let Err(err) = runtime.store().save_session(session).await {
        tracing::warn!(error = %err, "failed to persist running session");
    }
    assistant_message.status = MessageStatus::Streaming;
    if let Err(err) = runtime.store().save_message(assistant_message).await {
        tracing::warn!(error = %err, "failed to persist streaming assistant message");
    }
    let _ = runtime
        .emit_ide_event(
            "message.started",
            Some(session.id.clone()),
            Some(run_id.clone()),
            json!({ "message_id": assistant_message.id, "role": "assistant" }),
        )
        .await;
    set_plan_status(plan, 0, "running");
    emit_plan(runtime, &session.id, run_id, plan).await;

    let history = match runtime
        .store()
        .list_messages(&session.id, 0, i64::MAX as usize)
        .await
    {
        Ok(messages) => messages,
        Err(err) => {
            return Finish::Failed {
                error: UnifiedError::internal(err.to_string()),
                timed_out: false,
            };
        }
    };

    let Some(ai) = runtime.ai() else {
        return Finish::Failed {
            error: UnifiedError::model_failed("no AiClient configured"),
            timed_out: false,
        };
    };

    let (activation, notes) = match runtime.plan_skill(agent, &run.input).await {
        Ok(value) => value,
        Err(err) => {
            return Finish::Failed {
                error: err,
                timed_out: false,
            };
        }
    };
    for note in notes {
        run.push_step(RunStepKind::Observe, note);
    }

    let mut effective_agent = agent.clone();
    let mut system_prompt = agent.instructions.clone();
    if let Some(activation) = activation {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(&activation.prompt);
        effective_agent.tools = activation.tools.clone();
        run.push_step(
            RunStepKind::Observe,
            format!(
                "skill `{}` activated (chain: {}; tools: {})",
                activation.skill_id,
                activation.chain.join(" -> "),
                if effective_agent.tools.is_empty() {
                    "none".to_string()
                } else {
                    effective_agent.tools.join(", ")
                }
            ),
        );
    }
    let agent = &effective_agent;

    let (toolset, withheld) = AgentToolset::resolve(tools, agent).await;
    for (tool_id, reason) in withheld {
        run.push_step(
            RunStepKind::Observe,
            format!("tool {tool_id} withheld: {reason}"),
        );
    }

    let budget = ContextBudget::resolve(
        Some(ai),
        &model.provider,
        &model.model,
        agent.model.max_tokens,
        model.context_level,
    )
    .await;
    let mut context_messages = build_context(&system_prompt, &history, user_message, &budget);

    set_plan_status(plan, 0, "done");
    set_plan_status(plan, 1, "running");
    emit_plan(runtime, &session.id, run_id, plan).await;

    let budget_scope = format!("agent:{}", agent.lineage_id);
    let max_steps = agent.limits.max_steps.max(1);
    let mut tool_calls_total = 0usize;

    for turn in 1..=max_steps {
        if cancel.is_cancelled() {
            return Finish::Cancelled;
        }
        if Instant::now() >= deadline {
            return Finish::Failed {
                error: UnifiedError::timeout("operation timed out"),
                timed_out: true,
            };
        }
        let remaining = match agent.budget.max_run_cost {
            Some(max) if run.cost >= max => {
                return Finish::Failed {
                    error: UnifiedError::budget_exceeded(format!(
                        "run cost {} reached max_run_cost {max}",
                        run.cost
                    )),
                    timed_out: false,
                };
            }
            Some(max) => Some(max - run.cost),
            None => None,
        };

        let TurnResult {
            text,
            calls,
            outcome,
        } = run_model_turn(
            runtime,
            ai,
            agent,
            model,
            &context_messages,
            &toolset,
            &budget_scope,
            remaining,
            cancel,
            deadline,
            &session.id,
            run_id,
            &assistant_message.id,
            accumulated_content,
            run,
            turn,
        )
        .await;

        match outcome {
            TurnOutcome::Ok => {}
            TurnOutcome::Cancelled => return Finish::Cancelled,
            TurnOutcome::TimedOut => {
                return Finish::Failed {
                    error: UnifiedError::timeout("operation timed out"),
                    timed_out: true,
                };
            }
            TurnOutcome::Failed(error) => {
                return Finish::Failed {
                    error,
                    timed_out: false,
                };
            }
        }

        if let Some(max) = agent.budget.max_run_cost {
            if run.cost > max {
                return Finish::Failed {
                    error: UnifiedError::budget_exceeded(format!(
                        "actual cost {} exceeded max_run_cost {max} beyond the pre-flight estimate",
                        run.cost
                    )),
                    timed_out: false,
                };
            }
        }

        if calls.is_empty() {
            return Finish::Completed {
                output: json!({
                    "text": accumulated_content.clone(),
                    "model": model.model,
                    "provider": model.provider,
                    "turns": turn,
                    "tool_calls": tool_calls_total,
                }),
            };
        }

        context_messages.push(AiMessage::assistant_tool_calls(text, calls.clone()));

        for (index, call) in calls.iter().enumerate() {
            if cancel.is_cancelled() {
                return Finish::Cancelled;
            }
            if Instant::now() >= deadline {
                return Finish::Failed {
                    error: UnifiedError::timeout("operation timed out"),
                    timed_out: true,
                };
            }
            let tool_id = toolset.tool_id(call.name()).map(str::to_string);
            let display_name = tool_id.clone().unwrap_or_else(|| call.name().to_string());
            let definition = match tool_id.as_deref() {
                Some(id) => tools.definition(id).await,
                None => None,
            };
            let permission = match definition.as_ref() {
                Some(definition) => primary_permission(definition),
                None => "none".to_string(),
            };
            let primary = match definition.as_ref() {
                Some(definition) => primary_permission_kind(&definition.permissions),
                None => None,
            };
            let (input_value, argument_error) = match call.arguments_json() {
                Ok(value) if value.is_object() => (Some(value), None),
                Ok(_) => (None, Some("arguments must be a JSON object".to_string())),
                Err(err) => (None, Some(format!("arguments are not valid JSON: {err}"))),
            };
            let input_display = input_value.clone().unwrap_or(Value::Null);

            let _ = runtime
                .emit_ide_event(
                    "tool_call.started",
                    Some(session.id.clone()),
                    Some(run_id.clone()),
                    json!({
                        "message_id": assistant_message.id,
                        "tool_call_id": call.id,
                        "name": display_name,
                        "input": input_display,
                        "permission": permission,
                    }),
                )
                .await;
            let _ = runtime
                .emit_ide_event(
                    "tool_call.updated",
                    Some(session.id.clone()),
                    Some(run_id.clone()),
                    json!({ "tool_call_id": call.id, "status": "running" }),
                )
                .await;

            let record_index = tool_records.len();
            tool_records.push(json!({
                "id": call.id,
                "tool_call_id": call.id,
                "name": display_name,
                "input": input_display,
                "status": "running",
            }));

            let step_index = plan.len();
            plan.push(PlanStep::new(
                format!("tool-{turn}-{index}"),
                format!("Run {display_name}"),
                "running",
            ));
            emit_plan(runtime, &session.id, run_id, plan).await;

            run.push_step(RunStepKind::Tool, format!("tool {display_name}"));
            let tool_step = run.steps.len().saturating_sub(1);
            let started = Instant::now();
            let mut aborted: Option<Finish> = None;
            let tool_span = tracing::info_span!(
                "ide.tool",
                session_id = %session.id,
                run_id = %run_id,
                tool_id = %display_name,
                tool_call_id = %call.id,
            );
            let outcome: std::result::Result<Value, UnifiedError> = async {
                let _tool_entered = tool_span.enter();
                if index >= MAX_TOOL_CALLS_PER_TURN {
                    Err(UnifiedError::invalid(format!(
                        "too many tool calls in one turn (max {MAX_TOOL_CALLS_PER_TURN})"
                    )))
                } else if tool_id.is_none() {
                    Err(UnifiedError::not_found(format!(
                        "unknown tool '{}' — use one of the provided tools",
                        call.name()
                    )))
                } else if let Some(message) = argument_error {
                    Err(UnifiedError::invalid(message))
                } else {
                    let input = input_value.unwrap_or(Value::Null);
                    let id = tool_id.as_deref().unwrap_or_default();
                    let workspace = tool_workspace(runtime, session).await;
                    let call_ctx = ToolCallContext {
                        workspace: workspace.clone(),
                        session_id: Some(session.id.to_string()),
                        run_id: Some(run_id.to_string()),
                        cancel: cancel.clone(),
                        progress: ProgressReporter::none(),
                    };
                    // Phase 4: operator approval gate for gated permissions.
                    // Static policy and existing grants are checked first; only
                    // when neither covers the call do we park the run in
                    // `WaitingForPermission` and ask the operator.
                    let gate = match primary {
                        Some(permission) if is_gated_permission(permission) => {
                            let workspace_str = workspace.as_ref().map(|p| p.to_string_lossy().to_string());
                            let resource =
                                resource_for_call(id, &input, workspace_str.as_deref());
                            match runtime
                                .permission_manager()
                                .find_grant(
                                    permission,
                                    id,
                                    &resource,
                                    Some(session.id.as_str()),
                                    session.project_id.as_ref().map(|p| p.as_str()),
                                )
                                .await
                            {
                                Ok(Some(grant)) => {
                                    run.push_step(
                                        RunStepKind::Observe,
                                        format!(
                                            "tool {display_name} covered by grant {} ({})",
                                            grant.id,
                                            grant.mode.as_str()
                                        ),
                                    );
                                    Ok(true)
                                }
                                Ok(None) => {
                                    let request = runtime
                                        .permission_manager()
                                        .build_request(
                                            &session.id,
                                            run_id,
                                            session.project_id.as_ref().map(|p| p.as_str()),
                                            &call.id,
                                            id,
                                            permission,
                                            resource.clone(),
                                            summarize_arguments(&input),
                                            risk_for(permission, &resource),
                                        );
                                    match runtime.permission_manager().begin(request.clone()).await {
                                        Ok(rx) => {
                                            park_for_permission(
                                                runtime,
                                                run,
                                                session,
                                                &request.id,
                                                true,
                                            )
                                            .await;
                                            let outcome = runtime
                                                .permission_manager()
                                                .wait(&request, rx, cancel)
                                                .await;
                                            park_for_permission(
                                                runtime,
                                                run,
                                                session,
                                                &request.id,
                                                false,
                                            )
                                            .await;
                                            match outcome {
                                                PermissionOutcome::Approved { mode, .. } => {
                                                    run.push_step(
                                                        RunStepKind::Observe,
                                                        format!(
                                                            "tool {display_name} approved by operator ({})",
                                                            mode.as_str()
                                                        ),
                                                    );
                                                    Ok(true)
                                                }
                                                PermissionOutcome::Cancelled => {
                                                    aborted = Some(Finish::Cancelled);
                                                    Err(UnifiedError::cancelled())
                                                }
                                                other => Err(UnifiedError::permission_denied(format!(
                                                    "{id}: {}",
                                                    other.denial_reason()
                                                ))),
                                            }
                                        }
                                        Err(err) => Err(UnifiedError::internal(format!(
                                            "failed to record permission request: {err}"
                                        ))),
                                    }
                                }
                                Err(err) => Err(UnifiedError::internal(format!(
                                    "failed to load permission grants: {err}"
                                ))),
                            }
                        }
                        _ => Ok(true),
                    };
                    match gate {
                        Ok(true) => {
                            tokio::select! {
                                biased;
                                _ = cancel.cancelled() => {
                                    aborted = Some(Finish::Cancelled);
                                    Err(UnifiedError::cancelled())
                                }
                                _ = tokio::time::sleep_until(deadline) => {
                                    aborted = Some(Finish::Failed {
                                        error: UnifiedError::timeout("operation timed out"),
                                        timed_out: true,
                                    });
                                    Err(UnifiedError::timeout("operation timed out"))
                                }
                                result = tools.execute_for_agent_with_context(id, input, agent, &call_ctx) => result,
                            }
                        }
                        Ok(false) => Err(UnifiedError::permission_denied(format!("{id}: denied"))),
                        Err(err) => Err(err),
                    }
                }
            }
            .await;
            if index < MAX_TOOL_CALLS_PER_TURN {
                tool_calls_total += 1;
            }
            let duration_ms = started.elapsed().as_millis() as u64;
            runtime
                .metrics()
                .record_tool(&display_name, started.elapsed(), outcome.is_err());
            tracing::info!(
                tool_id = %display_name,
                duration_ms,
                is_error = outcome.is_err(),
                "ide tool call finished"
            );
            let (tool_result, status, error_text) = match outcome {
                Ok(output) => (
                    ToolResult::success(
                        call.id.clone(),
                        truncate_tool_output(&output.to_string(), MAX_TOOL_OUTPUT_CHARS),
                    ),
                    "success",
                    None,
                ),
                Err(err) => (
                    ToolResult::error(call.id.clone(), tool_error_payload(&err.to_string())),
                    "error",
                    Some(err.to_string()),
                ),
            };

            if let Some(step) = run.steps.get_mut(tool_step) {
                step.detail = Some(json!({
                    "tool": display_name,
                    "call_id": call.id,
                    "input": input_display,
                    "duration_ms": duration_ms,
                    "is_error": tool_result.is_error,
                }));
            }
            if tool_result.is_error {
                run.push_step(
                    RunStepKind::Error,
                    format!(
                        "tool {display_name} failed: {}",
                        error_text.as_deref().unwrap_or("")
                    ),
                );
            } else {
                run.push_step(RunStepKind::Observe, format!("tool {display_name} ok"));
            }

            let mut record = json!({
                "id": call.id,
                "tool_call_id": call.id,
                "name": display_name,
                "input": input_display,
                "status": status,
                "durationMs": duration_ms,
            });
            if let Some(object) = record.as_object_mut() {
                match error_text.as_deref() {
                    Some(error) => {
                        object.insert("error".to_string(), Value::String(error.to_string()));
                    }
                    None => {
                        object.insert(
                            "output".to_string(),
                            Value::String(tool_result.content.clone()),
                        );
                    }
                }
            }
            if let Some(slot) = tool_records.get_mut(record_index) {
                *slot = record;
            }

            if let Some(step) = plan.get_mut(step_index) {
                step.status = if tool_result.is_error {
                    "failed".to_string()
                } else {
                    "done".to_string()
                };
            }
            emit_plan(runtime, &session.id, run_id, plan).await;

            let payload = match error_text.as_deref() {
                Some(error) => json!({
                    "tool_call_id": call.id,
                    "status": status,
                    "error": error,
                    "durationMs": duration_ms,
                }),
                None => json!({
                    "tool_call_id": call.id,
                    "status": status,
                    "output": tool_result.content.clone(),
                    "durationMs": duration_ms,
                }),
            };
            let _ = runtime
                .emit_ide_event(
                    "tool_call.completed",
                    Some(session.id.clone()),
                    Some(run_id.clone()),
                    payload,
                )
                .await;

            context_messages.push(AiMessage::tool_result(tool_result));

            if let Some(finish) = aborted {
                return finish;
            }
        }
    }

    Finish::Failed {
        error: UnifiedError::policy_violation(format!(
            "agent did not produce a final answer within max_steps ({max_steps})"
        )),
        timed_out: false,
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_model_turn(
    runtime: &RouterRuntime,
    ai: &AiClient,
    agent: &Agent,
    model: &ModelRef,
    context_messages: &[AiMessage],
    toolset: &AgentToolset,
    budget_scope: &str,
    remaining: Option<Decimal>,
    cancel: &CancelSignal,
    deadline: Instant,
    session_id: &SessionId,
    run_id: &RunId,
    message_id: &MessageId,
    accumulated_content: &mut String,
    run: &mut AgentRun,
    turn: u32,
) -> TurnResult {
    run.push_step(
        RunStepKind::Llm,
        format!("llm {} / {} (turn {turn})", model.provider, model.model),
    );

    let request_id = RequestId::new();
    let spec = TurnSpec {
        ai,
        agent,
        model,
        context_messages,
        toolset,
        budget_scope,
        remaining,
        cancel,
        deadline,
    };
    let stream_supported = supports_streaming(ai, &model.provider, &model.model).await;
    let raw = if stream_supported {
        let first = streaming_turn(
            runtime,
            &spec,
            request_id,
            session_id,
            run_id,
            message_id,
            accumulated_content,
        )
        .await;
        if matches!(
            first.error.as_ref(),
            Some(AiError::UnsupportedCapability {
                capability: Capability::Streaming,
                ..
            })
        ) {
            non_streaming_turn(
                runtime,
                &spec,
                request_id,
                session_id,
                run_id,
                message_id,
                accumulated_content,
            )
            .await
        } else {
            first
        }
    } else {
        non_streaming_turn(
            runtime,
            &spec,
            request_id,
            session_id,
            run_id,
            message_id,
            accumulated_content,
        )
        .await
    };

    let charged = settle_charge(ai, &request_id).await;
    let accounting = ai.request_usage(&request_id);
    run.add_model_usage(RunUsage::from(&raw.usage), RunCost { amount: charged });

    if let Some(step) = run.steps.last_mut() {
        let estimated = accounting
            .as_ref()
            .and_then(|a| a.accounting.estimated_cost);
        step.cost = Some(charged);
        step.detail = Some(json!({
            "model": format!("{}/{}", model.provider, model.model),
            "turn": turn,
            "tool_calls": raw.calls.iter().map(|call| call.name()).collect::<Vec<_>>(),
            "request_id": request_id.to_string(),
            "key_id": accounting.as_ref().and_then(|a| a.api_key.as_ref()).map(|key| key.to_string()),
            "prompt_tokens": raw.usage_reported.then_some(raw.usage.prompt_tokens),
            "completion_tokens": raw.usage_reported.then_some(raw.usage.completion_tokens),
            "total_tokens": raw.usage_reported.then_some(raw.usage.total_tokens),
            "cached_tokens": raw.usage_reported.then(|| raw.usage.cached_tokens.unwrap_or(0)),
            "cache_creation_tokens": raw.usage_reported.then(|| raw.usage.cache_creation_tokens.unwrap_or(0)),
            "reasoning_tokens": raw.usage_reported.then(|| raw.usage.reasoning_tokens.unwrap_or(0)),
            "budget_decision": if estimated.is_some() && remaining.is_some() {
                "admitted"
            } else {
                "not_limited_by_run"
            },
            "remaining_run_budget": remaining,
            "estimated_cost": estimated,
            "actual_cost": accounting.as_ref().and_then(|a| a.cost.as_ref().map(|cost| cost.amount)),
            "charged_cost": charged,
            "cost_status": accounting.as_ref().map(|a| a.accounting.status),
        }));
    }

    let success = raw.error.is_none() && !raw.cancelled && !raw.timed_out;
    let event_type = if success {
        "ai.request.completed"
    } else {
        "ai.request.failed"
    };
    let payload = if success {
        json!({
            "provider": model.provider,
            "model": model.model,
            "run_id": run_id.to_string(),
            "agent_id": agent.id.to_string(),
            "prompt_tokens": raw.usage_reported.then_some(raw.usage.prompt_tokens),
            "completion_tokens": raw.usage_reported.then_some(raw.usage.completion_tokens),
            "total_tokens": raw.usage_reported.then_some(raw.usage.total_tokens),
            "cost": charged.to_string(),
            "cost_status": accounting.as_ref().map(|a| a.accounting.status),
        })
    } else {
        json!({
            "provider": model.provider,
            "model": model.model,
            "run_id": run_id.to_string(),
            "agent_id": agent.id.to_string(),
            "error": raw.error.as_ref().map(|err| err.to_string()).unwrap_or_else(|| "cancelled".to_string()),
            "budget_reason": raw.error.as_ref().and_then(|err| err.budget_reason()),
        })
    };
    let _ = runtime
        .emit_bus_only(Event::new(event_type, "universal-ai", payload))
        .await;

    let outcome = if raw.cancelled {
        TurnOutcome::Cancelled
    } else if raw.timed_out || matches!(raw.error.as_ref(), Some(AiError::Timeout)) {
        TurnOutcome::TimedOut
    } else if let Some(err) = raw.error.as_ref() {
        if matches!(err, AiError::Cancelled) {
            if cancel.is_cancelled() {
                TurnOutcome::Cancelled
            } else {
                TurnOutcome::TimedOut
            }
        } else if err.budget_reason().is_some() {
            TurnOutcome::Failed(UnifiedError::budget_exceeded(err.to_string()))
        } else {
            TurnOutcome::Failed(UnifiedError::model_failed(err.to_string()))
        }
    } else if Instant::now() >= deadline {
        TurnOutcome::TimedOut
    } else if cancel.is_cancelled() {
        TurnOutcome::Cancelled
    } else {
        TurnOutcome::Ok
    };

    TurnResult {
        text: raw.text,
        calls: raw.calls,
        outcome,
    }
}

struct TurnSpec<'a> {
    ai: &'a AiClient,
    agent: &'a Agent,
    model: &'a ModelRef,
    context_messages: &'a [AiMessage],
    toolset: &'a AgentToolset,
    budget_scope: &'a str,
    remaining: Option<Decimal>,
    cancel: &'a CancelSignal,
    deadline: Instant,
}

impl TurnSpec<'_> {
    fn builder(&self, request_id: RequestId) -> ChatBuilder<'_> {
        let mut builder = self
            .ai
            .chat()
            .request_id(request_id)
            .require_cost_bound()
            .provider(self.model.provider.clone())
            .model(self.model.model.clone())
            .messages(self.context_messages.iter().cloned())
            .tools(self.toolset.tools().iter().cloned())
            .budget_scope(
                self.budget_scope.to_string(),
                self.agent.budget.max_daily_cost,
            );
        if let Some(remaining) = self.remaining {
            builder = builder.max_cost(remaining);
        }
        if let Some(temperature) = self.agent.model.temperature {
            builder = builder.temperature(temperature);
        }
        if let Some(max_tokens) = self.agent.model.max_tokens {
            builder = builder.max_tokens(max_tokens);
        }
        builder.cancel_on(combined_cancel(self.cancel, self.deadline))
    }
}

#[derive(Default)]
struct RawTurn {
    text: String,
    calls: Vec<ToolCall>,
    usage: Usage,
    usage_reported: bool,
    cancelled: bool,
    timed_out: bool,
    error: Option<AiError>,
}

struct TurnResult {
    text: String,
    calls: Vec<ToolCall>,
    outcome: TurnOutcome,
}

enum TurnOutcome {
    Ok,
    Cancelled,
    TimedOut,
    Failed(UnifiedError),
}

#[allow(clippy::too_many_arguments)]
async fn streaming_turn(
    runtime: &RouterRuntime,
    spec: &TurnSpec<'_>,
    request_id: RequestId,
    session_id: &SessionId,
    run_id: &RunId,
    message_id: &MessageId,
    accumulated_content: &mut String,
) -> RawTurn {
    let mut raw = RawTurn::default();
    match spec.builder(request_id).stream().await {
        Ok(mut stream) => {
            loop {
                tokio::select! {
                    biased;
                    _ = spec.cancel.cancelled() => {
                        raw.cancelled = true;
                        break;
                    }
                    _ = tokio::time::sleep_until(spec.deadline) => {
                        raw.timed_out = true;
                        break;
                    }
                    item = stream.next() => match item {
                        Some(Ok(StreamEvent::TextDelta { text })) => {
                            if !text.is_empty() {
                                raw.text.push_str(&text);
                                accumulated_content.push_str(&text);
                                let _ = runtime
                                    .emit_ide_event(
                                        "message.delta",
                                        Some(session_id.clone()),
                                        Some(run_id.clone()),
                                        json!({ "message_id": message_id, "delta": text }),
                                    )
                                    .await;
                            }
                        }
                        Some(Ok(StreamEvent::ToolCall { call })) => raw.calls.push(call),
                        Some(Ok(StreamEvent::Usage { usage })) => {
                            raw.usage.merge_max(&usage);
                            raw.usage_reported = true;
                        }
                        Some(Ok(StreamEvent::Done)) => {}
                        Some(Err(err)) => {
                            raw.error = Some(err);
                            break;
                        }
                        None => break,
                    },
                }
            }
            drop(stream);
        }
        Err(err) => raw.error = Some(err),
    }
    raw
}

#[allow(clippy::too_many_arguments)]
async fn non_streaming_turn(
    runtime: &RouterRuntime,
    spec: &TurnSpec<'_>,
    request_id: RequestId,
    session_id: &SessionId,
    run_id: &RunId,
    message_id: &MessageId,
    accumulated_content: &mut String,
) -> RawTurn {
    let mut raw = RawTurn::default();
    match spec.builder(request_id).send().await {
        Ok(response) => {
            let text = response.text();
            if !text.is_empty() {
                raw.text = text.clone();
                accumulated_content.push_str(&text);
                let _ = runtime
                    .emit_ide_event(
                        "message.delta",
                        Some(session_id.clone()),
                        Some(run_id.clone()),
                        json!({ "message_id": message_id, "delta": text }),
                    )
                    .await;
            }
            raw.calls = response.tool_calls().to_vec();
            if let Some(usage) = response.usage() {
                raw.usage = usage.clone();
                raw.usage_reported = true;
            }
        }
        Err(err) => raw.error = Some(err),
    }
    raw
}

async fn supports_streaming(ai: &AiClient, provider: &str, model: &str) -> bool {
    let provider_supports = ai
        .provider_summaries()
        .iter()
        .any(|summary| summary.id.as_str() == provider && summary.capabilities.streaming);
    if !provider_supports {
        return false;
    }
    match ai.models().get(model).await {
        Ok(Some(info)) if info.provider.as_str() == provider => info.capabilities.streaming,
        _ => true,
    }
}

fn combined_cancel(
    cancel: &CancelSignal,
    deadline: Instant,
) -> impl std::future::Future<Output = ()> + Send + 'static {
    let cancel = cancel.clone();
    async move {
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = tokio::time::sleep_until(deadline) => {}
        }
    }
}

async fn settle_charge(ai: &AiClient, request_id: &RequestId) -> Decimal {
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        let rows = ai
            .load_logical_request_attempts(request_id)
            .await
            .unwrap_or_default();
        if !rows.is_empty()
            && !rows
                .iter()
                .any(|row| row.accounting.status == CostStatus::Pending)
        {
            return rows.iter().map(RequestUsage::budget_charge).sum();
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    logical_charge(ai, request_id).await
}

/// Permissions that require an operator approval gate when not covered by a
/// persisted grant, in descending priority order.
/// Prefix of tool ids registered from external MCP servers. These are added
/// to the default IDE agent's tool list (each call still requires the agent's
/// `Network` permission and passes through the approval gate).
const MCP_TOOL_PREFIX: &str = routerai_mcp::MCP_TOOL_PREFIX;

const GATED_PERMISSIONS: [Permission; 5] = [
    Permission::Shell,
    Permission::GitWrite,
    Permission::FsWrite,
    Permission::Network,
    Permission::FsRead,
];

fn is_gated_permission(permission: Permission) -> bool {
    GATED_PERMISSIONS.contains(&permission)
}

/// Highest-priority gated permission declared by a tool, if any.
fn primary_permission_kind(permissions: &Permissions) -> Option<Permission> {
    GATED_PERMISSIONS
        .iter()
        .copied()
        .find(|permission| permissions.allows(*permission))
}

/// Resolve the workspace root for a session's tool calls: the project root when
/// the session belongs to a project, otherwise the runtime's default root.
async fn tool_workspace(runtime: &RouterRuntime, session: &Session) -> Option<PathBuf> {
    if let Some(project_id) = session.project_id.as_ref() {
        if let Ok(Some(project)) = runtime.store().get_project(project_id).await {
            if !project.root_path.trim().is_empty() {
                return Some(PathBuf::from(project.root_path));
            }
        }
    }
    runtime.workspace_root().cloned()
}

/// Compact, single-line summary of tool arguments for the approval inbox.
fn summarize_arguments(input: &Value) -> String {
    let raw = match input {
        Value::Object(map) if map.is_empty() => "{}".to_string(),
        other => other.to_string(),
    };
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Switch the persisted run/session state while an approval request is pending
/// (`waiting = true`) or once the decision arrived (`waiting = false`).
async fn park_for_permission(
    runtime: &RouterRuntime,
    run: &mut AgentRun,
    session: &mut Session,
    request_id: &str,
    waiting: bool,
) {
    if waiting {
        run.wait_for_permission();
        if let Err(err) = runtime.store().save_run(run).await {
            tracing::warn!(error = %err, "failed to persist waiting run");
        }
        session.status = SessionStatus::WaitingPermission;
        session.touch();
        if let Err(err) = runtime.store().save_session(session).await {
            tracing::warn!(error = %err, "failed to persist waiting session");
        }
        let _ = runtime
            .emit_ide_event(
                "session.updated",
                Some(session.id.clone()),
                Some(run.id.clone()),
                json!({
                    "status": "waiting_permission",
                    "request_id": request_id,
                    "run_id": run.id.to_string(),
                }),
            )
            .await;
    } else {
        run.status = RunStatus::Running;
        if let Err(err) = runtime.store().save_run(run).await {
            tracing::warn!(error = %err, "failed to persist running run");
        }
        session.status = SessionStatus::Running;
        session.touch();
        if let Err(err) = runtime.store().save_session(session).await {
            tracing::warn!(error = %err, "failed to persist running session");
        }
        let _ = runtime
            .emit_ide_event(
                "session.updated",
                Some(session.id.clone()),
                Some(run.id.clone()),
                json!({ "status": "running", "run_id": run.id.to_string() }),
            )
            .await;
    }
}

fn primary_permission(definition: &ToolDefinition) -> String {
    let mut names: Vec<String> = definition
        .permissions
        .allow
        .iter()
        .map(|permission| {
            serde_json::to_value(permission)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_else(|| format!("{permission:?}").to_lowercase())
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .next()
        .unwrap_or_else(|| "none".to_string())
}

#[derive(Debug, Clone, Serialize)]
struct PlanStep {
    id: String,
    title: String,
    status: String,
}

impl PlanStep {
    fn new(id: impl Into<String>, title: impl Into<String>, status: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            status: status.into(),
        }
    }
}

enum Finish {
    Completed {
        output: Value,
    },
    Cancelled,
    Failed {
        error: UnifiedError,
        timed_out: bool,
    },
}

async fn emit_plan(
    runtime: &RouterRuntime,
    session_id: &SessionId,
    run_id: &RunId,
    steps: &[PlanStep],
) {
    let _ = runtime
        .emit_ide_event(
            "plan.updated",
            Some(session_id.clone()),
            Some(run_id.clone()),
            json!({ "steps": steps }),
        )
        .await;
}

fn set_plan_status(plan: &mut [PlanStep], index: usize, status: &str) {
    if let Some(step) = plan.get_mut(index) {
        step.status = status.to_string();
    }
}

#[allow(clippy::too_many_arguments)]
async fn finalize(
    runtime: &RouterRuntime,
    guard: ActiveGuard,
    mut run: AgentRun,
    mut assistant: Message,
    mut session: Session,
    content: String,
    tool_records: Vec<Value>,
    mut plan: Vec<PlanStep>,
    model: &ModelRef,
    finish: Finish,
) {
    assistant.content = content;
    assistant.tool_calls = tool_records;

    match &finish {
        Finish::Completed { output } => {
            assistant.status = MessageStatus::Done;
            run.complete(output.clone());
            session.status = SessionStatus::Idle;
        }
        Finish::Cancelled => {
            assistant.status = if assistant.content.trim().is_empty() {
                MessageStatus::Error
            } else {
                MessageStatus::Done
            };
            run.cancel();
            session.status = SessionStatus::Idle;
        }
        Finish::Failed { error, timed_out } => {
            assistant.status = MessageStatus::Error;
            run.fail(error.to_string());
            if *timed_out {
                run.status = RunStatus::TimedOut;
            }
            session.status = SessionStatus::Error;
        }
    }

    if let Err(err) = runtime.store().save_message(&assistant).await {
        tracing::warn!(error = %err, run_id = %run.id, "failed to persist assistant message");
    }
    if let Err(err) = runtime.store().save_run(&run).await {
        tracing::warn!(error = %err, run_id = %run.id, "failed to persist run");
    }
    session.touch();
    if let Err(err) = runtime.store().save_session(&session).await {
        tracing::warn!(error = %err, session_id = %session.id, "failed to persist session");
    }

    // The run is no longer active once its terminal state is persisted.
    drop(guard);

    match &finish {
        Finish::Completed { .. } => {
            for step in &mut plan {
                if step.status != "failed" {
                    step.status = "done".to_string();
                }
            }
        }
        _ => {
            for step in &mut plan {
                if step.status == "pending" || step.status == "running" {
                    step.status = "failed".to_string();
                }
            }
        }
    }
    emit_plan(runtime, &session.id, &run.id, &plan).await;

    let status = assistant.status.as_str();
    let _ = runtime
        .emit_ide_event(
            "message.completed",
            Some(session.id.clone()),
            Some(run.id.clone()),
            json!({
                "message_id": assistant.id,
                "content": assistant.content,
                "status": status,
            }),
        )
        .await;

    match finish {
        Finish::Completed { .. } => {
            let _ = runtime
                .emit_ide_event(
                    "run.completed",
                    Some(session.id.clone()),
                    Some(run.id.clone()),
                    json!({
                        "status": "completed",
                        "message_id": assistant.id,
                        "usage": {
                            "prompt_tokens": run.usage.prompt_tokens,
                            "completion_tokens": run.usage.completion_tokens,
                            "total_tokens": run.usage.total_tokens,
                            "cached_tokens": run.usage.cached_tokens,
                            "cache_creation_tokens": run.usage.cache_creation_tokens,
                            "reasoning_tokens": run.usage.reasoning_tokens,
                        },
                        "cost": run.cost.to_string(),
                        "model": model.model,
                        "provider": model.provider,
                        "context_level": model.context_level.as_str(),
                    }),
                )
                .await;
        }
        Finish::Cancelled => {
            let _ = runtime
                .emit_ide_event(
                    "run.cancelled",
                    Some(session.id.clone()),
                    Some(run.id.clone()),
                    json!({ "status": "cancelled", "message_id": assistant.id }),
                )
                .await;
        }
        Finish::Failed { error, timed_out } => {
            let envelope = ErrorEnvelope::from(&error);
            let _ = runtime
                .emit_ide_event(
                    "run.failed",
                    Some(session.id.clone()),
                    Some(run.id.clone()),
                    json!({
                        "status": if timed_out { "timed_out" } else { "failed" },
                        "error": envelope,
                        "message_id": assistant.id,
                    }),
                )
                .await;
        }
    }
}

struct RunManagerInner {
    active: Mutex<ActiveMaps>,
    concurrency: RwLock<ConcurrencyState>,
    start_lock: tokio::sync::Mutex<()>,
    draining: AtomicBool,
    idle: Notify,
}

impl RunManagerInner {
    fn new(max: usize) -> Self {
        Self {
            active: Mutex::new(ActiveMaps::default()),
            concurrency: RwLock::new(ConcurrencyState {
                max,
                semaphore: Arc::new(Semaphore::new(max)),
            }),
            start_lock: tokio::sync::Mutex::new(()),
            draining: AtomicBool::new(false),
            idle: Notify::new(),
        }
    }

    fn semaphore(&self) -> Arc<Semaphore> {
        lock_concurrency(&self.concurrency).semaphore.clone()
    }
}

#[derive(Default)]
struct ActiveMaps {
    by_run: std::collections::HashMap<String, ActiveRun>,
    by_session: std::collections::HashMap<String, String>,
}

struct ActiveRun {
    cancel: CancelSignal,
}

struct ConcurrencyState {
    max: usize,
    semaphore: Arc<Semaphore>,
}

fn lock_active(active: &Mutex<ActiveMaps>) -> MutexGuard<'_, ActiveMaps> {
    active
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_concurrency(
    state: &RwLock<ConcurrencyState>,
) -> std::sync::RwLockReadGuard<'_, ConcurrencyState> {
    state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_concurrency_write(
    state: &RwLock<ConcurrencyState>,
) -> std::sync::RwLockWriteGuard<'_, ConcurrencyState> {
    state
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Removes a run/session from the active maps when the background task ends.
struct ActiveGuard {
    inner: Arc<RunManagerInner>,
    run_id: RunId,
    session_id: SessionId,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let empty = {
            let mut maps = lock_active(&self.inner.active);
            maps.by_run.remove(self.run_id.as_str());
            if maps
                .by_session
                .get(self.session_id.as_str())
                .map(String::as_str)
                == Some(self.run_id.as_str())
            {
                maps.by_session.remove(self.session_id.as_str());
            }
            maps.by_run.is_empty()
        };
        if empty {
            // Wake every drain waiter (they re-check the map).
            self.inner.idle.notify_waiters();
        }
    }
}

/// Error returned when a new run is requested while the server is draining.
fn draining_error() -> UnifiedError {
    UnifiedError::service_unavailable("server is shutting down and not accepting new runs")
}

fn effective_model(session: &Session, override_model: Option<ModelRef>) -> Result<ModelRef> {
    let model = override_model.unwrap_or_else(|| session.model.clone());
    if !model.is_valid() {
        return Err(UnifiedError::invalid(
            "model provider and model id must not be empty",
        ));
    }
    Ok(model)
}

/// Permissions granted to the default IDE coding agent.
pub fn default_ide_permissions() -> Permissions {
    let mut permissions = Permissions::none();
    permissions.extend([
        Permission::Ai,
        Permission::EventEmit,
        Permission::FsRead,
        Permission::FsWrite,
        Permission::Shell,
        Permission::GitWrite,
        Permission::Network,
    ]);
    permissions
}

async fn resolve_agent(
    runtime: &RouterRuntime,
    requested: Option<String>,
    model: &ModelRef,
) -> Result<Agent> {
    let requested = requested.filter(|id| !id.trim().is_empty());
    let mut agent = match requested {
        Some(id) => runtime
            .agents()
            .get(&AgentId::from_string(id.clone()))
            .await
            .ok_or_else(|| UnifiedError::not_found(format!("agent {id}")))?,
        None => {
            // Phase 4: the default IDE coding agent can call the rtools
            // catalogue (fs, git, exec, terminal, code, format, lint) with the
            // permissions those tools declare. Every gated call still goes
            // through the operator approval gate in the run loop.
            let mut agent = Agent::new("IDE Assistant", DEFAULT_SYSTEM_PROMPT);
            agent.tools = rtools::default_tool_names();
            // Phase 6: tools contributed by started plugins and registered
            // external (MCP) tools are visible to the default IDE agent; the
            // executor still authorizes every call against the tool's
            // declared permissions and the operator approval gate applies.
            for tool_id in runtime.plugin_tool_ids().await {
                if !agent.tools.iter().any(|existing| existing == &tool_id) {
                    agent.tools.push(tool_id);
                }
            }
            for def in runtime.tools().list().await {
                if def.id.starts_with(MCP_TOOL_PREFIX) && !agent.tools.contains(&def.id) {
                    agent.tools.push(def.id);
                }
            }
            agent.permissions = default_ide_permissions();
            agent
        }
    };
    agent.model.provider = model.provider.clone();
    agent.model.model = model.model.clone();
    agent.ensure_runnable_mode(RunMode::Interactive)?;
    Ok(agent)
}
