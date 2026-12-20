//! Permission approval manager (Phase 4).
//!
//! [`PermissionManager`] owns the lifecycle of operator approval requests for
//! tool calls that need an explicit grant (`Shell`, `GitWrite`, `FsWrite`,
//! `Network`, `FsRead`):
//!
//! 1. The run loop checks the static operator [`SecurityPolicy`], then existing
//!    persisted grants ([`PermissionManager::find_grant`]), and only then asks
//!    the operator via [`PermissionManager::begin`].
//! 2. `begin` persists a `pending` [`PermissionRequest`], registers a one-shot
//!    waiter and emits `permission.requested`.
//! 3. The HTTP API calls [`PermissionManager::approve`] or
//!    [`PermissionManager::deny`]; the run loop awaits [`PermissionManager::wait`]
//!    (with cancellation and timeout). A decision resolves the waiter, persists
//!    the request, optionally persists a [`PermissionGrant`] (`allow_session`,
//!    `allow_project`, `always`), emits `permission.resolved` and records an
//!    `audit_log` entry.
//! 4. Timeouts ([`PermissionManager::expire`]) and cancellations
//!    ([`PermissionManager::cancel`]) resolve the waiter with the corresponding
//!    terminal status. On startup [`PermissionManager::expire_stale`] expires
//!    requests left pending by a previous process.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tokio::sync::{oneshot, Mutex};

use routerai_errors::{Result, UnifiedError};
use routerai_security::{
    ApprovalMode, Permission, PermissionGrant, PermissionRequest, PermissionRequestStatus,
    PermissionResource, PermissionRisk, ResourceKind,
};

use crate::audit::AuditLog;
use crate::ide::IdeEvent;
use crate::ids::{RunId, SessionId};
use crate::store::Store;

/// Default approval timeout when none is configured.
pub const DEFAULT_APPROVAL_TIMEOUT_SECS: u64 = 300;
/// Maximum number of characters kept in a request's `arguments_summary`.
pub const MAX_ARGUMENTS_SUMMARY_CHARS: usize = 512;

/// Result of waiting for an operator decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionOutcome {
    /// The operator approved the request with `mode`.
    Approved {
        /// Approval mode chosen by the operator.
        mode: ApprovalMode,
        /// Persisted grant id when the mode remembers the decision.
        grant_id: Option<String>,
    },
    /// The operator denied the request.
    Denied {
        /// Optional operator-supplied reason.
        reason: Option<String>,
    },
    /// No decision arrived before the deadline.
    Expired,
    /// The run was cancelled while waiting.
    Cancelled,
}

impl PermissionOutcome {
    /// Whether the tool call may proceed.
    pub fn is_approved(&self) -> bool {
        matches!(self, PermissionOutcome::Approved { .. })
    }

    /// Human-readable denial reason (for the tool error envelope).
    pub fn denial_reason(&self) -> String {
        match self {
            PermissionOutcome::Approved { .. } => String::new(),
            PermissionOutcome::Denied { reason } => reason
                .clone()
                .unwrap_or_else(|| "denied by operator".to_string()),
            PermissionOutcome::Expired => "approval request expired".to_string(),
            PermissionOutcome::Cancelled => "approval request cancelled".to_string(),
        }
    }
}

