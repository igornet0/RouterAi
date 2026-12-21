//! IDE API routes: health, settings, projects, sessions, messages.
//!
//! Phase 2 routes live in sibling modules: models ([`crate::ide::models`]),
//! SSE streams ([`crate::ide::sse`]) and retention cleanup
//! ([`crate::ide::cleanup`]).
//!
//! All handlers return JSON and use [`ApiError`] for failures. Route paths are
//! under `/api/v1` and authenticated by [`crate::ide::auth`].

use std::sync::Arc;

use axum::extract::{ConnectInfo, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use routerai::ide::{
    IdeConfig, Message, MessageRole, MessageStatus, ModelRef, Project, ProjectStoreError,
    RegenerateRequest, Session, SessionRunRequest,
};
use routerai::{ProjectId, RouterRuntime, RunStatus, SessionId};
use routerai_security::{PathGuard, PathGuardError};
use serde::Deserialize;
use serde_json::{json, Value};
use universal_ai::{ModelId, ProviderId};

use crate::ide::auth::{AuthState, SESSION_COOKIE};
use crate::ide::error::{ApiError, ApiJson};
use crate::ide::rate_limit::SharedRateLimiter;
use crate::pricing::PriceSheet;

/// Shared state for the IDE routes.
#[derive(Clone)]
pub struct IdeState {
    pub runtime: Arc<RouterRuntime>,
    pub config: Arc<IdeConfig>,
    pub prices: Arc<PriceSheet>,
    pub started_at: DateTime<Utc>,
    /// Flipped to `true` on graceful shutdown; SSE streams close when it does.
    pub shutdown: tokio::sync::watch::Receiver<bool>,
    /// Shared rotatable auth token (handlers read the current token for login
    /// validation and rotate it through `POST /api/v1/auth/rotate`).
    pub auth: AuthState,
    /// Run-start rate limiter (`POST .../runs`, `POST .../regenerate`).
    pub rate_limiter: SharedRateLimiter,
    /// Peer address of the current connection (for rate-limit keys when no
    /// bearer token is presented).
    pub peer_addr: Option<std::net::SocketAddr>,
    /// Runtime-editable provider/model configuration (`providers.json`).
    pub providers: Arc<crate::ide::providers::ProviderConfigState>,
    /// Extensions catalog (MCP registry, skills.sh, npm, built-in references).
    pub catalog: Arc<crate::extensions_catalog::ExtensionsCatalog>,
    /// Runtime-editable MCP servers (`mcp.json`) mirrored into the runtime.
    pub mcp_config: Arc<crate::ide::extensions::McpConfigState>,
    /// Directory where catalog-installed skills are written (`<data>/skills`).
    pub skills_dir: std::path::PathBuf,
}

/// Default limit for list endpoints.
const DEFAULT_LIMIT: usize = 50;

/// Effective run-start rate limit: disabled when auth is disabled unless the
/// operator explicitly set `ROUTERAI_RUN_RATE_LIMIT_MAX`.
pub fn effective_run_rate_limit(config: &IdeConfig) -> u64 {
    if config.auth_enabled || config.run_rate_limit_max != routerai::ide::DEFAULT_RUN_RATE_LIMIT_MAX
    {
        config.run_rate_limit_max
    } else {
        0
    }
}

/// IDE router (mounted at the application root).
pub fn router(state: IdeState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/metrics", get(metrics))
        .route("/api/v1/settings", get(settings))
        .route("/api/v1/auth/login", post(auth_login))
        .route("/api/v1/auth/logout", post(auth_logout))
        .route("/api/v1/auth/rotate", post(auth_rotate))
        .route("/api/v1/projects", get(list_projects).post(create_project))
        .route("/api/v1/fs/dirs", get(crate::ide::fs_browser::list_dirs))
        .route(
            "/api/v1/projects/{id}",
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
        .route("/api/v1/sessions", get(list_sessions).post(create_session))
        .route(
            "/api/v1/sessions/{id}",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route(
            "/api/v1/sessions/{id}/messages",
            get(list_messages).post(append_message),
        )
        .route(
            "/api/v1/sessions/{id}/usage",
            get(crate::ide::usage::session_usage),
        )
        .route(
            "/api/v1/sessions/{id}/events",
            get(crate::ide::sse::session_events),
        )
        .route(
            "/api/v1/sessions/{id}/runs",
            post(start_session_run_with_peer),
        )
        .route(
            "/api/v1/sessions/{id}/regenerate",
            post(regenerate_session_with_peer),
        )
        .route("/api/v1/runs/{id}/events", get(crate::ide::sse::run_events))
        .route("/api/v1/plugins/{id}/enable", post(enable_plugin))
        .route("/api/v1/plugins/{id}/disable", post(disable_plugin))
        .route("/api/v1/skills/{id}/enable", post(enable_skill))
        .route("/api/v1/skills/{id}/disable", post(disable_skill))
        .route(
            "/api/v1/skills/install",
            post(crate::ide::extensions::install_skill),
        )
        .route(
            "/api/v1/skills/{id}",
            delete(crate::ide::extensions::delete_skill),
        )
        .route(
            "/api/v1/extensions/catalog",
            get(crate::ide::extensions::get_catalog),
        )
        .route(
            "/api/v1/extensions/catalog/{kind}/{*id}",
            get(crate::ide::extensions::get_catalog_entry),
        )
        .route(
            "/api/v1/mcp/servers",
            get(crate::ide::extensions::get_mcp_servers)
                .put(crate::ide::extensions::put_mcp_servers),
        )
        .route(
            "/api/v1/mcp/servers/{id}/test",
            post(crate::ide::extensions::test_mcp_server),
        )
        .route("/api/v1/models", get(crate::ide::models::list_models))
        .route(
            "/api/v1/providers/config",
            get(crate::ide::providers::get_config).put(crate::ide::providers::put_config),
        )
        .route(
            "/api/v1/providers/import/sources",
            get(crate::ide::providers::get_import_sources),
        )
        .route(
            "/api/v1/providers/import",
            post(crate::ide::providers::import_provider_source),
        )
        .route(
            "/api/v1/models/refresh",
            post(crate::ide::models::refresh_models),
        )
        .route(
            "/api/v1/permissions/requests",
            get(crate::ide::permissions::list_requests),
        )
        .route(
            "/api/v1/permissions/{id}/approve",
            post(crate::ide::permissions::approve_request),
        )
        .route(
            "/api/v1/permissions/{id}/deny",
            post(crate::ide::permissions::deny_request),
        )
        .route(
            "/api/v1/permissions/grants",
            get(crate::ide::permissions::list_grants),
        )
        .route(
            "/api/v1/permissions/grants/{id}",
            delete(crate::ide::permissions::delete_grant),
        )
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Health & settings
// ---------------------------------------------------------------------------

/// Deep health check: database integrity, migration state, AI client, disk
/// writability and the kill switch. Returns `200` when every check passes and
/// `503` with the same JSON body (`ok: false`) otherwise.
async fn health(State(state): State<IdeState>) -> Response {
    let report = state
        .runtime
        .deep_health(state.runtime.store().as_ref(), &state.config.data_dir)
        .await;
    let body = json!({
        "ok": report.ok,
        "service": "routerai",
        "version": env!("CARGO_PKG_VERSION"),
        "schema_version": report.database.schema_version,
        "checks": {
            "database": report.database,
            "migrations": report.migrations,
            "ai_client": report.ai_client,
            "disk": report.disk,
            "kill_switch": report.kill_switch,
        },
        "metrics": Value::from(report.metrics),
        "uptime_secs": (Utc::now() - state.started_at).num_seconds().max(0),
        "checked_at": report.checked_at.to_rfc3339(),
    });
    let status = if report.ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (status, Json(body)).into_response()
}

/// Runtime metrics snapshot (runs, errors, tool latencies, active sessions,
/// active runs, SSE subscribers).
async fn metrics(State(state): State<IdeState>) -> Json<Value> {
    let mut snapshot = state.runtime.metrics_snapshot();
    snapshot.sse_subscribers = snapshot
        .sse_subscribers
        .saturating_add(state.runtime.events().subscriber_count() as u64);
    Json(json!({
        "metrics": Value::from(snapshot),
        "timestamp": Utc::now().to_rfc3339(),
    }))
}

async fn settings(State(state): State<IdeState>) -> Json<Value> {
    let cfg = &state.config;
    Json(json!({
        "data_dir": cfg.data_dir.display().to_string(),
        "workspace_root": cfg.workspace_root.as_ref().map(|p| p.display().to_string()),
        "max_concurrent_runs": cfg.max_concurrent_runs,
        "max_page_size": cfg.max_page_size,
        "default_model": cfg.default_model,
        "auth_enabled": cfg.auth_enabled,
        "allowed_origins": cfg.allowed_origins,
        "schema_version": cfg.schema_version,
        "event_retention_days": cfg.event_retention_days,
        "ephemeral_event_grace_secs": cfg.ephemeral_event_grace_secs,
        "event_cleanup_interval_secs": cfg.event_cleanup_interval_secs,
        "approval_timeout_secs": cfg.approval_timeout_secs,
        "drain_timeout_secs": cfg.drain_timeout().as_secs(),
        "backup_enabled": cfg.backup_enabled,
        "backup_dir": cfg.backup_dir.as_ref().map(|p| p.display().to_string()),
        "backup_interval_secs": cfg.backup_interval().as_secs(),
        "backup_retention": cfg.backup_retention(),
        "max_body_bytes": cfg.max_body_bytes(),
        // Effective limit: `0` when auth is disabled (the limiter is bypassed
        // because every browser client would otherwise share one address key).
        "run_rate_limit_max": effective_run_rate_limit(cfg),
        "run_rate_limit_window_secs": cfg.run_rate_limit_window().as_secs(),
        // Phase 6: external MCP servers (tokens redacted), their connection
        // status and the LSP servers wired to `diagnostics.lsp`. MCP servers
        // include both the operator env servers and the runtime-editable ones
        // stored in `mcp.json`.
        "mcp_servers": state
            .mcp_config
            .all()
            .await
            .iter()
            .map(|server| server.public_json())
            .collect::<Vec<_>>(),
        "mcp_statuses": state.runtime.mcp_statuses().await,
        "lsp_servers": cfg
            .lsp_servers
            .iter()
            .map(|(ext, server)| (ext.clone(), server.public_json()))
            .collect::<serde_json::Map<String, Value>>(),
    }))
}

// ---------------------------------------------------------------------------
// Plugin / skill enable flags (Phase 6)
// ---------------------------------------------------------------------------

/// Shared enable/disable helper: 404 when the resource does not exist,
/// lifecycle/registry errors mapped onto the API error envelope, and the
/// choice persisted so it survives a restart.
async fn set_plugin_enabled(
    state: &IdeState,
    id: &str,
    enabled: bool,
) -> Result<Json<Value>, ApiError> {
    if state.runtime.plugin_enabled(id).await.is_none() {
        return Err(ApiError::from(routerai::UnifiedError::new(
            routerai::ErrorCode::PluginNotFound,
            routerai::ErrorCategory::Runtime,
            routerai::ErrorSeverity::Warning,
            format!("plugin {id}"),
        )));
    }
    let enabled = state
        .runtime
        .set_plugin_enabled(id, enabled)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({
        "id": id,
        "enabled": enabled,
        "plugin": { "id": id, "enabled": enabled },
    })))
}

async fn set_skill_enabled(
    state: &IdeState,
    id: &str,
    enabled: bool,
) -> Result<Json<Value>, ApiError> {
    if state.runtime.skill_enabled(id).await.is_none() {
        return Err(ApiError::from(routerai::UnifiedError::new(
            routerai::ErrorCode::SkillNotFound,
            routerai::ErrorCategory::Runtime,
            routerai::ErrorSeverity::Warning,
            format!("skill {id}"),
        )));
    }
    let enabled = state
        .runtime
        .set_skill_enabled(id, enabled)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({
        "id": id,
        "enabled": enabled,
        "skill": { "id": id, "enabled": enabled },
    })))
}