/// Approval request manager shared by the run loop and the HTTP API.
#[derive(Clone)]
pub struct PermissionManager {
    store: Arc<dyn Store>,
    events: tokio::sync::broadcast::Sender<IdeEvent>,
    audit: AuditLog,
    timeout: Duration,
    waiters: Arc<Mutex<HashMap<String, oneshot::Sender<PermissionOutcome>>>>,
    /// Serializes begin/approve/deny/cancel/expire so a decision cannot race
    /// with itself or with a late approval of an expired request.
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl PermissionManager {
    /// Create a manager.
    pub fn new(
        store: Arc<dyn Store>,
        events: tokio::sync::broadcast::Sender<IdeEvent>,
        audit: AuditLog,
        timeout: Duration,
    ) -> Self {
        Self {
            store,
            events,
            audit,
            timeout: timeout.max(Duration::from_secs(1)),
            waiters: Arc::new(Mutex::new(HashMap::new())),
            lock: Arc::new(Mutex::new(())),
        }
    }

    /// Configured approval timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Find a persisted grant covering a call, if any.
    ///
    /// Matching follows [`PermissionGrant::matches`]: the permission and tool
    /// must match, the resource must be covered by the grant's pattern, and
    /// session/project-scoped grants only match inside the same scope.
    pub async fn find_grant(
        &self,
        permission: Permission,
        tool_id: &str,
        resource: &PermissionResource,
        session_id: Option<&str>,
        project_id: Option<&str>,
    ) -> Result<Option<PermissionGrant>> {
        let grants = self.store.list_permission_grants().await?;
        Ok(grants
            .into_iter()
            .find(|grant| grant.matches(permission, tool_id, resource, session_id, project_id)))
    }

    /// Build a pending [`PermissionRequest`] with a fresh id and deadline.
    #[allow(clippy::too_many_arguments)]
    pub fn build_request(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
        project_id: Option<&str>,
        tool_call_id: &str,
        tool_id: &str,
        permission: Permission,
        resource: PermissionResource,
        arguments_summary: impl Into<String>,
        risk: PermissionRisk,
    ) -> PermissionRequest {
        let now = Utc::now();
        let expires_at = now
            + chrono::Duration::from_std(self.timeout).unwrap_or_else(|_| {
                chrono::Duration::seconds(DEFAULT_APPROVAL_TIMEOUT_SECS as i64)
            });
        PermissionRequest {
            id: format!("perm_{}", uuid::Uuid::new_v4().simple()),
            session_id: session_id.to_string(),
            run_id: run_id.to_string(),
            project_id: project_id.map(str::to_string),
            tool_call_id: tool_call_id.to_string(),
            tool_id: tool_id.to_string(),
            permission,
            resource,
            arguments_summary: truncate_summary(&arguments_summary.into()),
            risk,
            status: PermissionRequestStatus::Pending,
            created_at: now,
            expires_at,
            reason: None,
            mode: None,
            resolved_at: None,
        }
    }

    /// Persist a pending request, register its waiter and emit
    /// `permission.requested`.
    ///
    /// Returns the receiver the run loop awaits with [`PermissionManager::wait`].
    pub async fn begin(
        &self,
        request: PermissionRequest,
    ) -> Result<oneshot::Receiver<PermissionOutcome>> {
        let _guard = self.lock.lock().await;
        self.store.save_permission_request(&request).await?;
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().await.insert(request.id.clone(), tx);
        self.emit(
            "permission.requested",
            &request.session_id,
            &request.run_id,
            &json!(request),
        )
        .await;
        tracing::info!(
            request_id = %request.id,
            tool_id = %request.tool_id,
            permission = ?request.permission,
            "permission requested"
        );
        Ok(rx)
    }

    /// Await the decision for `request_id` with cancellation and the request's
    /// deadline.
    ///
    /// On cancellation the request is resolved as `cancelled`; when the
    /// deadline passes it is resolved as `expired`. The waiter is removed in
    /// every case.
    pub async fn wait(
        &self,
        request: &PermissionRequest,
        rx: oneshot::Receiver<PermissionOutcome>,
        cancel: &routerai_security::CancelSignal,
    ) -> PermissionOutcome {
        let remaining = (request.expires_at - Utc::now())
            .to_std()
            .unwrap_or(Duration::ZERO);
        let deadline = tokio::time::Instant::now() + remaining;
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                self.cancel(&request.id).await;
                PermissionOutcome::Cancelled
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.expire(&request.id).await;
                PermissionOutcome::Expired
            }
            decision = rx => match decision {
                Ok(outcome) => outcome,
                Err(_) => {
                    // Waiter dropped without a decision (should not happen);
                    // treat as cancelled and make sure the request is resolved.
                    self.cancel(&request.id).await;
                    PermissionOutcome::Cancelled
                }
            },
        }
    }

    /// Approve a pending request.
    ///
    /// `mode` must be one of `allow_once`, `allow_session`, `allow_project` or
    /// `always`. `allow_project` requires the request to belong to a project.
    /// For a persisting mode (everything except `allow_once`) a
    /// [`PermissionGrant`] is stored and returned.
    ///
    /// Scope of a persisted grant:
    /// - `allow_session` — remembers the approval for the whole session: the
    ///   tool (`tool_id`) may run without a new prompt in this session, whatever
    ///   its arguments or target path.
    /// - `allow_project` — the same, for every session of the request's project.
    /// - `always` — the same, globally.
    ///
    /// The grant stores `resource_pattern = "*"` (any resource of the tool)
    /// together with its session/project scope; the pattern of the request's
    /// `resource` is only a description of the call the operator approved.
    /// Scoping alone cannot rely on the exact resource pattern because the
    /// agent's next call usually names a different file or command.
    pub async fn approve(
        &self,
        request_id: &str,
        mode: ApprovalMode,
    ) -> Result<(PermissionRequest, Option<PermissionGrant>)> {
        if matches!(mode, ApprovalMode::Ask) {
            return Err(UnifiedError::invalid(
                "approval mode must be allow_once, allow_session, allow_project or always",
            ));
        }
        let _guard = self.lock.lock().await;
        let mut request = self.load_pending(request_id).await?;
        if matches!(mode, ApprovalMode::AllowProject) && request.project_id.is_none() {
            return Err(UnifiedError::invalid(
                "allow_project requires the session to belong to a project",
            ));
        }
        let now = Utc::now();
        request.status = PermissionRequestStatus::Approved;
        request.mode = Some(mode);
        request.resolved_at = Some(now);
        self.store.save_permission_request(&request).await?;

        let grant = if mode.persists_grant() {
            let grant = PermissionGrant {
                id: format!("grant_{}", uuid::Uuid::new_v4().simple()),
                permission: request.permission,
                tool_id: request.tool_id.clone(),
                mode,
                resource_pattern: "*".to_string(),
                session_id: match mode {
                    ApprovalMode::AllowSession => Some(request.session_id.clone()),
                    _ => None,
                },
                project_id: match mode {
                    ApprovalMode::AllowProject => request.project_id.clone(),
                    _ => None,
                },
                created_at: now,
            };
            self.store.save_permission_grant(&grant).await?;
            Some(grant)
        } else {
            None
        };

        self.emit(
            "permission.resolved",
            &request.session_id,
            &request.run_id,
            &json!({
                "request_id": request.id,
                "decision": "approved",
                "mode": mode.as_str(),
                "permission": request.permission,
                "tool_id": request.tool_id,
                "resource": request.resource,
                "grant_id": grant.as_ref().map(|g| g.id.clone()),
                "resolved_at": now,
            }),
        )
        .await;
        self.audit
            .record(
                "permission.approved",
                "operator",
                None,
                json!({
                    "request_id": request.id,
                    "session_id": request.session_id,
                    "run_id": request.run_id,
                    "tool_call_id": request.tool_call_id,
                    "tool_id": request.tool_id,
                    "permission": request.permission,
                    "resource": request.resource,
                    "mode": mode.as_str(),
                    "grant_id": grant.as_ref().map(|g| g.id.clone()),
                }),
            )
            .await;

        let outcome = PermissionOutcome::Approved {
            mode,
            grant_id: grant.as_ref().map(|g| g.id.clone()),
        };
        self.notify(&request.id, outcome).await;
        Ok((request, grant))
    }

    /// Deny a pending request with an optional reason.
    pub async fn deny(
        &self,
        request_id: &str,
        reason: Option<String>,
    ) -> Result<PermissionRequest> {
        let _guard = self.lock.lock().await;
        let mut request = self.load_pending(request_id).await?;
        let now = Utc::now();
        request.status = PermissionRequestStatus::Denied;
        request.reason = reason.clone();
        request.resolved_at = Some(now);
        self.store.save_permission_request(&request).await?;
        self.emit(
            "permission.resolved",
            &request.session_id,
            &request.run_id,
            &json!({
                "request_id": request.id,
                "decision": "denied",
                "reason": reason,
                "permission": request.permission,
                "tool_id": request.tool_id,
                "resource": request.resource,
                "resolved_at": now,
            }),
        )
        .await;
        self.audit
            .record(
                "permission.denied",
                "operator",
                None,
                json!({
                    "request_id": request.id,
                    "session_id": request.session_id,
                    "run_id": request.run_id,
                    "tool_call_id": request.tool_call_id,
                    "tool_id": request.tool_id,
                    "permission": request.permission,
                    "resource": request.resource,
                    "reason": reason,
                }),
            )
            .await;
        self.notify(
            &request.id,
            PermissionOutcome::Denied {
                reason: request.reason.clone(),
            },
        )
        .await;
        Ok(request)
    }

    /// Cancel a pending request because its run was cancelled. No-op when the
    /// request is already resolved.
    pub async fn cancel(&self, request_id: &str) {
        let _guard = self.lock.lock().await;
        let Ok(Some(mut request)) = self.store.get_permission_request(request_id).await else {
            return;
        };
        if !request.is_pending() {
            return;
        }
        let now = Utc::now();
        request.status = PermissionRequestStatus::Cancelled;
        request.reason = Some("run cancelled".to_string());
        request.resolved_at = Some(now);
        if let Err(err) = self.store.save_permission_request(&request).await {
            tracing::warn!(error = %err, request_id, "failed to persist cancelled permission request");
            return;
        }
        self.emit(
            "permission.resolved",
            &request.session_id,
            &request.run_id,
            &json!({
                "request_id": request.id,
                "decision": "cancelled",
                "reason": "run cancelled",
                "permission": request.permission,
                "tool_id": request.tool_id,
                "resource": request.resource,
                "resolved_at": now,
            }),
        )
        .await;
        self.audit
            .record(
                "permission.cancelled",
                "system",
                None,
                json!({
                    "request_id": request.id,
                    "session_id": request.session_id,
                    "run_id": request.run_id,
                    "tool_id": request.tool_id,
                    "permission": request.permission,
                }),
            )
            .await;
        self.notify(&request.id, PermissionOutcome::Cancelled).await;
    }

    /// Expire a pending request whose deadline has passed. No-op when the
    /// request is already resolved.
    pub async fn expire(&self, request_id: &str) {
        let _guard = self.lock.lock().await;
        let Ok(Some(mut request)) = self.store.get_permission_request(request_id).await else {
            return;
        };
        if !request.is_pending() {
            return;
        }
        let now = Utc::now();
        request.status = PermissionRequestStatus::Expired;
        request.reason = Some("approval timeout".to_string());
        request.resolved_at = Some(now);
        if let Err(err) = self.store.save_permission_request(&request).await {
            tracing::warn!(error = %err, request_id, "failed to persist expired permission request");
            return;
        }
        self.emit(
            "permission.resolved",
            &request.session_id,
            &request.run_id,
            &json!({
                "request_id": request.id,
                "decision": "expired",
                "reason": "approval timeout",
                "permission": request.permission,
                "tool_id": request.tool_id,
                "resource": request.resource,
                "resolved_at": now,
            }),
        )
        .await;
        self.audit
            .record(
                "permission.expired",
                "system",
                None,
                json!({
                    "request_id": request.id,
                    "session_id": request.session_id,
                    "run_id": request.run_id,
                    "tool_id": request.tool_id,
                    "permission": request.permission,
                }),
            )
            .await;
        self.notify(&request.id, PermissionOutcome::Expired).await;
    }

    /// Expire every pending request whose deadline is at or before `now`.
    ///
    /// Called on startup (hydration) so requests left pending by a previous
    /// process do not linger in the approval inbox. Returns the number expired.
    pub async fn expire_stale(&self) -> Result<usize> {
        let now = Utc::now();
        let pending = self
            .store
            .list_permission_requests(Some(PermissionRequestStatus::Pending), None, usize::MAX)
            .await?;
        let mut expired = 0usize;
        for request in pending {
            if request.expires_at <= now {
                let _guard = self.lock.lock().await;
                let Ok(Some(mut latest)) = self.store.get_permission_request(&request.id).await
                else {
                    continue;
                };
                if !latest.is_pending() {
                    continue;
                }
                latest.status = PermissionRequestStatus::Expired;
                latest.reason = Some("approval timeout".to_string());
                latest.resolved_at = Some(now);
                self.store.save_permission_request(&latest).await?;
                self.emit(
                    "permission.resolved",
                    &latest.session_id,
                    &latest.run_id,
                    &json!({
                        "request_id": latest.id,
                        "decision": "expired",
                        "reason": "approval timeout",
                        "permission": latest.permission,
                        "tool_id": latest.tool_id,
                        "resource": latest.resource,
                        "resolved_at": now,
                    }),
                )
                .await;
                self.audit
                    .record(
                        "permission.expired",
                        "system",
                        None,
                        json!({
                            "request_id": latest.id,
                            "session_id": latest.session_id,
                            "run_id": latest.run_id,
                            "tool_id": latest.tool_id,
                            "permission": latest.permission,
                        }),
                    )
                    .await;
                expired += 1;
            }
        }
        Ok(expired)
    }

    /// Get a request by id.
    pub async fn get_request(&self, request_id: &str) -> Result<Option<PermissionRequest>> {
        self.store.get_permission_request(request_id).await
    }

    /// List requests, newest first, optionally filtered by status and session.
    pub async fn list_requests(
        &self,
        status: Option<PermissionRequestStatus>,
        session_id: Option<&SessionId>,
        limit: usize,
    ) -> Result<Vec<PermissionRequest>> {
        self.store
            .list_permission_requests(status, session_id, limit.max(1))
            .await
    }

    /// List every persisted grant, newest first.
    pub async fn list_grants(&self) -> Result<Vec<PermissionGrant>> {
        self.store.list_permission_grants().await
    }

    /// Delete a grant. Returns `true` when a grant was removed.
    pub async fn delete_grant(&self, grant_id: &str) -> Result<bool> {
        let existing = self.store.get_permission_grant(grant_id).await?;
        let deleted = self.store.delete_permission_grant(grant_id).await?;
        if deleted {
            if let Some(grant) = existing {
                self.audit
                    .record(
                        "permission.grant_deleted",
                        "operator",
                        None,
                        json!({
                            "grant_id": grant.id,
                            "permission": grant.permission,
                            "tool_id": grant.tool_id,
                            "mode": grant.mode.as_str(),
                            "resource_pattern": grant.resource_pattern,
                            "session_id": grant.session_id,
                            "project_id": grant.project_id,
                        }),
                    )
                    .await;
            }
        }
        Ok(deleted)
    }

    /// Resolve `request_id` for the waiting run loop, if it is still pending.
    async fn notify(&self, request_id: &str, outcome: PermissionOutcome) {
        if let Some(tx) = self.waiters.lock().await.remove(request_id) {
            let _ = tx.send(outcome);
        }
    }

    /// Load a request that must still be pending; maps missing → 404 and
    /// already resolved → 409.
    async fn load_pending(&self, request_id: &str) -> Result<PermissionRequest> {
        let request = self
            .store
            .get_permission_request(request_id)
            .await?
            .ok_or_else(|| UnifiedError::not_found(format!("permission request {request_id}")))?;
        if !request.is_pending() {
            return Err(UnifiedError::conflict(format!(
                "permission request {request_id} is already {}",
                request.status.as_str()
            )));
        }
        Ok(request)
    }

    async fn emit(&self, event_type: &str, session_id: &str, run_id: &str, payload: &Value) {
        let session = SessionId::from_string(session_id.to_string());
        let run = RunId::from_string(run_id.to_string());
        let mut event = match IdeEvent::new(event_type, Some(session), Some(run), payload.clone()) {
            Ok(event) => event,
            Err(err) => {
                tracing::warn!(error = %err, event_type, "failed to build permission IDE event");
                return;
            }
        };
        if let Err(err) = self.store.append_ide_event(&mut event).await {
            tracing::warn!(error = %err, event_type, "failed to persist permission IDE event");
            return;
        }
        let _ = self.events.send(event);
    }
}