async fn enable_plugin(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    set_plugin_enabled(&state, &id, true).await
}

async fn disable_plugin(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    set_plugin_enabled(&state, &id, false).await
}

async fn enable_skill(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    set_skill_enabled(&state, &id, true).await
}

async fn disable_skill(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    set_skill_enabled(&state, &id, false).await
}

// ---------------------------------------------------------------------------
// Auth (Console cookie bootstrap)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct LoginBody {
    token: String,
}

/// Exchange the local bearer token for an HttpOnly, SameSite=Strict session
/// cookie so the same-origin Web Console can call `/api/v1/*` from the browser.
async fn auth_login(
    State(state): State<IdeState>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<LoginBody>,
) -> Result<Response, ApiError> {
    if !state.config.auth_enabled {
        return Ok(Json(json!({ "ok": true, "auth_enabled": false })).into_response());
    }
    let Some(token) = state.auth.current_token() else {
        // Auth disabled: nothing to validate.
        return Ok(Json(json!({ "ok": true, "auth_enabled": false })).into_response());
    };
    if !crate::ide::auth::constant_time_eq(body.token.trim().as_bytes(), token.as_bytes()) {
        return Err(ApiError::unauthorized("invalid token"));
    }
    let mut response = Json(json!({ "ok": true, "auth_enabled": true })).into_response();
    let secure = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("https"))
        .unwrap_or(false);
    let cookie = format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000{}",
        if secure { "; Secure" } else { "" }
    );
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    Ok(response)
}