/// Build the [`PermissionResource`] a tool call acts on.
///
/// - `fs.*` / `code.*` tools act on the `path` argument (or the workspace root
///   when absent), with `cwd` set to the workspace.
/// - `exec.*` and `terminal.execute` act on the `command` argv in the `cwd`
///   argument (resolved against the workspace).
/// - `git.*` tools act on the workspace root, or the `path` argument when set.
/// - `terminal.write` / `terminal.stop` / `terminal.read` act on the session id
///   argument.
/// - Anything else is a tool-scoped resource.
pub fn resource_for_call(
    tool_id: &str,
    input: &Value,
    workspace: Option<&str>,
) -> PermissionResource {
    let cwd = input
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if tool_id.starts_with("fs.") || tool_id.starts_with("code.") {
        let target = match (path, workspace) {
            (Some(path), Some(root)) => join_resource(root, path),
            (Some(path), None) => path.to_string(),
            (None, Some(root)) => root.to_string(),
            (None, None) => ".".to_string(),
        };
        let mut resource = PermissionResource::for_path(target);
        resource.cwd = cwd
            .map(str::to_string)
            .or_else(|| workspace.map(str::to_string));
        return resource;
    }

    if tool_id.starts_with("exec.") || tool_id == "terminal.execute" {
        let argv: Vec<String> = match input.get("command") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            Some(Value::String(line)) => line.split_whitespace().map(str::to_string).collect(),
            _ => Vec::new(),
        };
        let resolved_cwd = match (cwd, workspace) {
            (Some(cwd), Some(root)) => Some(join_resource(root, cwd)),
            (Some(cwd), None) => Some(cwd.to_string()),
            (None, Some(root)) => Some(root.to_string()),
            (None, None) => None,
        };
        return PermissionResource::for_command(argv, resolved_cwd);
    }

    if tool_id.starts_with("git.") {
        let target = match (path, workspace) {
            (Some(path), Some(root)) => join_resource(root, path),
            (Some(path), None) => path.to_string(),
            (None, Some(root)) => root.to_string(),
            (None, None) => ".".to_string(),
        };
        return PermissionResource::for_path(target);
    }

    if tool_id.starts_with("terminal.") {
        let session = input
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return match session {
            Some(session) => PermissionResource::other(format!("terminal:{session}")),
            None => PermissionResource::for_tool(tool_id),
        };
    }

    PermissionResource::for_tool(tool_id)
}