/// Rotate the local bearer token: generate a new 256-bit token, persist it to
/// `<data dir>/auth.token` atomically (0600) and swap the in-memory token so
/// the previous token is rejected immediately. Requires the current token.
async fn auth_rotate(State(state): State<IdeState>) -> Result<Response, ApiError> {
    if !state.config.auth_enabled || !state.auth.is_enabled() {
        return Err(ApiError::bad_request(
            "authentication is disabled; token rotation is not applicable",
        ));
    }
    let token = crate::ide::auth::generate_token().map_err(ApiError::internal)?;
    crate::ide::auth::write_token_file(&state.config.auth_token_path, &token)
        .await
        .map_err(ApiError::internal)?;
    state.auth.replace_token(Some(token.clone()));
    tracing::info!("auth token rotated");
    let mut response = Json(json!({
        "ok": true,
        "auth_enabled": true,
        "token": token,
        "auth_token_path": state.config.auth_token_path.display().to_string(),
    }))
    .into_response();
    // Never let shared caches retain a response carrying a fresh secret.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn auth_logout() -> Response {
    let mut response = Json(json!({ "ok": true })).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static("routerai_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0"),
    );
    response
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CreateProjectBody {
    #[serde(default)]
    name: Option<String>,
    root_path: String,
}

#[derive(Deserialize)]
struct UpdateProjectBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    root_path: Option<String>,
}