/// Join a workspace-relative or absolute `path` onto `root` for display in a
/// permission resource (no filesystem access).
fn join_resource(root: &str, path: &str) -> String {
    let root = root.trim_end_matches(['/', '\\']);
    let path = path.trim();
    if path.is_empty() || path == "." {
        return root.to_string();
    }
    if std::path::Path::new(path).is_absolute() {
        return path.to_string();
    }
    if root.is_empty() {
        return path.to_string();
    }
    let sep = if root.contains('\\') && !root.contains('/') {
        '\\'
    } else {
        '/'
    };
    format!("{root}{sep}{}", path.trim_start_matches(['/', '\\']))
}

/// Risk level shown for a permission request.
pub fn risk_for(permission: Permission, resource: &PermissionResource) -> PermissionRisk {
    match permission {
        Permission::FsRead => PermissionRisk::Low,
        Permission::FsWrite => PermissionRisk::Medium,
        Permission::GitWrite => PermissionRisk::Medium,
        Permission::Network => PermissionRisk::Medium,
        Permission::Shell => PermissionRisk::High,
        Permission::Ai | Permission::EventEmit => PermissionRisk::Low,
        Permission::Messaging | Permission::PluginAdmin | Permission::SkillAdmin => {
            PermissionRisk::High
        }
    }
    .or_resource(resource)
}