fn map_project_error(err: ProjectStoreError) -> ApiError {
    match err {
        ProjectStoreError::InvalidRoot(msg) => ApiError::bad_request(msg),
        ProjectStoreError::OutsideWorkspace(msg) => ApiError::forbidden(msg),
        ProjectStoreError::DuplicateRoot(_) | ProjectStoreError::NestedRoot(_) => {
            ApiError::bad_request(err.to_string())
        }
        ProjectStoreError::InvalidName => ApiError::bad_request("project name must not be empty"),
    }
}

/// Validate `raw` and return the canonical path string.
fn validate_root(state: &IdeState, raw: &str) -> Result<String, ApiError> {
    let guard = PathGuard::new(raw).map_err(|e| match e {
        PathGuardError::InvalidRoot(msg) => ApiError::bad_request(msg),
        other => ApiError::bad_request(other.to_string()),
    })?;
    if let Some(ws) = &state.config.workspace_root {
        let ws_guard = PathGuard::new(ws).map_err(|e| {
            ApiError::internal(format!("configured workspace_root is invalid: {e}"))
        })?;
        if !ws_guard.contains(guard.root()) {
            return Err(ApiError::forbidden(format!(
                "root {} is outside the configured workspace_root {}",
                guard.root().display(),
                ws_guard.root().display()
            )));
        }
    }
    Ok(guard.root().display().to_string())
}

fn default_project_name(root: &std::path::Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "project".to_string())
}

async fn check_project_overlap(
    state: &IdeState,
    root: &str,
    exclude: Option<&ProjectId>,
) -> Result<(), ApiError> {
    let guard = PathGuard::new(root).map_err(|e| ApiError::bad_request(e.to_string()))?;
    for existing in state
        .runtime
        .store()
        .list_projects()
        .await
        .map_err(ApiError::from)?
    {
        if exclude == Some(&existing.id) {
            continue;
        }
        let Ok(other) = PathGuard::new(&existing.root_path) else {
            // A previously registered root that no longer exists cannot
            // overlap with anything new; it is reported when accessed.
            continue;
        };
        if guard.root() == other.root() {
            return Err(map_project_error(ProjectStoreError::DuplicateRoot(
                root.to_string(),
            )));
        }
        if guard.overlaps(&other) {
            return Err(map_project_error(ProjectStoreError::NestedRoot(
                existing.id.to_string(),
            )));
        }
    }
    Ok(())
}

async fn list_projects(State(state): State<IdeState>) -> Result<Json<Value>, ApiError> {
    let projects = state
        .runtime
        .store()
        .list_projects()
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "projects": projects })))
}

async fn create_project(
    State(state): State<IdeState>,
    ApiJson(body): ApiJson<CreateProjectBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let root = validate_root(&state, &body.root_path)?;
    check_project_overlap(&state, &root, None).await?;
    let name = body
        .name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| default_project_name(std::path::Path::new(&root)));
    if name.is_empty() {
        return Err(map_project_error(ProjectStoreError::InvalidName));
    }
    let project = Project::new(name, root);
    state
        .runtime
        .store()
        .save_project(&project)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(json!(project))))
}

async fn get_project(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let project = state
        .runtime
        .store()
        .get_project(&ProjectId::from_string(id.clone()))
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::not_found(format!("project {id} not found")))?;
    Ok(Json(json!(project)))
}

async fn update_project(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(body): ApiJson<UpdateProjectBody>,
) -> Result<Json<Value>, ApiError> {
    let project_id = ProjectId::from_string(id.clone());
    let mut project = state
        .runtime
        .store()
        .get_project(&project_id)
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::not_found(format!("project {id} not found")))?;
    if let Some(name) = body.name {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(ApiError::bad_request("project name must not be empty"));
        }
        project.name = name;
    }
    if let Some(raw_root) = body.root_path {
        let root = validate_root(&state, &raw_root)?;
        check_project_overlap(&state, &root, Some(&project.id)).await?;
        project.root_path = root;
    }
    project.touch();
    state
        .runtime
        .store()
        .save_project(&project)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!(project)))
}

async fn delete_project(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let project_id = ProjectId::from_string(id.clone());
    let existing = state
        .runtime
        .store()
        .get_project(&project_id)
        .await
        .map_err(ApiError::from)?;
    if existing.is_none() {
        return Err(ApiError::not_found(format!("project {id} not found")));
    }
    state
        .runtime
        .store()
        .delete_project(&project_id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "deleted": true })))
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct SessionsQuery {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: Option<usize>,
}

#[derive(Deserialize)]
struct CreateSessionBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    model: Option<ModelRef>,
    #[serde(default)]
    agent_id: Option<String>,
}

#[derive(Deserialize)]
struct UpdateSessionBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    model: Option<ModelRef>,
    #[serde(default)]
    agent_id: Option<Option<String>>,
}

fn clamp_limit(limit: Option<usize>, max: usize) -> usize {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, max.max(1))
}

fn active_provider_ids(ai: &universal_ai::AiClient) -> Vec<String> {
    ai.provider_summaries()
        .into_iter()
        .map(|p| p.id.to_string())
        .collect()
}

/// Validate a model pair against the active provider registry and price sheet.
async fn validate_model(state: &IdeState, model: &ModelRef) -> Result<(), ApiError> {
    if !model.is_valid() {
        return Err(ApiError::bad_request(
            "model requires non-empty provider and model",
        ));
    }
    let Some(ai) = state.runtime.ai() else {
        return Err(ApiError::bad_request(
            "no AI provider is configured; cannot validate model",
        ));
    };
    let providers = active_provider_ids(ai);
    if !providers.iter().any(|p| p == &model.provider) {
        return Err(ApiError::bad_request(format!(
            "unknown or unconfigured provider: {}",
            model.provider
        )));
    }
    let provider_id = ProviderId::new(model.provider.clone());
    let model_id = ModelId::new(model.model.clone());
    let priced = ai
        .pricing()
        .get_price_sync(&provider_id, &model_id)
        .is_some();
    let known_model = ai
        .models()
        .list()
        .await
        .unwrap_or_default()
        .iter()
        .any(|m| m.provider == provider_id && m.id == model_id);
    if !priced && !known_model {
        return Err(ApiError::bad_request(format!(
            "unknown or unpriced model: {}/{}",
            model.provider, model.model
        )));
    }
    Ok(())
}