trait RiskExt {
    fn or_resource(self, resource: &PermissionResource) -> PermissionRisk;
}

impl RiskExt for PermissionRisk {
    fn or_resource(self, resource: &PermissionResource) -> PermissionRisk {
        if matches!(resource.kind, ResourceKind::Command) && self == PermissionRisk::Medium {
            PermissionRisk::High
        } else {
            self
        }
    }
}

fn truncate_summary(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars().take(MAX_ARGUMENTS_SUMMARY_CHARS) {
        out.push(ch);
    }
    if raw.chars().count() > MAX_ARGUMENTS_SUMMARY_CHARS {
        out.push('…');
    }
    out
}

/// Convert a [`DateTime`] to RFC-3339 milliseconds (shared wire format).
pub fn format_ts(ts: DateTime<Utc>) -> String {
    ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryStore;

    fn manager(store: Arc<dyn Store>) -> PermissionManager {
        let (events, _) = tokio::sync::broadcast::channel(64);
        PermissionManager::new(
            Arc::clone(&store),
            events,
            AuditLog::new(128).with_store(store),
            Duration::from_secs(60),
        )
    }

    async fn seeded_store() -> (Arc<dyn Store>, SessionId, RunId, Option<String>) {
        let store: Arc<dyn Store> = Arc::new(MemoryStore::new());
        let project = crate::ide::Project::new("demo", "/tmp/demo-perm");
        store.save_project(&project).await.unwrap();
        let session = crate::ide::Session::new(
            Some(project.id.clone()),
            "Chat",
            crate::ide::ModelRef::new("deepseek", "deepseek-chat"),
            None,
        );
        store.save_session(&session).await.unwrap();
        (
            store,
            session.id.clone(),
            RunId::new(),
            Some(project.id.to_string()),
        )
    }

    fn request_for(
        mgr: &PermissionManager,
        session_id: &SessionId,
        run_id: &RunId,
        project_id: Option<&str>,
    ) -> PermissionRequest {
        mgr.build_request(
            session_id,
            run_id,
            project_id,
            "call_1",
            "fs.write",
            Permission::FsWrite,
            PermissionResource::for_path("/tmp/demo-perm/src/main.rs"),
            "path=src/main.rs",
            PermissionRisk::Medium,
        )
    }

    #[tokio::test]
    async fn approve_once_resolves_waiter_and_emits_events() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let mgr = manager(Arc::clone(&store));
        let request = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let rx = mgr.begin(request.clone()).await.unwrap();
        let requested = store
            .get_permission_request(&request.id)
            .await
            .unwrap()
            .unwrap();
        assert!(requested.is_pending());
        let cancel = routerai_security::CancelSignal::new();
        let waiter = {
            let mgr = mgr.clone();
            let request = request.clone();
            tokio::spawn(async move { mgr.wait(&request, rx, &cancel).await })
        };
        let (approved, grant) = mgr
            .approve(&request.id, ApprovalMode::AllowOnce)
            .await
            .unwrap();
        assert_eq!(approved.status, PermissionRequestStatus::Approved);
        assert_eq!(approved.mode, Some(ApprovalMode::AllowOnce));
        assert!(approved.resolved_at.is_some());
        assert!(grant.is_none());
        let outcome = waiter.await.unwrap();
        assert_eq!(
            outcome,
            PermissionOutcome::Approved {
                mode: ApprovalMode::AllowOnce,
                grant_id: None
            }
        );
        // No grant persisted for allow_once.
        assert!(mgr.list_grants().await.unwrap().is_empty());

        // Events persisted: permission.requested + permission.resolved.
        let events = store.list_ide_run_events(&run_id, 0, 100).await.unwrap();
        let types: Vec<&str> = events.iter().map(|e| e.event_type.as_str()).collect();
        assert_eq!(types, vec!["permission.requested", "permission.resolved"]);
        assert_eq!(events[1].payload["decision"], "approved");
        assert_eq!(events[1].payload["mode"], "allow_once");

        // Audit recorded.
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|a| a.action == "permission.approved"));
    }

    #[tokio::test]
    async fn persisting_modes_store_grants_with_scope() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let mgr = manager(Arc::clone(&store));

        // allow_session
        let req = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        mgr.begin(req.clone()).await.unwrap();
        let (_, grant) = mgr
            .approve(&req.id, ApprovalMode::AllowSession)
            .await
            .unwrap();
        let grant = grant.expect("session grant");
        assert_eq!(grant.session_id.as_deref(), Some(session_id.as_str()));
        assert_eq!(grant.project_id, None);
        assert_eq!(grant.resource_pattern, "*");
        assert!(grant.matches(
            Permission::FsWrite,
            "fs.write",
            &req.resource,
            Some(session_id.as_str()),
            project_id.as_deref(),
        ));
        // The session grant covers other targets of the same tool in the session.
        let other_resource = PermissionResource::for_path("/tmp/demo-perm/other.txt");
        assert!(grant.matches(
            Permission::FsWrite,
            "fs.write",
            &other_resource,
            Some(session_id.as_str()),
            project_id.as_deref(),
        ));
        // It does not cover other tools, other permissions or other sessions.
        assert!(!grant.matches(
            Permission::FsWrite,
            "fs.read",
            &other_resource,
            Some(session_id.as_str()),
            project_id.as_deref(),
        ));
        assert!(!grant.matches(
            Permission::Shell,
            "fs.write",
            &other_resource,
            Some(session_id.as_str()),
            project_id.as_deref(),
        ));
        assert!(!grant.matches(
            Permission::FsWrite,
            "fs.write",
            &req.resource,
            Some("ses_other"),
            project_id.as_deref(),
        ));
        let found = mgr
            .find_grant(
                Permission::FsWrite,
                "fs.write",
                &req.resource,
                Some(session_id.as_str()),
                project_id.as_deref(),
            )
            .await
            .unwrap()
            .expect("grant found");
        assert_eq!(found.id, grant.id);

        // allow_project
        let req2 = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        mgr.begin(req2.clone()).await.unwrap();
        let (_, grant) = mgr
            .approve(&req2.id, ApprovalMode::AllowProject)
            .await
            .unwrap();
        let grant = grant.expect("project grant");
        assert_eq!(grant.project_id, project_id);
        assert_eq!(grant.session_id, None);

        // always
        let req3 = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        mgr.begin(req3.clone()).await.unwrap();
        let (_, grant) = mgr.approve(&req3.id, ApprovalMode::Always).await.unwrap();
        let grant = grant.expect("always grant");
        assert_eq!(grant.session_id, None);
        assert_eq!(grant.project_id, None);
        assert_eq!(mgr.list_grants().await.unwrap().len(), 3);

        // delete grant
        assert!(mgr.delete_grant(&grant.id).await.unwrap());
        assert!(!mgr.delete_grant(&grant.id).await.unwrap());
        assert_eq!(mgr.list_grants().await.unwrap().len(), 2);
        let audit = store.list_audit(20).await.unwrap();
        assert!(audit.iter().any(|a| a.action == "permission.grant_deleted"));
    }

    #[tokio::test]
    async fn approve_rejects_ask_and_already_resolved_requests() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let mgr = manager(Arc::clone(&store));
        let req = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        mgr.begin(req.clone()).await.unwrap();
        let err = mgr.approve(&req.id, ApprovalMode::Ask).await.unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::ConfigurationInvalid);

        mgr.deny(&req.id, Some("no".into())).await.unwrap();
        let err = mgr
            .approve(&req.id, ApprovalMode::AllowOnce)
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::Conflict);
        let err = mgr.deny(&req.id, None).await.unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::Conflict);
        let err = mgr
            .approve("perm_missing", ApprovalMode::AllowOnce)
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn deny_resolves_waiter_with_reason_and_audits() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let mgr = manager(Arc::clone(&store));
        let req = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let rx = mgr.begin(req.clone()).await.unwrap();
        let cancel = routerai_security::CancelSignal::new();
        let waiter = {
            let mgr = mgr.clone();
            let req = req.clone();
            tokio::spawn(async move { mgr.wait(&req, rx, &cancel).await })
        };
        let denied = mgr.deny(&req.id, Some("too risky".into())).await.unwrap();
        assert_eq!(denied.status, PermissionRequestStatus::Denied);
        assert_eq!(denied.reason.as_deref(), Some("too risky"));
        let outcome = waiter.await.unwrap();
        assert_eq!(
            outcome,
            PermissionOutcome::Denied {
                reason: Some("too risky".into())
            }
        );
        assert_eq!(outcome.denial_reason(), "too risky");
        let events = store.list_ide_run_events(&run_id, 0, 100).await.unwrap();
        assert_eq!(events.last().unwrap().payload["decision"], "denied");
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|a| a.action == "permission.denied"));
    }

    #[tokio::test]
    async fn wait_expires_and_cancels() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let (events, _) = tokio::sync::broadcast::channel(64);
        let mgr = PermissionManager::new(
            Arc::clone(&store),
            events,
            AuditLog::new(64).with_store(Arc::clone(&store)),
            Duration::from_secs(1),
        );

        // Timeout → expired.
        let req = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let mut req = req;
        req.expires_at = Utc::now() + chrono::Duration::milliseconds(30);
        let rx = mgr.begin(req.clone()).await.unwrap();
        let cancel = routerai_security::CancelSignal::new();
        let outcome = mgr.wait(&req, rx, &cancel).await;
        assert_eq!(outcome, PermissionOutcome::Expired);
        let stored = mgr.get_request(&req.id).await.unwrap().unwrap();
        assert_eq!(stored.status, PermissionRequestStatus::Expired);
        // Late approval is a conflict.
        let err = mgr
            .approve(&req.id, ApprovalMode::AllowOnce)
            .await
            .unwrap_err();
        assert_eq!(err.code, routerai_errors::ErrorCode::Conflict);

        // Cancel → cancelled.
        let req2 = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let rx = mgr.begin(req2.clone()).await.unwrap();
        let cancel2 = routerai_security::CancelSignal::new();
        let waiter = {
            let mgr = mgr.clone();
            let req = req2.clone();
            let cancel = cancel2.clone();
            tokio::spawn(async move { mgr.wait(&req, rx, &cancel).await })
        };
        cancel2.cancel();
        let outcome = waiter.await.unwrap();
        assert_eq!(outcome, PermissionOutcome::Cancelled);
        let stored = mgr.get_request(&req2.id).await.unwrap().unwrap();
        assert_eq!(stored.status, PermissionRequestStatus::Cancelled);
    }

    #[tokio::test]
    async fn expire_stale_expires_only_overdue_pending_requests() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let mgr = manager(Arc::clone(&store));
        let overdue = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let fresh = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let mut overdue = overdue;
        overdue.expires_at = Utc::now() - chrono::Duration::seconds(10);
        mgr.begin(overdue.clone()).await.unwrap();
        mgr.begin(fresh.clone()).await.unwrap();
        let expired = mgr.expire_stale().await.unwrap();
        assert_eq!(expired, 1);
        assert_eq!(
            mgr.get_request(&overdue.id).await.unwrap().unwrap().status,
            PermissionRequestStatus::Expired
        );
        assert_eq!(
            mgr.get_request(&fresh.id).await.unwrap().unwrap().status,
            PermissionRequestStatus::Pending
        );
        // Idempotent.
        assert_eq!(mgr.expire_stale().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn list_requests_filters_by_status_and_session() {
        let (store, session_id, run_id, project_id) = seeded_store().await;
        let mgr = manager(Arc::clone(&store));
        let a = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        let b = request_for(&mgr, &session_id, &run_id, project_id.as_deref());
        mgr.begin(a.clone()).await.unwrap();
        mgr.begin(b.clone()).await.unwrap();
        mgr.deny(&b.id, None).await.unwrap();

        let pending = mgr
            .list_requests(Some(PermissionRequestStatus::Pending), None, 50)
            .await
            .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, a.id);
        let denied = mgr
            .list_requests(Some(PermissionRequestStatus::Denied), Some(&session_id), 50)
            .await
            .unwrap();
        assert_eq!(denied.len(), 1);
        assert_eq!(denied[0].id, b.id);
        let other_session = SessionId::new();
        assert!(mgr
            .list_requests(None, Some(&other_session), 50)
            .await
            .unwrap()
            .is_empty());
    }

    #[test]
    fn resource_for_call_shapes() {
        let ws = Some("/tmp/proj");
        let fs = resource_for_call("fs.write", &json!({"path": "src/main.rs"}), ws);
        assert_eq!(fs.kind, ResourceKind::Path);
        assert_eq!(fs.path.as_deref(), Some("/tmp/proj/src/main.rs"));
        assert_eq!(fs.cwd.as_deref(), Some("/tmp/proj"));

        let abs = resource_for_call("fs.read", &json!({"path": "/etc/passwd"}), ws);
        assert_eq!(abs.path.as_deref(), Some("/etc/passwd"));

        let git = resource_for_call("git.commit", &json!({"message": "x"}), ws);
        assert_eq!(git.kind, ResourceKind::Path);
        assert_eq!(git.path.as_deref(), Some("/tmp/proj"));

        let cmd = resource_for_call(
            "exec.command",
            &json!({"command": ["cargo", "test"], "cwd": "."}),
            ws,
        );
        assert_eq!(cmd.kind, ResourceKind::Command);
        assert_eq!(cmd.command, vec!["cargo", "test"]);
        assert_eq!(cmd.cwd.as_deref(), Some("/tmp/proj"));
        assert_eq!(cmd.default_pattern(), "[\"cargo\",\"test\"]");

        let term = resource_for_call("terminal.read", &json!({"session_id": "term_1"}), ws);
        assert_eq!(term.kind, ResourceKind::Other);
        assert_eq!(term.detail.as_deref(), Some("terminal:term_1"));
    }

    #[test]
    fn risk_and_summary_helpers() {
        assert_eq!(
            risk_for(Permission::FsRead, &PermissionResource::for_path("a")),
            PermissionRisk::Low
        );
        assert_eq!(
            risk_for(
                Permission::Shell,
                &PermissionResource::for_command(["ls"], None::<String>)
            ),
            PermissionRisk::High
        );
        let long = "x".repeat(MAX_ARGUMENTS_SUMMARY_CHARS + 10);
        let truncated = truncate_summary(&long);
        assert_eq!(truncated.chars().count(), MAX_ARGUMENTS_SUMMARY_CHARS + 1);
        assert!(truncated.ends_with('…'));
    }
}