async fn resolve_model(
    state: &IdeState,
    requested: Option<ModelRef>,
) -> Result<ModelRef, ApiError> {
    if let Some(model) = requested {
        validate_model(state, &model).await?;
        return Ok(model);
    }
    if let Some(default) = &state.config.default_model {
        validate_model(state, default).await?;
        return Ok(default.clone());
    }
    // Fall back to the first priced model of a configured provider.
    let Some(ai) = state.runtime.ai() else {
        return Err(ApiError::bad_request(
            "no model specified and no AI provider is configured",
        ));
    };
    let providers = active_provider_ids(ai);
    for entry in &state.prices.prices {
        if providers.iter().any(|p| p == &entry.provider) {
            return Ok(ModelRef::new(entry.provider.clone(), entry.model.clone()));
        }
    }
    Err(ApiError::bad_request(
        "no model specified and no priced model is available",
    ))
}

async fn list_sessions(
    State(state): State<IdeState>,
    Query(q): Query<SessionsQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = clamp_limit(q.limit, state.config.max_page_size);
    let offset = q.offset.unwrap_or(0);
    let project_id = q.project_id.map(ProjectId::from_string);
    if let Some(pid) = &project_id {
        if state
            .runtime
            .store()
            .get_project(pid)
            .await
            .map_err(ApiError::from)?
            .is_none()
        {
            return Err(ApiError::not_found(format!("project {pid} not found")));
        }
    }
    let sessions = state
        .runtime
        .store()
        .list_sessions(project_id.as_ref(), limit, offset)
        .await
        .map_err(ApiError::from)?;
    let items: Vec<Value> = sessions.iter().map(session_json).collect();
    Ok(Json(json!({ "sessions": items })))
}

async fn create_session(
    State(state): State<IdeState>,
    ApiJson(body): ApiJson<CreateSessionBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let project_id = match body.project_id {
        Some(raw) => {
            let pid = ProjectId::from_string(raw.clone());
            if state
                .runtime
                .store()
                .get_project(&pid)
                .await
                .map_err(ApiError::from)?
                .is_none()
            {
                return Err(ApiError::not_found(format!("project {raw} not found")));
            }
            Some(pid)
        }
        None => None,
    };
    let model = resolve_model(&state, body.model).await?;
    let title = body
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| routerai::ide::session::DEFAULT_SESSION_TITLE.to_string());
    let session = Session::new(project_id, title, model, body.agent_id);
    state
        .runtime
        .store()
        .save_session(&session)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(session_json(&session))))
}

async fn get_session(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let session = load_session(&state, &id).await?;
    Ok(Json(session_json(&session)))
}

async fn load_session(state: &IdeState, id: &str) -> Result<Session, ApiError> {
    state
        .runtime
        .store()
        .get_session(&SessionId::from_string(id.to_string()))
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::not_found(format!("session {id} not found")))
}

async fn session_has_active_run(state: &IdeState, id: &str) -> Result<bool, ApiError> {
    let session_id = SessionId::from_string(id.to_string());
    if state
        .runtime
        .runs()
        .active_run_id_for_session(&session_id)
        .is_some()
    {
        return Ok(true);
    }
    // Indexed lookup (`idx_runs_session_id`); a parked
    // `waiting_for_permission` run also counts as active.
    let runs = state
        .runtime
        .store()
        .list_active_runs_for_session(&session_id)
        .await
        .map_err(ApiError::from)?;
    Ok(runs.iter().any(|run| {
        run.status == RunStatus::Pending
            || run.status == RunStatus::Running
            || run.status == RunStatus::WaitingForPermission
    }))
}

async fn update_session(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(body): ApiJson<UpdateSessionBody>,
) -> Result<Json<Value>, ApiError> {
    let mut session = load_session(&state, &id).await?;
    if let Some(title) = body.title {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err(ApiError::bad_request("title must not be empty"));
        }
        session.title = title;
    }
    if let Some(model) = body.model {
        validate_model(&state, &model).await?;
        if model != session.model && session_has_active_run(&state, &id).await? {
            return Err(ApiError::conflict(
                "cannot change the model while a run is active",
            ));
        }
        session.model = model;
    }
    if let Some(agent_id) = body.agent_id {
        session.agent_id = agent_id.filter(|a| !a.trim().is_empty());
    }
    session.touch();
    state
        .runtime
        .store()
        .save_session(&session)
        .await
        .map_err(ApiError::from)?;
    // Wake session SSE streams after the updated row is durable.
    state
        .runtime
        .emit_ide_event(
            "session.updated",
            Some(session.id.clone()),
            None,
            json!({
                "title": session.title,
                "status": session.status,
                "updated_at": session
                    .updated_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            }),
        )
        .await
        .map_err(ApiError::from)?;
    Ok(Json(session_json(&session)))
}

async fn delete_session(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let session = load_session(&state, &id).await?;
    state
        .runtime
        .store()
        .delete_session(&session.id)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "deleted": true })))
}

// ---------------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------------

/// Reject the request when the per-client run-start rate limit is exhausted.
/// Returns the 429 [`ApiError`] (the caller adds `Retry-After`).
fn enforce_run_rate_limit(state: &IdeState, headers: &HeaderMap) -> Result<(), (ApiError, u64)> {
    let decision = crate::ide::rate_limit::check_run_rate_limit(state, headers);
    if decision.allowed {
        Ok(())
    } else {
        tracing::warn!(
            retry_after_secs = decision.retry_after_secs,
            "run-start rate limit exceeded"
        );
        Err((
            ApiError::too_many_requests(format!(
                "run creation rate limit exceeded; retry after {} seconds",
                decision.retry_after_secs
            )),
            decision.retry_after_secs,
        ))
    }
}

fn rate_limit_response(error: ApiError, retry_after_secs: u64) -> Response {
    let mut response = error.into_response();
    if let Ok(value) = HeaderValue::from_str(&retry_after_secs.to_string()) {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

/// Axum handler used by the router: reads the optional peer address from the
/// connection info (present when the server runs with `ConnectInfo`).
async fn start_session_run_with_peer(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let mut state = state;
    if let Some(ConnectInfo(addr)) = request
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
    {
        state.peer_addr = Some(*addr);
    }
    // Rate-limit before parsing the body so an abusive client cannot spend
    // JSON decoding work on rejected requests.
    if let Err((error, retry_after)) = enforce_run_rate_limit(&state, &headers) {
        return rate_limit_response(error, retry_after);
    }
    let parsed = match <ApiJson<SessionRunRequest> as axum::extract::FromRequest<_>>::from_request(
        request, &state,
    )
    .await
    {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    match start_session_run(State(state), AxumPath(id), headers, parsed).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn start_session_run(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    ApiJson(mut body): ApiJson<SessionRunRequest>,
) -> Result<Response, ApiError> {
    if let Err((error, retry_after)) = enforce_run_rate_limit(&state, &headers) {
        return Ok(rate_limit_response(error, retry_after));
    }
    if state.runtime.runs().is_draining() {
        return Err(ApiError::service_unavailable(
            "server is shutting down and not accepting new runs",
        ));
    }
    let session = load_session(&state, &id).await?;
    if let Some(model) = &body.model {
        validate_model(&state, model).await?;
    }
    body.agent_id = body.agent_id.filter(|agent| !agent.trim().is_empty());
    let started = state
        .runtime
        .runs()
        .start_session_run(&state.runtime, session.id, body)
        .await
        .map_err(ApiError::from)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(started).map_err(|err| ApiError::internal(err.to_string()))?),
    )
        .into_response())
}

/// Axum handler used by the router (see [`start_session_run_with_peer`]).
async fn regenerate_session_with_peer(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    request: Request,
) -> Response {
    let mut state = state;
    if let Some(ConnectInfo(addr)) = request
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
    {
        state.peer_addr = Some(*addr);
    }
    if let Err((error, retry_after)) = enforce_run_rate_limit(&state, &headers) {
        return rate_limit_response(error, retry_after);
    }
    let parsed = match <ApiJson<RegenerateRequest> as axum::extract::FromRequest<_>>::from_request(
        request, &state,
    )
    .await
    {
        Ok(parsed) => parsed,
        Err(error) => return error.into_response(),
    };
    match regenerate_session(State(state), AxumPath(id), headers, parsed).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn regenerate_session(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    ApiJson(mut body): ApiJson<RegenerateRequest>,
) -> Result<Response, ApiError> {
    if let Err((error, retry_after)) = enforce_run_rate_limit(&state, &headers) {
        return Ok(rate_limit_response(error, retry_after));
    }
    if state.runtime.runs().is_draining() {
        return Err(ApiError::service_unavailable(
            "server is shutting down and not accepting new runs",
        ));
    }
    let session = load_session(&state, &id).await?;
    if let Some(model) = &body.model {
        validate_model(&state, model).await?;
    }
    body.agent_id = body.agent_id.filter(|agent| !agent.trim().is_empty());
    let started = state
        .runtime
        .runs()
        .start_regenerate(&state.runtime, session.id, body)
        .await
        .map_err(ApiError::from)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(started).map_err(|err| ApiError::internal(err.to_string()))?),
    )
        .into_response())
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct MessagesQuery {
    #[serde(default)]
    after_seq: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct AppendMessageBody {
    role: String,
    content: String,
    #[serde(default)]
    attachments: Option<Vec<Value>>,
}

async fn list_messages(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<MessagesQuery>,
) -> Result<Json<Value>, ApiError> {
    let session = load_session(&state, &id).await?;
    let limit = clamp_limit(q.limit, state.config.max_page_size);
    let after_seq = q.after_seq.unwrap_or(0).max(0);
    let messages = state
        .runtime
        .store()
        .list_messages(&session.id, after_seq, limit)
        .await
        .map_err(ApiError::from)?;
    let items: Vec<Value> = messages.iter().map(message_json).collect();
    Ok(Json(json!({ "messages": items })))
}

async fn append_message(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    ApiJson(body): ApiJson<AppendMessageBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let session = load_session(&state, &id).await?;
    let role = match body.role.as_str() {
        "user" => MessageRole::User,
        "system" => MessageRole::System,
        other => {
            return Err(ApiError::bad_request(format!(
                "role must be 'user' or 'system' here, got '{other}'"
            )))
        }
    };
    if body.content.trim().is_empty() {
        return Err(ApiError::bad_request("message content must not be empty"));
    }
    let mut message = Message::new(session.id.clone(), role, body.content, MessageStatus::Done);
    message.attachments = body.attachments.unwrap_or_default();
    state
        .runtime
        .store()
        .append_message(&mut message)
        .await
        .map_err(ApiError::from)?;
    Ok((StatusCode::CREATED, Json(message_json(&message))))
}

// ---------------------------------------------------------------------------
// Wire shapes (snake_case + Click-compatible camelCase timestamps)
// ---------------------------------------------------------------------------

fn session_json(session: &Session) -> Value {
    json!({
        "id": session.id,
        "project_id": session.project_id,
        "title": session.title,
        "model": session.model,
        "agent_id": session.agent_id,
        "status": session.status,
        "created_at": session.created_at.to_rfc3339(),
        "updated_at": session.updated_at.to_rfc3339(),
        "createdAt": session.created_at_ms(),
        "updatedAt": session.updated_at_ms(),
    })
}

fn message_json(message: &Message) -> Value {
    json!({
        "id": message.id,
        "session_id": message.session_id,
        "run_id": message.run_id,
        "seq": message.seq,
        "role": message.role,
        "content": message.content,
        "status": message.status,
        "model": message.model,
        "created_at": message.created_at.to_rfc3339(),
        "createdAt": message.created_at_ms(),
        "attachments": message.attachments,
        "toolCalls": message.tool_calls,
    })
}
