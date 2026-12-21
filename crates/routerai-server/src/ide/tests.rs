//! Integration tests for the Phase 1 IDE API surface.
//!
//! The tests build the same router/layers as `main.rs` (console API + IDE
//! routes + auth + error envelope + CORS) on top of a real `SqliteStore` in a
//! temporary data directory and drive it with `tower::ServiceExt::oneshot`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::Router;
use futures::StreamExt;
use routerai::ide::{IdeConfig, IdeEvent, ModelRef, Project, Session};
use routerai::{
    AgentId, AgentRun, Permissions, Plugin, PluginCallContext, PluginFactory, PluginManifest,
    PluginToolContribution, PluginToolHandler, RouterRuntime, RunId, RunStatus, SecurityPolicy,
    SessionId, SqliteStore, Store, UnifiedError,
};
use routerai_adapters::webhook::{HttpWebhookSink, WebhookSinkConfig};
use serde_json::{json, Value};
use tower::ServiceExt;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use universal_ai::{
    AddKeyRequest, AiClient, ModelCapabilities, ModelId, ModelInfo, ProviderId, SecretString,
};

use crate::api::AppState;
use crate::ide::routes::IdeState;
use crate::ide::{auth_middleware, error_envelope_middleware, AuthState};
use crate::pricing::PriceSheet;

pub(super) const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

pub(super) struct TestApp {
    pub(super) app: Router,
    pub(super) runtime: Arc<RouterRuntime>,
    pub(super) dir: PathBuf,
    pub(super) workspace: PathBuf,
    pub(super) project_dir: PathBuf,
    pub(super) shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl TestApp {
    /// Graceful-shutdown signal for SSE streams (mirrors `main.rs`).
    pub(super) fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) struct Harness {
    pub(super) dir: PathBuf,
    pub(super) workspace: PathBuf,
    pub(super) project_dir: PathBuf,
    pub(super) token: Option<String>,
    pub(super) workspace_root: Option<PathBuf>,
    pub(super) allowed_origins: Vec<String>,
    pub(super) default_model: Option<(&'static str, &'static str)>,
    pub(super) with_ai: bool,
    /// Provider to register a (never-contacted) key for; `None` leaves the AI
    /// client with zero configured providers.
    pub(super) provider: Option<&'static str>,
    pub(super) provider_base_url: Option<String>,
    pub(super) models: Vec<ModelInfo>,
    pub(super) custom_providers: Vec<Arc<dyn universal_ai::Provider>>,
    pub(super) max_concurrent_runs: Option<usize>,
    pub(super) auth_enabled: bool,
    pub(super) approval_timeout_secs: Option<u64>,
    pub(super) max_body_bytes: Option<usize>,
    pub(super) run_rate_limit_max: Option<u64>,
    pub(super) run_rate_limit_window_secs: Option<u64>,
    pub(super) drain_timeout_secs: Option<u64>,
    /// Phase 6: external MCP servers and LSP servers placed in the config
    /// (and, for MCP, connected into the runtime through the wiremock test
    /// endpoint when `build` is called).
    pub(super) mcp_servers: Vec<routerai_mcp::McpServerConfig>,
    /// When false the MCP servers are placed only in `IdeConfig` and are
    /// recorded on the runtime without connecting, so `/api/v1/settings`
    /// reports them as `"not connected"` / `"disabled"` without network I/O.
    pub(super) mcp_connect: bool,
    pub(super) mcp_test_endpoint: Option<String>,
    pub(super) lsp_servers: rtools::diagnostics::lsp::LspServerMap,
    /// Operator-managed providers/models JSON applied after the AI client is
    /// built (mirrors `main.rs` loading `providers.json`).
    pub(super) providers_config: Option<crate::providers_config::ProvidersConfig>,
    /// Home directory scanned for OpenCode / Cursor / Codex configs.
    pub(super) import_home: Option<PathBuf>,
    /// Skills directory discovered at startup (default `<data>/skills`).
    pub(super) skills_dir: Option<PathBuf>,
    /// Catalog HTTP base overrides `(host, base URL)` for wiremock tests.
    pub(super) catalog_overrides: Vec<(String, String)>,
    /// Runtime-editable MCP servers seeded into `mcp.json` at startup.
    pub(super) stored_mcp_servers: Vec<routerai_mcp::McpServerConfig>,
}

impl Harness {
    pub(super) fn new() -> Self {
        let raw = std::env::temp_dir().join(format!("routerai-ide-it-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&raw).unwrap();
        // Canonicalize like the server does at startup, so the configured
        // workspace root and the temp dir agree on symlinked temp locations
        // (e.g. `/var` → `/private/var` on macOS).
        let dir = std::fs::canonicalize(&raw).unwrap();
        let workspace = dir.join("workspace");
        let project_dir = workspace.join("demo-project");
        std::fs::create_dir_all(&project_dir).unwrap();
        Self {
            dir,
            workspace,
            project_dir,
            token: None,
            workspace_root: None,
            allowed_origins: Vec::new(),
            default_model: None,
            with_ai: true,
            provider: Some("deepseek"),
            provider_base_url: None,
            models: Vec::new(),
            custom_providers: Vec::new(),
            max_concurrent_runs: None,
            auth_enabled: false,
            approval_timeout_secs: None,
            max_body_bytes: None,
            run_rate_limit_max: None,
            run_rate_limit_window_secs: None,
            drain_timeout_secs: None,
            mcp_servers: Vec::new(),
            mcp_connect: true,
            mcp_test_endpoint: None,
            lsp_servers: Default::default(),
            providers_config: None,
            import_home: None,
            skills_dir: None,
            catalog_overrides: Vec::new(),
            stored_mcp_servers: Vec::new(),
        }
    }

    pub(super) async fn build(self) -> TestApp {
        let data = self.dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let db_path = data.join("routerai.db");
        let store = Arc::new(
            SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display()))
                .await
                .unwrap(),
        );

        let prices = Arc::new(test_prices());
        let ai = if self.with_ai {
            let ai = AiClient::builder().allow_empty_providers().build().unwrap();
            crate::pricing::apply_price_sheet(&ai, &prices).unwrap();
            if let Some(provider) = self.provider {
                let account = ai
                    .accounts()
                    .add_account(ProviderId::new(provider), "test")
                    .await
                    .unwrap();
                let info = ai
                    .keys()
                    .add_key(AddKeyRequest {
                        provider: ProviderId::new(provider),
                        account_id: account.id,
                        secret: SecretString::new("test-key-not-used".into()),
                        name: None,
                        base_url: self.provider_base_url.clone(),
                    })
                    .await
                    .unwrap();
                ai.sync_provider_from_key(&info, self.provider_base_url.as_deref())
                    .await
                    .unwrap();
                for model in &self.models {
                    ai.models().register(model.clone());
                }
            }
            for provider in &self.custom_providers {
                ai.register_provider(Arc::clone(provider));
            }
            if let Some(cfg) = &self.providers_config {
                cfg.apply(&ai).await;
            }
            Some(Arc::new(ai))
        } else {
            None
        };

        let mut builder = RouterRuntime::builder()
            .store(store.clone() as Arc<dyn Store>)
            .security_policy(SecurityPolicy::trusted())
            .plugin(
                PluginManifest::new("it.tools", "Integration tools", "1.0.0"),
                Arc::new(TestPluginFactory),
            )
            .autostart_plugins(true);
        if let Some(max) = self.max_concurrent_runs {
            builder = builder.max_concurrent_runs(max);
        }
        builder = builder
            .workspace_root(self.workspace_root.clone())
            .approval_timeout_secs(self.approval_timeout_secs.unwrap_or(300));
        if let Some(ai) = &ai {
            builder = builder.ai(Arc::clone(ai));
        }
        // Phase 6: MCP servers go through the real builder path (the security
        // policy still checks the configured URL before any I/O). When a test
        // endpoint is given, the wiremock server receives the HTTP traffic;
        // `mcp_connect == false` leaves the runtime without servers (the
        // settings view still shows the config) so no network I/O happens.
        if !self.mcp_servers.is_empty() {
            if self.mcp_connect {
                builder = builder.mcp_servers(self.mcp_servers.clone());
                if let Some(endpoint) = &self.mcp_test_endpoint {
                    for server in &self.mcp_servers {
                        let url = format!("{}/mcp", endpoint.trim_end_matches('/'));
                        builder = builder.mcp_test_endpoint(server.id.clone(), url);
                    }
                }
            } else {
                builder = builder.mcp_servers_without_connecting_for_test(self.mcp_servers.clone());
            }
        }
        let skills_dir = self
            .skills_dir
            .clone()
            .unwrap_or_else(|| data.join("skills"));
        std::fs::create_dir_all(&skills_dir).unwrap();
        builder = builder.discover_skills(skills_dir.clone());
        let runtime = Arc::new(builder.build().await.unwrap());
        let mcp_config_path = data.join("mcp.json");
        let stored_mcp_servers = if self.stored_mcp_servers.is_empty() {
            Vec::new()
        } else {
            let persisted: Vec<Value> = self
                .stored_mcp_servers
                .iter()
                .map(routerai_mcp::McpServerConfig::to_persisted_json)
                .collect();
            std::fs::write(
                &mcp_config_path,
                serde_json::to_string_pretty(&json!({ "servers": persisted })).unwrap(),
            )
            .unwrap();
            self.stored_mcp_servers.clone()
        };
        if let Some(endpoint) = &self.mcp_test_endpoint {
            if let Some(mcp) = runtime.mcp() {
                for server in &stored_mcp_servers {
                    let url = format!("{}/mcp", endpoint.trim_end_matches('/'));
                    mcp.set_test_endpoint(&server.id, url).await;
                }
            }
        }
        crate::ide::extensions::connect_stored_servers(&runtime, &stored_mcp_servers).await;
        let mcp_config = Arc::new(crate::ide::extensions::McpConfigState::new(
            mcp_config_path,
            self.mcp_servers.clone(),
            stored_mcp_servers,
        ));
        let mut catalog_http = crate::extensions_catalog::CatalogHttp::new();
        for (host, base) in &self.catalog_overrides {
            catalog_http = catalog_http.with_base_override(host, base.clone());
        }
        let catalog = Arc::new(crate::extensions_catalog::ExtensionsCatalog::with_http(
            catalog_http,
        ));
        let sink = Arc::new(
            HttpWebhookSink::new(runtime.sinks().clone(), WebhookSinkConfig::default()).unwrap(),
        );
        runtime.sinks().add_sink(sink).await;

        let mut ide_config = IdeConfig::new(&data);
        if let Some(root) = &self.workspace_root {
            ide_config = ide_config.with_workspace_root(root.clone());
        }
        if let Some((provider, model)) = self.default_model {
            ide_config = ide_config.with_default_model(provider, model);
        }
        ide_config.allowed_origins = self.allowed_origins.clone();
        ide_config.auth_enabled = self.auth_enabled;
        if let Some(max) = self.max_concurrent_runs {
            ide_config.max_concurrent_runs = max;
        }
        if let Some(timeout) = self.approval_timeout_secs {
            ide_config.approval_timeout_secs = timeout;
        }
        if let Some(limit) = self.max_body_bytes {
            ide_config.max_body_bytes = limit;
        }
        if let Some(limit) = self.run_rate_limit_max {
            ide_config.run_rate_limit_max = limit;
        }
        if let Some(window) = self.run_rate_limit_window_secs {
            ide_config.run_rate_limit_window_secs = window;
        }
        if let Some(timeout) = self.drain_timeout_secs {
            ide_config.drain_timeout_secs = timeout;
        }
        ide_config.mcp_servers = self.mcp_servers.clone();
        ide_config.lsp_servers = self.lsp_servers.clone();
        ide_config.schema_version = store.schema_version().await.unwrap();
        // Mirror `main.rs`: the token is loaded/created once at startup and
        // the middleware compares against that in-memory copy.
        ide_config.auth_token_path = data.join("auth.token");
        if self.auth_enabled && self.token.is_some() {
            std::fs::write(&ide_config.auth_token_path, format!("{TOKEN}\n")).unwrap();
        }

        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let auth_state = AuthState::new(if self.auth_enabled {
            self.token.clone()
        } else {
            None
        });
        let ide_state = IdeState {
            runtime: Arc::clone(&runtime),
            config: Arc::new(ide_config.clone()),
            prices: Arc::clone(&prices),
            started_at: chrono::Utc::now(),
            shutdown: shutdown_rx,
            auth: auth_state.clone(),
            rate_limiter: Arc::new(crate::ide::rate_limit::RunRateLimiter::new(
                crate::ide::routes::effective_run_rate_limit(&ide_config),
                ide_config.run_rate_limit_window(),
            )),
            peer_addr: None,
            providers: Arc::new(
                crate::ide::providers::ProviderConfigState::new(
                    data.join("providers.json"),
                    self.providers_config.clone().unwrap_or_default(),
                )
                .with_import_home(self.import_home.clone()),
            ),
            catalog,
            mcp_config,
            skills_dir,
        };
        let ide_router = crate::ide::routes::router(ide_state);
        let state = AppState {
            runtime: Arc::clone(&runtime),
            webhook_secret: None,
            credentials_path: data.join("credentials.json"),
            prices,
        };
        let api = crate::api::router(state).merge(ide_router);
        let cors = build_cors(&ide_config.allowed_origins);
        let app = api
            .layer(axum::extract::DefaultBodyLimit::max(
                ide_config.max_body_bytes(),
            ))
            .layer(axum::middleware::from_fn_with_state(
                auth_state,
                auth_middleware,
            ))
            .layer(axum::middleware::from_fn(error_envelope_middleware))
            .layer(cors)
            .layer(TraceLayer::new_for_http());
        TestApp {
            app,
            runtime,
            dir: self.dir,
            workspace: self.workspace,
            project_dir: self.project_dir,
            shutdown_tx,
        }
    }
}

/// Build a `TestApp` over an already-constructed runtime on `data` (same
/// router/layers as [`Harness::build`]), used to simulate a process restart
/// while keeping the real HTTP layer in front of the hydrated runtime.
pub(super) async fn build_test_app_over_runtime(
    runtime: Arc<RouterRuntime>,
    data: &std::path::Path,
) -> TestApp {
    let dir = data.parent().expect("data dir has a parent").to_path_buf();
    let workspace = dir.join("workspace");
    let project_dir = workspace.join("demo-project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let prices = Arc::new(test_prices());
    let mut ide_config = IdeConfig::new(data);
    ide_config.schema_version = runtime.store().schema_version().await.unwrap();
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let auth_state = AuthState::new(None);
    let skills_dir = data.join("skills");
    let _ = std::fs::create_dir_all(&skills_dir);
    let stored_mcp_servers =
        crate::ide::extensions::load_mcp_config(&data.join("mcp.json"))
            .await
            .unwrap_or_default();
    let ide_state = IdeState {
        runtime: Arc::clone(&runtime),
        config: Arc::new(ide_config.clone()),
        prices: Arc::clone(&prices),
        started_at: chrono::Utc::now(),
        shutdown: shutdown_rx,
        auth: auth_state.clone(),
        rate_limiter: Arc::new(crate::ide::rate_limit::RunRateLimiter::new(
            crate::ide::routes::effective_run_rate_limit(&ide_config),
            ide_config.run_rate_limit_window(),
        )),
        peer_addr: None,
        providers: Arc::new(crate::ide::providers::ProviderConfigState::new(
            data.join("providers.json"),
            std::fs::read_to_string(data.join("providers.json"))
                .ok()
                .and_then(|text| crate::providers_config::ProvidersConfig::parse(&text).ok())
                .unwrap_or_default(),
        )),
        catalog: Arc::new(crate::extensions_catalog::ExtensionsCatalog::new()),
        mcp_config: Arc::new(crate::ide::extensions::McpConfigState::new(
            data.join("mcp.json"),
            Vec::new(),
            stored_mcp_servers,
        )),
        skills_dir,
    };
    let ide_router = crate::ide::routes::router(ide_state);
    let state = AppState {
        runtime: Arc::clone(&runtime),
        webhook_secret: None,
        credentials_path: data.join("credentials.json"),
        prices,
    };
    let api = crate::api::router(state).merge(ide_router);
    let cors = build_cors(&ide_config.allowed_origins);
    let app = api
        .layer(axum::extract::DefaultBodyLimit::max(
            ide_config.max_body_bytes(),
        ))
        .layer(axum::middleware::from_fn_with_state(
            auth_state,
            auth_middleware,
        ))
        .layer(axum::middleware::from_fn(error_envelope_middleware))
        .layer(cors)
        .layer(TraceLayer::new_for_http());
    TestApp {
        app,
        runtime,
        dir,
        workspace,
        project_dir,
        shutdown_tx,
    }
}

/// A price sheet with two DeepSeek models so session model validation has
/// known/priced pairs (and a known-unpriced pair for negative tests).
fn test_prices() -> PriceSheet {
    let text = r#"
[[price]]
provider = "deepseek"
model = "deepseek-chat"
input_per_million = "0.27"
output_per_million = "1.10"
source = "test"
as_of = "2026-01-01"

[[price]]
provider = "deepseek"
model = "deepseek-reasoner"
input_per_million = "0.55"
output_per_million = "2.19"
source = "test"
as_of = "2026-01-01"
"#;
    crate::pricing::parse_price_sheet(text, chrono::Utc::now().date_naive()).unwrap()
}

/// Mirror of `main::cors_layer` (kept small and explicit for tests).
fn build_cors(allowed_origins: &[String]) -> CorsLayer {
    use axum::http::{HeaderValue, Method};
    let origins: Vec<HeaderValue> = allowed_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    let mut layer = CorsLayer::new()
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::ACCEPT])
        .max_age(std::time::Duration::from_secs(600));
    if !origins.is_empty() {
        layer = layer.allow_origin(origins);
    }
    layer
}

struct EchoTool;

#[async_trait]
impl PluginToolHandler for EchoTool {
    async fn call(&self, _ctx: &PluginCallContext, input: Value) -> Result<Value, UnifiedError> {
        Ok(json!({ "plugin_echo": input }))
    }
}

struct TestPlugin {
    manifest: PluginManifest,
}

#[async_trait]
impl Plugin for TestPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn tools(&self) -> Vec<PluginToolContribution> {
        vec![PluginToolContribution {
            id: "it.echo".into(),
            name: "Integration echo".into(),
            description: "Echo input from a plugin".into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            permissions: Permissions::none(),
            handler: Arc::new(EchoTool),
        }]
    }
}

pub(super) struct TestPluginFactory;

#[async_trait]
impl PluginFactory for TestPluginFactory {
    async fn create(&self, manifest: Arc<PluginManifest>) -> Result<Box<dyn Plugin>, UnifiedError> {
        Ok(Box::new(TestPlugin {
            manifest: (*manifest).clone(),
        }))
    }
}

impl TestApp {
    pub(super) async fn request(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, axum::http::HeaderMap, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let body = match body {
            Some(v) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let json = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({ "_raw": String::from_utf8_lossy(&bytes).to_string() }));
        (status, headers, json)
    }

    pub(super) async fn auth(
        &self,
        method: Method,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let auth = format!("Bearer {TOKEN}");
        let (status, _, json) = self
            .request(method, uri, body, &[("authorization", &auth)])
            .await;
        (status, json)
    }
}

pub(super) fn assert_envelope(body: &Value, code: &str) {
    let err = body
        .get("error")
        .unwrap_or_else(|| panic!("missing error envelope: {body}"));
    assert_eq!(err["code"], code, "envelope: {body}");
    assert!(err["message"].as_str().is_some_and(|m| !m.is_empty()));
    assert!(err.get("id").is_some());
    assert!(err.get("timestamp").is_some());
}

// ---------------------------------------------------------------------------
// Authentication
// ---------------------------------------------------------------------------

#[tokio::test]
async fn auth_rejects_missing_or_wrong_token_and_accepts_bearer_and_cookie() {
    let mut h = Harness::new();
    h.auth_enabled = true;
    h.token = Some(TOKEN.to_string());
    let app = h.build().await;

    // Public health endpoint needs no token.
    let (status, _, body) = app.request(Method::GET, "/health", None, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert_eq!(body["service"], "routerai");
    assert!(body.get("version").is_some());
    assert!(body.get("schema_version").is_some());

    // API without token → 401 with unified envelope and WWW-Authenticate.
    let (status, headers, body) = app
        .request(Method::GET, "/api/v1/projects", None, &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());

    // Wrong token → 401.
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[("authorization", "Bearer wrong-token")],
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");

    // Bearer token → 200.
    let (status, body) = app.auth(Method::GET, "/api/v1/projects", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["projects"], json!([]));

    // Login with the wrong token → 401; with the right token → cookie.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "token": "nope" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");
    let (status, headers, body) = app
        .request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "token": TOKEN })),
            &[("authorization", &format!("Bearer {TOKEN}"))],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["auth_enabled"], true);
    let cookie = headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(cookie.contains("routerai_session="));
    assert!(cookie.contains("HttpOnly"));
    assert!(cookie.contains("SameSite=Strict"));

    // The session cookie alone authenticates subsequent requests.
    let cookie_pair = cookie.split(';').next().unwrap().to_string();
    let (status, _, body) = app
        .request(
            Method::GET,
            "/api/v1/projects",
            None,
            &[("cookie", cookie_pair.as_str())],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["projects"], json!([]));
}

#[tokio::test]
async fn auth_disabled_allows_requests_without_token() {
    // Default local-client mode: no token is configured and requests work.
    let app = Harness::new().build().await;
    let (status, _, body) = app
        .request(Method::GET, "/api/v1/projects", None, &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["projects"], json!([]));
    let (status, _, body) = app
        .request(
            Method::POST,
            "/api/v1/auth/login",
            Some(json!({ "token": "anything" })),
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["auth_enabled"], false);
    let (status, body) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["auth_enabled"], false);
    assert_eq!(body["run_rate_limit_max"], 0);
}

// ---------------------------------------------------------------------------
// Error envelope & routing
// ---------------------------------------------------------------------------

#[tokio::test]
async fn unknown_routes_and_bad_json_use_the_error_envelope() {
    let app = Harness::new().build().await;

    // Unknown API path → 404 envelope.
    let (status, body) = app.auth(Method::GET, "/api/v1/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");

    // Wrong method on a known path → 405 envelope.
    let (status, body) = app.auth(Method::DELETE, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // Malformed JSON body → 400 envelope.
    let response = app
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/projects")
                .header("authorization", format!("Bearer {TOKEN}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{not json"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_envelope(&body, "CONFIGURATION_INVALID");
}

#[tokio::test]
async fn health_and_settings_are_consistent() {
    let app = Harness::new().build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/health", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"], true);
    assert_eq!(body["schema_version"], 5);
    assert_eq!(body["checks"]["database"]["ok"], true);
    assert_eq!(body["checks"]["ai_client"]["ok"], true);
    assert_eq!(body["checks"]["kill_switch"], false);

    let (status, body) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["auth_enabled"], false);
    assert_eq!(body["schema_version"], 5);
    assert_eq!(body["max_page_size"], 200);
    assert_eq!(body["max_concurrent_runs"], 4);
    assert_eq!(body["event_retention_days"], 30);
    assert_eq!(body["ephemeral_event_grace_secs"], 3600);
    assert_eq!(body["event_cleanup_interval_secs"], 3600);
}

// ---------------------------------------------------------------------------
// Projects
// ---------------------------------------------------------------------------

#[tokio::test]
async fn project_root_validation_rejects_traversal_symlink_escape_and_duplicates() {
    let mut h = Harness::new();
    h.workspace_root = Some(h.workspace.clone());
    let app = h.build().await;
    let root = app.project_dir.display().to_string();

    // Create.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": root })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let project_id = body["id"].as_str().unwrap().to_string();
    assert!(project_id.starts_with("prj_"));
    assert_eq!(body["name"], "demo-project");
    assert_eq!(body["root_path"], root);

    // List / get / patch / delete roundtrip.
    let (status, body) = app.auth(Method::GET, "/api/v1/projects", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["projects"].as_array().unwrap().len(), 1);
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/projects/{project_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], project_id);
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/projects/{project_id}"),
            Some(json!({ "name": "Renamed" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Renamed");
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/projects/{project_id}"),
            Some(json!({ "name": "  " })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // Duplicate canonical root (also via a path with `..`).
    let dotdot = format!("{}/../demo-project", app.project_dir.display());
    for raw in [root.clone(), dotdot] {
        let (status, body) = app
            .auth(
                Method::POST,
                "/api/v1/projects",
                Some(json!({ "root_path": raw })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{raw}: {body}");
        assert_envelope(&body, "CONFIGURATION_INVALID");
    }

    // Nested root (a subdirectory of a registered project).
    let nested = app.project_dir.join("sub");
    std::fs::create_dir_all(&nested).unwrap();
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": nested.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // Traversal out of the workspace root: `<project>/../..` resolves to the
    // parent of the workspace root, which exists and is outside → forbidden.
    let outside = app.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let traversal = format!("{}/../..", app.project_dir.display());
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": traversal })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_envelope(&body, "ACCESS_DENIED");

    // A real directory outside the workspace is forbidden as well.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": outside.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_envelope(&body, "ACCESS_DENIED");

    // A `..` path that does not exist on disk is rejected as an invalid root
    // (PathGuard canonicalizes the root itself, so no lexical escape gets through).
    let dangling = format!("{}/../missing-outside", app.project_dir.display());
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": dangling })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // Symlink inside the workspace pointing outside → forbidden.
    #[cfg(unix)]
    {
        let link = app.workspace.join("escape-link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let (status, body) = app
            .auth(
                Method::POST,
                "/api/v1/projects",
                Some(json!({ "root_path": link.display().to_string() })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_envelope(&body, "ACCESS_DENIED");
    }

    // Missing directory, file instead of directory and filesystem root.
    let missing = app.workspace.join("does-not-exist");
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": missing.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let file = app.workspace.join("file.txt");
    std::fs::write(&file, "x").unwrap();
    let (status, _) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": file.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let fs_root = if cfg!(windows) { "C:\\" } else { "/" };
    let (status, _) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": fs_root })),
        )
        .await;
    assert!(status.is_client_error(), "{status}");

    // Delete; a second delete is 404 with the envelope.
    let (status, body) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/projects/{project_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["deleted"], true);
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/projects/{project_id}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");
}

#[tokio::test]
async fn project_without_workspace_root_accepts_any_valid_directory() {
    let app = Harness::new().build().await;
    let root = app.project_dir.display().to_string();
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": root })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn fs_dirs_lists_workspace_folders_and_rejects_escapes() {
    let mut h = Harness::new();
    h.workspace_root = Some(h.workspace.clone());
    let app = h.build().await;

    // Fixture: demo-project (to be registered), alpha/alpha-beta (nested),
    // hidden + secret dirs, a file, a symlink outside the workspace.
    let alpha = app.workspace.join("alpha");
    let alpha_beta = alpha.join("alpha-beta");
    std::fs::create_dir_all(&alpha_beta).unwrap();
    std::fs::create_dir_all(app.workspace.join(".hidden")).unwrap();
    std::fs::create_dir_all(app.workspace.join(".ssh")).unwrap();
    std::fs::write(app.workspace.join("notes.txt"), "x").unwrap();
    let outside = app.dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, app.workspace.join("escape-link")).unwrap();

    // Register demo-project so the listing marks it as a project.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": app.project_dir.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // Workspace root listing.
    let (status, body) = app.auth(Method::GET, "/api/v1/fs/dirs", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], "");
    assert_eq!(body["parent"], Value::Null);
    assert_eq!(body["can_select"], false);
    assert_eq!(body["workspace"]["path"], "");
    assert!(body["workspace"]["name"]
        .as_str()
        .is_some_and(|n| !n.is_empty()));
    let names: Vec<&str> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "demo-project"]);
    let alpha_entry = &body["entries"][0];
    assert_eq!(alpha_entry["path"], "alpha");
    assert_eq!(alpha_entry["selectable"], true);
    assert_eq!(alpha_entry["is_project"], false);
    assert_eq!(alpha_entry["nested"], false);
    let project_entry = &body["entries"][1];
    assert_eq!(project_entry["path"], "demo-project");
    assert_eq!(project_entry["is_project"], true);
    assert_eq!(project_entry["selectable"], false);

    // Subdirectory listing: parent link, nested subfolder flagged.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=alpha", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["path"], "alpha");
    assert_eq!(body["name"], "alpha");
    assert_eq!(body["parent"], "");
    assert_eq!(body["can_select"], true);
    let entries = body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "alpha-beta");
    assert_eq!(entries[0]["path"], "alpha/alpha-beta");

    // A registered project folder: not selectable, reports the project.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=demo-project", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["can_select"], false);
    assert_eq!(body["parent"], "");
    assert_eq!(body["project"]["name"], "demo-project");
    assert_eq!(body["entries"], json!([]));

    // A folder nested inside a project: listed, not selectable.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=alpha", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["workspace"]["root_path"], app.workspace.display().to_string());
    assert_eq!(body["entries"][0]["selectable"], true);
    // Register alpha, then its subfolder becomes nested/not selectable.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": alpha.display().to_string() })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=alpha/alpha-beta", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["parent"], "alpha");
    assert_eq!(body["can_select"], false);
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=alpha", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["can_select"], false);
    assert_eq!(body["entries"][0]["nested"], true);
    assert_eq!(body["entries"][0]["selectable"], false);
    let (status, body) = app
        .auth(Method::DELETE, &format!("/api/v1/projects/{}", body["project"]["id"].as_str().unwrap()), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Traversal outside the workspace → 403.
    for raw in ["..", "../outside", "alpha/../../outside", "/etc"] {
        let (status, body) = app
            .auth(Method::GET, &format!("/api/v1/fs/dirs?path={raw}"), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{raw}: {body}");
        assert_envelope(&body, "ACCESS_DENIED");
    }
    // A symlink pointing outside is rejected as a target and never listed.
    #[cfg(unix)]
    {
        let (status, body) = app
            .auth(Method::GET, "/api/v1/fs/dirs?path=escape-link", None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_envelope(&body, "ACCESS_DENIED");
    }

    // Missing directory → 404, a file → 400.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=missing", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_envelope(&body, "NOT_FOUND");
    let (status, body) = app
        .auth(Method::GET, "/api/v1/fs/dirs?path=notes.txt", None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
}

#[tokio::test]
async fn fs_dirs_requires_a_configured_workspace_root() {
    let h = Harness::new();
    let app = h.build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/fs/dirs", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
}

// ---------------------------------------------------------------------------
// Sessions & messages
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_and_message_lifecycle() {
    let mut h = Harness::new();
    h.default_model = Some(("deepseek", "deepseek-chat"));
    let app = h.build().await;

    // Session creation needs a valid model: unknown provider / model → 400.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "model": { "provider": "nope", "model": "x" } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "model": { "provider": "deepseek", "model": "unknown-model" } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "model": { "provider": "deepseek", "model": "" } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Register a project and create a session bound to it using the default model.
    let root = app.project_dir.display().to_string();
    let (status, project) = app
        .auth(
            Method::POST,
            "/api/v1/projects",
            Some(json!({ "root_path": root })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let project_id = project["id"].as_str().unwrap().to_string();

    let (status, session) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "project_id": project_id })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let session_id = session["id"].as_str().unwrap().to_string();
    assert!(session_id.starts_with("ses_"));
    assert_eq!(session["title"], "Новый чат");
    assert_eq!(session["model"]["provider"], "deepseek");
    assert_eq!(session["model"]["model"], "deepseek-chat");
    assert_eq!(session["model"]["context_level"], "default");
    assert_eq!(session["status"], "idle");
    assert!(session["createdAt"].as_i64().is_some());
    assert!(session["updatedAt"].as_i64().is_some());
    assert!(session["created_at"].as_str().is_some());

    // Unknown project → 404.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/sessions",
            Some(json!({ "project_id": "prj_missing" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");

    // List filtered by project.
    let (status, body) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions?project_id={project_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sessions"].as_array().unwrap().len(), 1);
    let (status, body) = app
        .auth(Method::GET, "/api/v1/sessions?project_id=prj_missing", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");

    // Rename.
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "title": "  My chat  " })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["title"], "My chat");

    // Messages: role validation, empty content, seq and title derivation.
    let messages_uri = format!("/api/v1/sessions/{session_id}/messages");
    let (status, body) = app
        .auth(
            Method::POST,
            &messages_uri,
            Some(json!({ "role": "assistant", "content": "nope" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_envelope(&body, "CONFIGURATION_INVALID");
    let (status, body) = app
        .auth(
            Method::POST,
            &messages_uri,
            Some(json!({ "role": "user", "content": "   " })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_envelope(&body, "CONFIGURATION_INVALID");

    let (status, first) = app
        .auth(
            Method::POST,
            &messages_uri,
            Some(json!({ "role": "user", "content": "Hello there" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["seq"], 1);
    assert_eq!(first["role"], "user");
    assert_eq!(first["status"], "done");
    assert!(first["id"].as_str().unwrap().starts_with("msg_"));
    assert_eq!(first["session_id"], session_id);
    assert!(first["createdAt"].as_i64().is_some());

    let (status, second) = app
        .auth(
            Method::POST,
            &messages_uri,
            Some(json!({ "role": "system", "content": "Be concise" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(second["seq"], 2);

    // Listing with after_seq and limit.
    let (status, body) = app.auth(Method::GET, &messages_uri, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(body["messages"][0]["content"], "Hello there");
    let (status, body) = app
        .auth(Method::GET, &format!("{messages_uri}?after_seq=1"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(body["messages"][0]["seq"], 2);
    let (status, body) = app
        .auth(Method::GET, &format!("{messages_uri}?limit=1"), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);

    // An untitled session gets its title from the first user message.
    let (status, untitled) = app
        .auth(Method::POST, "/api/v1/sessions", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{untitled}");
    let untitled_id = untitled["id"].as_str().unwrap().to_string();
    let (status, _) = app
        .auth(
            Method::POST,
            &format!("/api/v1/sessions/{untitled_id}/messages"),
            Some(json!({ "role": "user", "content": "  Derive   the title please  " })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{untitled_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["title"], "Derive the title please");

    // Messages of an unknown session → 404 envelope.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/sessions/ses_missing/messages", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");

    // Deleting the project cascades to sessions and their messages.
    let (status, _) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/projects/{project_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = app
        .auth(Method::GET, &format!("/api/v1/sessions/{session_id}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");
    let (status, _) = app.auth(Method::GET, &messages_uri, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The unbound session survives and can be deleted.
    let (status, _) = app
        .auth(
            Method::GET,
            &format!("/api/v1/sessions/{untitled_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = app
        .auth(
            Method::DELETE,
            &format!("/api/v1/sessions/{untitled_id}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn changing_model_is_rejected_while_a_run_is_active() {
    let mut h = Harness::new();
    h.default_model = Some(("deepseek", "deepseek-chat"));
    let app = h.build().await;

    // Two priced models on the configured provider.
    let (status, session) = app
        .auth(Method::POST, "/api/v1/sessions", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{session}");
    let session_id = session["id"].as_str().unwrap().to_string();

    // Changing to another unknown model fails validation first.
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "model": { "provider": "deepseek", "model": "nope" } })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Same model is a no-op and allowed.
    let (status, _) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "model": { "provider": "deepseek", "model": "deepseek-chat" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Switching to another priced model is allowed while the session is idle.
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "model": { "provider": "deepseek", "model": "deepseek-reasoner" } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["model"]["model"], "deepseek-reasoner");

    // Seed an active (pending) run bound to this session; a model change now
    // is rejected with 409 CONFLICT while a title rename still works.
    let mut run = routerai::AgentRun::new(
        routerai::AgentId::new(),
        json!({ "session_id": session_id }),
        None,
    );
    run.status = routerai::RunStatus::Running;
    let store = app.runtime.store();
    store.save_run(&run).await.unwrap();

    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "model": { "provider": "deepseek", "model": "deepseek-chat" } })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_envelope(&body, "CONFLICT");
    let (status, body) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{session_id}"),
            Some(json!({ "title": "Renamed while running" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["model"]["model"], "deepseek-reasoner");
}

#[tokio::test]
async fn startup_hydration_fails_interrupted_runs_beyond_the_first_page() {
    // 520 stale pending runs: more than the legacy `list_runs(500)` window.
    // Hydration must fail every one of them, and a fresh RouterRuntime built
    // over the same database must see them as failed, not stuck in pending.
    let dir = std::env::temp_dir().join(format!("routerai-hydrate-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(
        SqliteStore::connect(&format!(
            "sqlite://{}?mode=rwc",
            dir.join("routerai.db").display()
        ))
        .await
        .unwrap(),
    );
    let mut ids = Vec::new();
    for _ in 0..520 {
        let mut run = routerai::AgentRun::new(
            routerai::AgentId::new(),
            json!({ "session_id": "ses_x" }),
            None,
        );
        run.status = routerai::RunStatus::Pending;
        store.save_run(&run).await.unwrap();
        ids.push(run.id);
    }
    // Building the runtime runs `hydrate_from_store`.
    let runtime = RouterRuntime::builder()
        .store(store.clone() as Arc<dyn Store>)
        .security_policy(SecurityPolicy::trusted())
        .build()
        .await
        .unwrap();
    let runs = runtime.store().list_runs(1000).await.unwrap();
    assert_eq!(runs.len(), 520);
    assert!(
        runs.iter().all(|r| r.status == routerai::RunStatus::Failed),
        "every interrupted run must be marked failed"
    );
    assert!(
        runs.iter().all(|r| r
            .error
            .as_ref()
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            == Some("interrupted by process restart")),
        "interrupted runs carry the restart reason"
    );
    assert!(ids.len() == 520);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Tools endpoint includes plugin tools
// ---------------------------------------------------------------------------

#[tokio::test]
async fn tools_endpoint_lists_static_and_plugin_tools() {
    let app = Harness::new().build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/tools", None).await;
    assert_eq!(status, StatusCode::OK);
    let tools = body["tools"].as_array().unwrap();
    let ids: Vec<&str> = tools.iter().filter_map(|t| t["id"].as_str()).collect();
    assert!(ids.contains(&"it.echo"), "plugin tool listed: {ids:?}");
    assert!(ids.len() >= 2, "static tools listed too: {ids:?}");
}

// ---------------------------------------------------------------------------
// CORS
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cors_only_allows_configured_origins() {
    let mut h = Harness::new();
    h.allowed_origins = vec!["http://localhost:5173".to_string()];
    let app = h.build().await;

    // Preflight from an allowed origin.
    let response = app
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/projects")
                .header("origin", "http://localhost:5173")
                .header("access-control-request-method", "GET")
                .header("access-control-request-headers", "authorization")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://localhost:5173")
    );

    // Preflight from an unlisted origin gets no allow-origin header.
    let response = app
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/projects")
                .header("origin", "http://evil.example")
                .header("access-control-request-method", "GET")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(response
        .headers()
        .get("access-control-allow-origin")
        .is_none());

    // Default config: no cross-origin header even for localhost.
    let app = Harness::new().build().await;
    let response = app
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/health")
                .header("origin", "http://localhost:5173")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(response
        .headers()
        .get("access-control-allow-origin")
        .is_none());
}

// ---------------------------------------------------------------------------
// Store directly
// ---------------------------------------------------------------------------

#[tokio::test]
async fn store_project_upsert_does_not_replace_conflicting_root() {
    let dir = std::env::temp_dir().join(format!("routerai-store-it-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = SqliteStore::connect(&format!(
        "sqlite://{}?mode=rwc",
        dir.join("routerai.db").display()
    ))
    .await
    .unwrap();
    let first = Project::new("one", "/tmp/root-one");
    store.save_project(&first).await.unwrap();
    // Same id, updated name: upsert works.
    let mut same = first.clone();
    same.name = "one-renamed".into();
    store.save_project(&same).await.unwrap();
    assert_eq!(
        store.get_project(&first.id).await.unwrap().unwrap().name,
        "one-renamed"
    );
    // Different id, same root: rejected and the original row stays.
    let conflict = Project::new("two", "/tmp/root-one");
    assert!(store.save_project(&conflict).await.is_err());
    assert_eq!(store.list_projects().await.unwrap().len(), 1);
    assert!(store.get_project(&conflict.id).await.unwrap().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Phase 2 helpers: SSE reader and fixtures
// ---------------------------------------------------------------------------

type ByteStream =
    std::pin::Pin<Box<dyn futures::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Send>>;

#[derive(Debug)]
pub(super) struct SseBlock {
    pub(super) id: Option<String>,
    pub(super) event: Option<String>,
    pub(super) retry: Option<String>,
    pub(super) data: Option<String>,
}

impl SseBlock {
    pub(super) fn json(&self) -> Value {
        let raw = self
            .data
            .as_deref()
            .unwrap_or_else(|| panic!("SSE block has no data: {self:?}"));
        serde_json::from_str(raw)
            .unwrap_or_else(|err| panic!("SSE data is not JSON ({err}): {raw:?}"))
    }
}

/// Parse one SSE block; returns `None` for comment-only keep-alives.
pub(super) fn parse_sse_block(text: &str) -> Option<SseBlock> {
    let mut block = SseBlock {
        id: None,
        event: None,
        retry: None,
        data: None,
    };
    let mut is_comment = true;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(':') {
            continue;
        }
        let (field, value) = line
            .split_once(':')
            .unwrap_or_else(|| panic!("malformed SSE line: {line:?}"));
        let value = value.strip_prefix(' ').unwrap_or(value);
        is_comment = false;
        match field {
            "id" => block.id = Some(value.to_string()),
            "event" => block.event = Some(value.to_string()),
            "retry" => block.retry = Some(value.to_string()),
            "data" => {
                block.data = Some(match block.data.take() {
                    Some(mut prev) => {
                        prev.push('\n');
                        prev.push_str(value);
                        prev
                    }
                    None => value.to_string(),
                });
            }
            other => panic!("unexpected SSE field {other:?} in block {text:?}"),
        }
    }
    if is_comment {
        None
    } else {
        Some(block)
    }
}

pub(super) struct SseReader {
    pub(super) stream: ByteStream,
    pub(super) buf: String,
}

impl SseReader {
    pub(super) fn new(response: axum::response::Response) -> Self {
        Self {
            stream: Box::pin(response.into_body().into_data_stream()),
            buf: String::new(),
        }
    }

    pub(super) async fn next_block(&mut self) -> Option<SseBlock> {
        loop {
            if let Some(pos) = self.buf.find("\n\n") {
                let raw: String = self.buf.drain(..pos + 2).collect();
                if let Some(block) = parse_sse_block(&raw) {
                    return Some(block);
                }
                continue;
            }
            match self.stream.next().await {
                Some(Ok(bytes)) => self.buf.push_str(&String::from_utf8_lossy(&bytes)),
                Some(Err(err)) => panic!("SSE body stream error: {err}"),
                None => {
                    let raw = std::mem::take(&mut self.buf);
                    return parse_sse_block(&raw);
                }
            }
        }
    }

    pub(super) async fn next_event(&mut self, timeout: Duration) -> Option<SseBlock> {
        tokio::time::timeout(timeout, self.next_block())
            .await
            .unwrap_or_else(|_| panic!("timed out after {timeout:?} waiting for an SSE event"))
    }

    pub(super) async fn expect_end(&mut self, timeout: Duration) {
        let block = tokio::time::timeout(timeout, self.next_block())
            .await
            .unwrap_or_else(|_| panic!("SSE stream did not close within {timeout:?}"));
        assert!(block.is_none(), "expected SSE stream to end, got {block:?}");
    }

    pub(super) async fn assert_no_event(&mut self, window: Duration) {
        match tokio::time::timeout(window, self.next_block()).await {
            Err(_) => {}
            Ok(other) => panic!("expected no SSE event for {window:?}, got {other:?}"),
        }
    }
}

pub(super) async fn read_n(sse: &mut SseReader, n: usize) -> Vec<SseBlock> {
    let mut out = Vec::with_capacity(n);
    for idx in 0..n {
        out.push(
            sse.next_event(Duration::from_secs(5))
                .await
                .unwrap_or_else(|| panic!("SSE stream ended before event {}", idx + 1)),
        );
    }
    out
}

pub(super) async fn collect_run_stream(sse: &mut SseReader) -> Vec<SseBlock> {
    let mut out = Vec::new();
    while let Some(block) = sse.next_event(Duration::from_secs(5)).await {
        out.push(block);
    }
    out
}

impl TestApp {
    pub(super) async fn open_sse(
        &self,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> axum::response::Response {
        let mut builder = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::ACCEPT, "text/event-stream");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        self.app
            .clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    pub(super) async fn sse(&self, uri: &str) -> SseReader {
        self.sse_with(uri, &[]).await
    }

    pub(super) async fn sse_with(&self, uri: &str, headers: &[(&str, &str)]) -> SseReader {
        let response = self.open_sse(uri, headers).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-cache")
        );
        SseReader::new(response)
    }
}

pub(super) async fn seed_session(app: &TestApp, title: &str) -> Session {
    let session = Session::new(
        None,
        title,
        ModelRef::new("deepseek", "deepseek-chat"),
        None,
    );
    app.runtime.store().save_session(&session).await.unwrap();
    session
}

pub(super) async fn seed_run(
    app: &TestApp,
    id: RunId,
    session_id: Option<&SessionId>,
    status: RunStatus,
) -> RunId {
    let input = match session_id {
        Some(sid) => json!({ "session_id": sid.to_string() }),
        None => json!({}),
    };
    let mut run = AgentRun::new(AgentId::new(), input, None);
    run.id = id.clone();
    run.status = status;
    app.runtime.store().save_run(&run).await.unwrap();
    id
}

pub(super) async fn emit_ide(
    app: &TestApp,
    event_type: &str,
    session_id: Option<&SessionId>,
    run_id: Option<&RunId>,
    payload: Value,
) -> IdeEvent {
    app.runtime
        .emit_ide_event(event_type, session_id.cloned(), run_id.cloned(), payload)
        .await
        .unwrap()
}

async fn append_event_at(
    app: &TestApp,
    event_type: &str,
    session_id: Option<&SessionId>,
    run_id: Option<&RunId>,
    payload: Value,
    at: chrono::DateTime<chrono::Utc>,
) -> IdeEvent {
    let mut event =
        IdeEvent::new(event_type, session_id.cloned(), run_id.cloned(), payload).unwrap();
    event.timestamp = at;
    app.runtime
        .store()
        .append_ide_event(&mut event)
        .await
        .unwrap();
    event
}

async fn seed_terminal_run_events(app: &TestApp) -> (Session, RunId, Vec<IdeEvent>) {
    let session = seed_session(app, "Run cursors").await;
    let run_id = seed_run(app, RunId::new(), Some(&session.id), RunStatus::Completed).await;
    let mut events = Vec::new();
    events.push(
        emit_ide(
            app,
            "run.started",
            Some(&session.id),
            Some(&run_id),
            json!({ "status": "running" }),
        )
        .await,
    );
    events.push(
        emit_ide(
            app,
            "message.delta",
            Some(&session.id),
            Some(&run_id),
            json!({ "delta": "a" }),
        )
        .await,
    );
    events.push(
        emit_ide(
            app,
            "message.completed",
            Some(&session.id),
            Some(&run_id),
            json!({ "message_id": "msg_1" }),
        )
        .await,
    );
    events.push(
        emit_ide(
            app,
            "run.completed",
            Some(&session.id),
            Some(&run_id),
            json!({ "status": "completed" }),
        )
        .await,
    );
    (session, run_id, events)
}

// ---------------------------------------------------------------------------
// Phase 2: model catalog
// ---------------------------------------------------------------------------

#[tokio::test]
async fn models_catalog_merges_price_sheet_registry_and_provider_state() {
    // No AI client: price sheet rows only, nothing available, refresh is 503.
    let mut h = Harness::new();
    h.with_ai = false;
    let app = h.build().await;
    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let models = body["models"].as_array().unwrap();
    assert_eq!(models.len(), 2, "{body}");
    assert_eq!(models[0]["id"], "deepseek-chat");
    assert_eq!(models[1]["id"], "deepseek-reasoner");
    for entry in models {
        assert_eq!(entry["provider"], "deepseek");
        assert_eq!(entry["name"], entry["id"]);
        assert!(entry["context_window"].is_null());
        assert!(entry["max_output_tokens"].is_null());
        assert_eq!(entry["priced"], true);
        assert_eq!(entry["available"], false);
        for cap in [
            "chat",
            "streaming",
            "embeddings",
            "vision",
            "tool_calling",
            "structured_output",
            "reasoning",
            "prompt_caching",
        ] {
            assert_eq!(entry["capabilities"][cap], false, "{entry}");
        }
    }
    let providers = body["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 7, "{body}");
    assert!(providers.iter().all(|p| p["configured"] == false), "{body}");
    let deepseek = providers.iter().find(|p| p["id"] == "deepseek").unwrap();
    assert_eq!(deepseek["name"], "DeepSeek");
    assert_eq!(deepseek["requires_base_url"], false);
    let compat = providers
        .iter()
        .find(|p| p["id"] == "openai-compatible")
        .unwrap();
    assert_eq!(compat["requires_base_url"], true);
    let (status, body) = app.auth(Method::POST, "/api/v1/models/refresh", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_envelope(&body, "PROVIDER_UNAVAILABLE");

    // Default harness: DeepSeek key configured; registered ModelInfo supplies
    // metadata while the price sheet supplies pricing.
    let app = Harness::new().build().await;
    let ai = app.runtime.ai().unwrap();
    ai.models().register(ModelInfo {
        id: ModelId::new("deepseek-chat"),
        provider: ProviderId::new("deepseek"),
        name: Some("DeepSeek Chat".into()),
        context_window: Some(65_536),
        max_output_tokens: Some(8_192),
        capabilities: ModelCapabilities::chat_default(),
        pricing: None,
    });
    ai.models().register(ModelInfo {
        id: ModelId::new("claude-test"),
        provider: ProviderId::new("anthropic"),
        name: None,
        context_window: None,
        max_output_tokens: None,
        capabilities: ModelCapabilities::default(),
        pricing: None,
    });
    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let models = body["models"].as_array().unwrap();
    let keys: Vec<(String, String)> = models
        .iter()
        .map(|m| {
            (
                m["provider"].as_str().unwrap().to_string(),
                m["id"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        keys,
        vec![
            ("anthropic".to_string(), "claude-test".to_string()),
            ("deepseek".to_string(), "deepseek-chat".to_string()),
            ("deepseek".to_string(), "deepseek-reasoner".to_string()),
        ],
        "deterministic (provider, model) order without duplicates"
    );
    let claude = &models[0];
    assert_eq!(claude["name"], "claude-test");
    assert_eq!(claude["priced"], false);
    assert_eq!(claude["available"], false);
    let chat = &models[1];
    assert_eq!(chat["name"], "DeepSeek Chat");
    assert_eq!(chat["context_window"], 65_536);
    assert_eq!(chat["max_output_tokens"], 8_192);
    assert_eq!(chat["capabilities"]["chat"], true);
    assert_eq!(chat["capabilities"]["streaming"], true);
    assert_eq!(chat["capabilities"]["tool_calling"], true);
    assert_eq!(chat["capabilities"]["reasoning"], false);
    assert_eq!(chat["priced"], true);
    assert_eq!(chat["available"], true);
    let reasoner = &models[2];
    assert_eq!(reasoner["name"], "deepseek-reasoner");
    assert_eq!(reasoner["priced"], true);
    assert_eq!(reasoner["available"], true);
    assert_eq!(reasoner["capabilities"]["chat"], false);
    assert_eq!(
        models
            .iter()
            .filter(|m| m["provider"] == "deepseek" && m["id"] == "deepseek-chat")
            .count(),
        1,
        "price sheet and registry rows merge into one entry"
    );
    let providers = body["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 7, "{providers:?}");
    assert_eq!(
        providers.iter().find(|p| p["id"] == "deepseek").unwrap()["configured"],
        true
    );
    assert_eq!(
        providers.iter().find(|p| p["id"] == "anthropic").unwrap()["configured"],
        false
    );
}

#[tokio::test]
async fn model_refresh_reports_unavailable_without_providers_and_skips_anthropic_network() {
    // AI client present but zero configured providers → 503.
    let mut h = Harness::new();
    h.provider = None;
    let app = h.build().await;
    let (status, body) = app.auth(Method::POST, "/api/v1/models/refresh", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_envelope(&body, "PROVIDER_UNAVAILABLE");
    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK);
    let providers = body["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 7);
    assert!(providers.iter().all(|p| p["configured"] == false));

    // Anthropic does not advertise ModelList, so discovery performs no network
    // call and returns an empty discovered set plus the current catalog.
    let mut h = Harness::new();
    h.provider = Some("anthropic");
    let app = h.build().await;
    let (status, models_body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK);
    let providers = models_body["providers"].as_array().unwrap();
    assert_eq!(
        providers.iter().find(|p| p["id"] == "anthropic").unwrap()["configured"],
        true
    );
    assert_eq!(
        providers.iter().find(|p| p["id"] == "deepseek").unwrap()["configured"],
        false
    );
    assert!(models_body["models"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["available"] == false));
    let (status, body) = app.auth(Method::POST, "/api/v1/models/refresh", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["discovered"], 0);
    let models = body["models"].as_array().unwrap();
    assert_eq!(models.len(), 2, "{body}");
    assert_eq!(models[0]["id"], "deepseek-chat");
    assert_eq!(models[0]["priced"], true);
    assert_eq!(models[0]["available"], false);
}

#[tokio::test]
async fn providers_config_registers_local_and_keyed_providers_without_token() {
    let mut h = Harness::new();
    h.provider = None;
    h.default_model = None;
    let cfg = crate::providers_config::ProvidersConfig::parse(
        r#"{
            "model": "llamacpp-qwen3/qwen3-8b",
            "providers": {
                "llamacpp-qwen3": {
                    "name": "llama.cpp",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": { "baseURL": "http://127.0.0.1:1234/v1" },
                    "models": {
                        "qwen3-8b": {
                            "modelID": "qwen3-8b",
                            "name": "Qwen3 8B",
                            "capabilities": { "chat": true, "streaming": true, "tool_calling": true },
                            "limit": { "context": 32768, "output": 8192 }
                        }
                    }
                },
                "remote": {
                    "name": "Remote",
                    "settings": { "baseURL": "https://api.example.com/v1", "apiKey": "sk-not-logged" },
                    "models": { "m1": { "modelID": "m1", "name": "Model One" } }
                }
            }
        }"#,
    )
    .unwrap();
    h.providers_config = Some(cfg);
    let app = h.build().await;

    // No token required: local client mode.
    let (status, body) = app.auth(Method::GET, "/api/v1/settings", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["auth_enabled"], false);
    // The configured API key is never exposed by the API.
    assert!(!body.to_string().contains("sk-not-logged"), "{body}");

    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("sk-not-logged"), "{body}");
    let models = body["models"].as_array().unwrap();
    let qwen = models
        .iter()
        .find(|m| m["provider"] == "llamacpp-qwen3" && m["id"] == "qwen3-8b")
        .unwrap_or_else(|| panic!("configured model listed: {body}"));
    assert_eq!(qwen["name"], "Qwen3 8B");
    assert_eq!(qwen["context_window"], 32768);
    assert_eq!(qwen["max_output_tokens"], 8192);
    assert_eq!(qwen["capabilities"]["tool_calling"], true);
    assert_eq!(qwen["priced"], true);
    assert_eq!(qwen["available"], true);
    let remote = models
        .iter()
        .find(|m| m["provider"] == "remote" && m["id"] == "m1")
        .unwrap();
    assert_eq!(remote["available"], true);
    assert_eq!(remote["priced"], true);
    assert_eq!(
        remote["max_output_tokens"],
        crate::providers_config::DEFAULT_CONFIGURED_OUTPUT_TOKENS
    );
    let providers = body["providers"].as_array().unwrap();
    let local = providers
        .iter()
        .find(|p| p["id"] == "llamacpp-qwen3")
        .unwrap();
    assert_eq!(local["configured"], true);
    assert_eq!(local["requires_base_url"], false);
    let remote = providers.iter().find(|p| p["id"] == "remote").unwrap();
    assert_eq!(remote["configured"], true);
}

#[tokio::test]
async fn providers_config_api_redacts_secrets_persists_and_reconciles() {
    let mut h = Harness::new();
    h.provider = None;
    h.default_model = None;
    let app = h.build().await;

    let (status, body) = app
        .auth(Method::GET, "/api/v1/providers/config", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["config"]["providers"].as_object().unwrap().is_empty());
    let catalog = body["catalog"].as_array().unwrap();
    assert!(catalog.iter().any(|c| c["id"] == "deepseek"), "{body}");
    assert!(catalog.iter().any(|c| c["id"] == "openai"));
    assert!(catalog.iter().any(|c| c["id"] == "openai-compatible"));
    let path = std::path::PathBuf::from(body["path"].as_str().unwrap());
    assert_eq!(path.file_name().unwrap(), "providers.json");

    // Register a local model, a keyed custom provider and a native catalog provider.
    let payload = json!({
        "model": "local-llama/qwen3",
        "providers": {
            "local-llama": {
                "name": "Local llama.cpp",
                "settings": { "baseURL": "http://127.0.0.1:1234/v1" },
                "models": {
                    "qwen3": {
                        "modelID": "qwen3",
                        "name": "Qwen3",
                        "capabilities": { "tool_calling": true, "streaming": true },
                        "limit": { "context": 32768, "output": 8192 }
                    }
                }
            },
            "remote": {
                "name": "Remote",
                "settings": { "baseURL": "https://api.example.com/v1", "apiKey": "sk-remote-secret" },
                "models": { "m1": { "modelID": "m1", "name": "Model One" } }
            },
            "deepseek": {
                "name": "DeepSeek",
                "settings": { "baseURL": "https://api.deepseek.com/v1", "apiKey": "sk-deepseek-secret" },
                "models": { "deepseek-chat": { "modelID": "deepseek-chat", "name": "DeepSeek Chat" } }
            }
        }
    });
    let (status, body) = app
        .auth(Method::PUT, "/api/v1/providers/config", Some(payload))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!body.to_string().contains("sk-remote-secret"), "{body}");
    assert!(!body.to_string().contains("sk-deepseek-secret"), "{body}");
    let providers = body["config"]["providers"].as_object().unwrap();
    assert_eq!(providers["remote"]["settings"]["hasApiKey"], true);
    assert!(
        providers["remote"]["settings"].get("apiKey").is_none(),
        "{body}"
    );
    assert_eq!(providers["local-llama"]["settings"]["hasApiKey"], false);
    assert!(
        providers["local-llama"]["settings"].get("apiKey").is_none(),
        "{body}"
    );
    assert_eq!(body["config"]["model"], "local-llama/qwen3");
    // Secrets are persisted for the server, never exposed by GET.
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(on_disk.contains("sk-remote-secret"), "{on_disk}");
    assert!(on_disk.contains("sk-deepseek-secret"), "{on_disk}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "providers.json must be owner-only");
    }
    let (status, body) = app
        .auth(Method::GET, "/api/v1/providers/config", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.to_string().contains("sk-remote-secret"), "{body}");
    assert_eq!(
        body["config"]["providers"]["remote"]["settings"]["hasApiKey"],
        true
    );

    // Configured models are listed and available without contacting endpoints.
    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let models = body["models"].as_array().unwrap();
    let qwen = models
        .iter()
        .find(|m| m["provider"] == "local-llama" && m["id"] == "qwen3")
        .unwrap_or_else(|| panic!("local model listed: {body}"));
    assert_eq!(qwen["available"], true);
    assert_eq!(qwen["priced"], true);
    assert_eq!(qwen["context_window"], 32768);
    assert_eq!(qwen["max_output_tokens"], 8192);
    assert_eq!(qwen["capabilities"]["tool_calling"], true);
    assert!(models.iter().any(
        |m| m["provider"] == "remote" && m["id"] == "m1" && m["available"] == true
    ));
    assert!(models.iter().any(|m| m["provider"] == "deepseek"
        && m["id"] == "deepseek-chat"
        && m["available"] == true));
    let providers = body["providers"].as_array().unwrap();
    assert!(providers
        .iter()
        .any(|p| p["id"] == "local-llama" && p["configured"] == true));
    assert!(providers
        .iter()
        .any(|p| p["id"] == "remote" && p["configured"] == true));

    // Second update: omit `apiKey` for `remote` (kept), drop `deepseek` and the
    // local model (reconciled out of the registry).
    let payload = json!({
        "model": "remote/m2",
        "providers": {
            "remote": {
                "name": "Remote Renamed",
                "settings": { "baseURL": "https://api.example.com/v1" },
                "models": { "m2": { "modelID": "m2", "name": "Model Two" } }
            }
        }
    });
    let (status, body) = app
        .auth(Method::PUT, "/api/v1/providers/config", Some(payload))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["config"]["providers"]["remote"]["settings"]["hasApiKey"],
        true
    );
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(
        on_disk.contains("sk-remote-secret"),
        "stored key kept when omitted: {on_disk}"
    );
    assert!(
        !on_disk.contains("sk-deepseek-secret"),
        "removed provider dropped from disk: {on_disk}"
    );

    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let models = body["models"].as_array().unwrap();
    assert!(
        !models.iter().any(|m| m["provider"] == "local-llama"
            || (m["provider"] == "remote" && m["id"] == "m1")),
        "removed models gone: {body}"
    );
    assert!(models.iter().any(|m| m["provider"] == "remote"
        && m["id"] == "m2"
        && m["available"] == true));
    // The dropped native provider and local model are unavailable now.
    assert!(
        models
            .iter()
            .all(|m| m["available"] == false || (m["provider"] == "remote" && m["id"] == "m2")),
        "{body}"
    );
    let providers = body["providers"].as_array().unwrap();
    assert!(
        providers.iter().all(|p| match p["id"].as_str().unwrap_or("") {
            "remote" => p["configured"] == true,
            "local-llama" => false,
            _ => true,
        }),
        "{body}"
    );
    assert!(providers
        .iter()
        .any(|p| p["id"] == "deepseek" && p["configured"] == false));

    // Third update: explicit empty `apiKey` removes the stored secret.
    let payload = json!({
        "providers": {
            "remote": {
                "name": "Remote",
                "settings": { "baseURL": "https://api.example.com/v1", "apiKey": "" },
                "models": { "m2": { "modelID": "m2" } }
            }
        }
    });
    let (status, body) = app
        .auth(Method::PUT, "/api/v1/providers/config", Some(payload))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["config"]["providers"]["remote"]["settings"]["hasApiKey"],
        false
    );
    assert_eq!(body["config"]["model"], "remote/m2");
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(!on_disk.contains("sk-remote-secret"), "{on_disk}");

    // Invalid updates are rejected with the unified envelope and leave the
    // stored config untouched.
    for invalid in [
        json!({ "providers": [] }),
        json!({ "providers": { "bad id!": { "settings": { "baseURL": "http://127.0.0.1:1/v1" } } } }),
        json!({ "providers": { "remote": { "settings": { "baseURL": "ftp://example.com" }, "models": {} } } }),
        json!({ "model": "remote/missing", "providers": { "remote": { "settings": { "baseURL": "https://api.example.com/v1" }, "models": { "m2": {} } } } }),
    ] {
        let (status, body) = app
            .auth(Method::PUT, "/api/v1/providers/config", Some(invalid))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_envelope(&body, "CONFIGURATION_INVALID");
    }
    let (status, body) = app
        .auth(Method::GET, "/api/v1/providers/config", None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["config"]["providers"].as_object().unwrap().len(), 1);
    assert_eq!(
        body["config"]["providers"]["remote"]["settings"]["hasApiKey"],
        false
    );
}

#[tokio::test]
async fn providers_import_sources_preview_redacts_secrets_and_import_persists() {
    let mut h = Harness::new();
    h.provider = None;
    h.default_model = None;
    let home = h.dir.join("home");
    std::fs::create_dir_all(home.join(".config/opencode")).unwrap();
    std::fs::write(
        home.join(".config/opencode/opencode.json"),
        r#"{
            // JSONC comment
            "model": "opencode-local/qwen",
            "providers": {
                "opencode-local": {
                    "name": "OpenCode Local",
                    "settings": { "baseURL": "http://127.0.0.1:1235/v1", "apiKey": "sk-opencode-secret" },
                    "models": { "qwen": { "modelID": "qwen", "name": "Qwen Local" } }
                },
                "existing": {
                    "settings": { "baseURL": "http://127.0.0.1:9999/v1", "apiKey": "sk-source-other" },
                    "models": { "m2": { "modelID": "m2" } }
                }
            }
        }"#,
    )
    .unwrap();
    h.import_home = Some(home);
    h.providers_config = Some(
        crate::providers_config::ProvidersConfig::parse(
            r#"{
                "model": null,
                "providers": {
                    "existing": {
                        "settings": { "baseURL": "http://127.0.0.1:1234/v1" },
                        "models": { "m1": { "modelID": "m1" } }
                    }
                }
            }"#,
        )
        .unwrap(),
    );
    let app = h.build().await;

    // Preview: discovered sources are reported, secrets never leave the server.
    let (status, body) = app
        .auth(Method::GET, "/api/v1/providers/import/sources", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = body.to_string();
    assert!(!raw.contains("sk-opencode-secret"), "{raw}");
    assert!(!raw.contains("sk-source-other"), "{raw}");
    let sources = body["sources"].as_array().unwrap();
    let opencode = sources.iter().find(|s| s["id"] == "opencode").unwrap();
    assert_eq!(opencode["found"], true);
    assert_eq!(opencode["newProviders"], 1);
    assert_eq!(opencode["providers"].as_array().unwrap().len(), 2);
    let preview = opencode["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "opencode-local")
        .unwrap();
    assert_eq!(preview["hasApiKey"], true);
    assert!(preview.get("apiKey").is_none(), "{preview}");
    assert_eq!(preview["modelIds"], json!(["qwen"]));
    let codex = sources.iter().find(|s| s["id"] == "codex").unwrap();
    assert_eq!(codex["found"], false);
    assert!(codex["providers"].as_array().unwrap().is_empty());

    // Unknown source is rejected.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/providers/import",
            Some(json!({ "source": "unknown" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");

    // Import merges only new providers, adopts the source default model when
    // the current config has none, and persists secrets to disk (0600).
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/providers/import",
            Some(json!({ "source": "opencode" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let raw = body.to_string();
    assert!(!raw.contains("sk-opencode-secret"), "{raw}");
    assert!(!raw.contains("sk-source-other"), "{raw}");
    assert_eq!(body["imported"], json!(["opencode-local"]));
    assert_eq!(body["skipped"], json!(["existing"]));
    assert_eq!(body["config"]["model"], "opencode-local/qwen");
    let providers = body["config"]["providers"].as_object().unwrap();
    assert_eq!(providers["opencode-local"]["settings"]["hasApiKey"], true);
    assert!(
        providers["opencode-local"]["settings"].get("apiKey").is_none(),
        "{body}"
    );
    // Existing provider keeps its own baseURL and no stored key (source key ignored).
    assert_eq!(
        providers["existing"]["settings"]["baseURL"],
        "http://127.0.0.1:1234/v1"
    );
    assert_eq!(providers["existing"]["settings"]["hasApiKey"], false);
    let path = std::path::PathBuf::from(body["path"].as_str().unwrap());
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert!(on_disk.contains("sk-opencode-secret"), "{on_disk}");
    assert!(!on_disk.contains("sk-source-other"), "{on_disk}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "providers.json must be owner-only");
    }
    // Imported provider and model are live.
    let (status, body) = app.auth(Method::GET, "/api/v1/models", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["models"].as_array().unwrap().iter().any(|m| m["provider"]
        == "opencode-local"
        && m["id"] == "qwen"
        && m["available"] == true));
    assert!(!body.to_string().contains("sk-opencode-secret"), "{body}");

    // Importing the same source again adds nothing and reports everything skipped.
    let (status, body) = app
        .auth(
            Method::POST,
            "/api/v1/providers/import",
            Some(json!({ "source": "opencode" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["imported"], json!([]));
    assert_eq!(body["skipped"], json!(["existing", "opencode-local"]));
    let (status, body) = app
        .auth(Method::GET, "/api/v1/providers/import/sources", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let opencode = body["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "opencode")
        .unwrap();
    assert_eq!(opencode["newProviders"], 0);

    // Malformed request bodies are rejected.
    for invalid in [json!({}), json!({ "source": 1 }), json!({ "source": "opencode", "providers": "x" })] {
        let (status, body) = app
            .auth(Method::POST, "/api/v1/providers/import", Some(invalid))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_envelope(&body, "CONFIGURATION_INVALID");
    }
}

// ---------------------------------------------------------------------------
// Phase 2: SSE run streams
// ---------------------------------------------------------------------------

#[tokio::test]
async fn run_sse_replays_wire_format_then_streams_live_and_closes_after_terminal() {
    let app = Harness::new().build().await;
    let session = seed_session(&app, "Run stream").await;
    let run_id = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    let other_run = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;

    let started = emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&run_id),
        json!({ "status": "running" }),
    )
    .await;
    // A different run's event is persisted (and broadcast) before the stream
    // opens; it must not leak into this run's stream.
    let _foreign = emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&other_run),
        json!({ "status": "running" }),
    )
    .await;

    let mut sse = app.sse(&format!("/api/v1/runs/{run_id}/events")).await;

    let started_id = started.id.to_string();
    let replayed = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("replayed event");
    assert_eq!(replayed.id.as_deref(), Some(started_id.as_str()));
    assert_eq!(replayed.event.as_deref(), Some("run.started"));
    assert_eq!(replayed.retry.as_deref(), Some("2000"));
    let data = replayed.json();
    assert_eq!(data["id"], started_id);
    assert_eq!(data["seq"], 1);
    assert_eq!(data["type"], "run.started");
    assert_eq!(data["session_id"], session.id.to_string());
    assert_eq!(data["run_id"], run_id.to_string());
    assert_eq!(data["payload"], json!({ "status": "running" }));
    let ts = data["timestamp"].as_str().expect("timestamp string");
    assert_eq!(ts.len(), 24, "millisecond RFC-3339: {ts}");
    assert!(ts.ends_with('Z'), "{ts}");
    assert!(chrono::DateTime::parse_from_rfc3339(ts).is_ok());
    assert!(data.get("session_seq").is_none());
    assert!(data.get("event_type").is_none());
    let mut keys: Vec<&str> = data
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "id",
            "payload",
            "run_id",
            "seq",
            "session_id",
            "timestamp",
            "type"
        ]
    );

    // Replay drained, run is not terminal: the stream stays open with no more events.
    sse.assert_no_event(Duration::from_millis(150)).await;

    // Live events are persisted first, then pushed in order.
    let delta = emit_ide(
        &app,
        "message.delta",
        Some(&session.id),
        Some(&run_id),
        json!({ "delta": "Hel" }),
    )
    .await;
    let delta_id = delta.id.to_string();
    let live = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("live delta");
    assert_eq!(live.id.as_deref(), Some(delta_id.as_str()));
    assert_eq!(live.event.as_deref(), Some("message.delta"));
    assert_eq!(live.json()["seq"], 2);
    assert_eq!(live.json()["payload"]["delta"], "Hel");

    let completed = emit_ide(
        &app,
        "run.completed",
        Some(&session.id),
        Some(&run_id),
        json!({ "status": "completed" }),
    )
    .await;
    let completed_id = completed.id.to_string();
    let terminal = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("terminal event");
    assert_eq!(terminal.id.as_deref(), Some(completed_id.as_str()));
    assert_eq!(terminal.event.as_deref(), Some("run.completed"));
    assert_eq!(terminal.json()["seq"], 3);
    assert_eq!(terminal.json()["payload"]["status"], "completed");

    // The run stream closes after its terminal event.
    sse.expect_end(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn run_sse_resumes_from_last_event_id_and_after_seq_with_header_precedence() {
    let app = Harness::new().build().await;
    let (_session, run_id, events) = seed_terminal_run_events(&app).await;
    let uri = format!("/api/v1/runs/{run_id}/events");
    let id = |i: usize| events[i].id.to_string();

    // Full replay without a cursor.
    let mut sse = app.sse(&uri).await;
    let seqs: Vec<i64> = collect_run_stream(&mut sse)
        .await
        .iter()
        .map(|b| b.json()["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![1, 2, 3, 4]);

    // Last-Event-ID = event with seq 2 → only seq 3, 4.
    let e2_id = id(1);
    let mut sse = app.sse_with(&uri, &[("last-event-id", &e2_id)]).await;
    let blocks = collect_run_stream(&mut sse).await;
    let seqs: Vec<i64> = blocks
        .iter()
        .map(|b| b.json()["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![3, 4]);
    assert_eq!(blocks[0].id.as_deref(), Some(id(2).as_str()));
    assert_eq!(blocks[1].id.as_deref(), Some(id(3).as_str()));

    // ?after_seq= uses per-run seq.
    let mut sse = app.sse(&format!("{uri}?after_seq=2")).await;
    let seqs: Vec<i64> = collect_run_stream(&mut sse)
        .await
        .iter()
        .map(|b| b.json()["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![3, 4]);

    // Header wins when both are present (after_seq=1 would include seq 2).
    let mut sse = app
        .sse_with(&format!("{uri}?after_seq=1"), &[("last-event-id", &e2_id)])
        .await;
    let seqs: Vec<i64> = collect_run_stream(&mut sse)
        .await
        .iter()
        .map(|b| b.json()["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![3, 4]);

    // Negative after_seq clamps to 0 → full replay.
    let mut sse = app.sse(&format!("{uri}?after_seq=-5")).await;
    let seqs: Vec<i64> = collect_run_stream(&mut sse)
        .await
        .iter()
        .map(|b| b.json()["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![1, 2, 3, 4]);

    // Cursor past the end on an already-terminal run closes immediately.
    let mut sse = app.sse(&format!("{uri}?after_seq=99")).await;
    assert!(collect_run_stream(&mut sse).await.is_empty());
}

#[tokio::test]
async fn run_sse_unknown_or_foreign_last_event_id_resets_and_replays_from_start() {
    let app = Harness::new().build().await;
    let (_session, run_id, events) = seed_terminal_run_events(&app).await;
    let other_session = seed_session(&app, "Other run").await;
    let other_run = seed_run(
        &app,
        RunId::new(),
        Some(&other_session.id),
        RunStatus::Running,
    )
    .await;
    let foreign = emit_ide(
        &app,
        "run.started",
        Some(&other_session.id),
        Some(&other_run),
        json!({ "status": "running" }),
    )
    .await;
    let uri = format!("/api/v1/runs/{run_id}/events");
    let expected_ids: Vec<String> = events.iter().map(|e| e.id.to_string()).collect();
    let bad_values = ["evt_does_not_exist".to_string(), foreign.id.to_string()];

    for bad in bad_values {
        let mut sse = app.sse_with(&uri, &[("last-event-id", &bad)]).await;
        let reset = sse
            .next_event(Duration::from_secs(5))
            .await
            .expect("reset marker");
        assert!(reset.id.is_none(), "synthetic reset has no id: {reset:?}");
        assert_eq!(reset.event.as_deref(), Some("stream.reset"));
        assert!(reset.retry.is_none());
        assert_eq!(reset.json(), json!({ "reason": "unknown_last_event_id" }));

        let blocks = collect_run_stream(&mut sse).await;
        let ids: Vec<String> = blocks.iter().map(|b| b.id.clone().unwrap()).collect();
        assert_eq!(ids, expected_ids, "full replay after reset for {bad}");
        let seqs: Vec<i64> = blocks
            .iter()
            .map(|b| b.json()["seq"].as_i64().unwrap())
            .collect();
        assert_eq!(seqs, vec![1, 2, 3, 4]);
        assert!(blocks
            .iter()
            .all(|b| b.event.as_deref() != Some("stream.reset")));
    }
}

#[tokio::test]
async fn run_sse_closes_for_runs_terminal_in_the_store_without_terminal_events() {
    let app = Harness::new().build().await;
    let session = seed_session(&app, "No terminal event").await;
    let run_id = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Completed).await;
    emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&run_id),
        json!({ "status": "running" }),
    )
    .await;
    emit_ide(
        &app,
        "message.completed",
        Some(&session.id),
        Some(&run_id),
        json!({ "message_id": "msg_1" }),
    )
    .await;

    // Replay drains, the post-replay terminal check closes without a terminal event.
    let mut sse = app.sse(&format!("/api/v1/runs/{run_id}/events")).await;
    let seqs: Vec<i64> = collect_run_stream(&mut sse)
        .await
        .iter()
        .map(|b| b.json()["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(seqs, vec![1, 2]);

    // A terminal run with zero events also closes (no replay, no hang).
    let empty_run = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::TimedOut).await;
    let mut sse = app.sse(&format!("/api/v1/runs/{empty_run}/events")).await;
    assert!(collect_run_stream(&mut sse).await.is_empty());

    // Failed and cancelled runs close too.
    for status in [RunStatus::Failed, RunStatus::Cancelled] {
        let done = seed_run(&app, RunId::new(), Some(&session.id), status).await;
        emit_ide(
            &app,
            "run.started",
            Some(&session.id),
            Some(&done),
            json!({}),
        )
        .await;
        let mut sse = app.sse(&format!("/api/v1/runs/{done}/events")).await;
        assert_eq!(collect_run_stream(&mut sse).await.len(), 1, "{status:?}");
    }

    // Race: the run becomes terminal in the store after the stream opened and
    // while its multi-batch replay is still pending; the post-replay check
    // still closes the stream after delivering every replayed event.
    let racing = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    for i in 1..=300 {
        emit_ide(
            &app,
            "message.delta",
            Some(&session.id),
            Some(&racing),
            json!({ "i": i }),
        )
        .await;
    }
    let mut sse = app.sse(&format!("/api/v1/runs/{racing}/events")).await;
    let mut stored = app.runtime.store().get_run(&racing).await.unwrap().unwrap();
    stored.status = RunStatus::Completed;
    app.runtime.store().save_run(&stored).await.unwrap();
    let blocks = collect_run_stream(&mut sse).await;
    assert_eq!(blocks.len(), 300);
    assert_eq!(blocks.last().unwrap().json()["seq"], 300);
}

#[tokio::test]
async fn sse_lagged_subscriber_recovers_every_persisted_event() {
    let app = Harness::new().build().await;
    let session = seed_session(&app, "Lag recovery").await;
    let run_id = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    let uri = format!("/api/v1/sessions/{}/events", session.id);
    let mut sse = app.sse(&uri).await;
    // Let the stream finish its initial (empty) replay and enter the live wait.
    sse.assert_no_event(Duration::from_millis(100)).await;

    // More events than the 1024-slot broadcast channel while the subscriber is
    // not polled: the receiver lags and must reload from the store.
    const TOTAL: usize = 1100;
    let mut emitted = Vec::with_capacity(TOTAL);
    for i in 1..=TOTAL {
        emitted.push(
            emit_ide(
                &app,
                "message.delta",
                Some(&session.id),
                Some(&run_id),
                json!({ "i": i }),
            )
            .await,
        );
    }
    for (idx, expected) in emitted.iter().enumerate() {
        let block = sse
            .next_event(Duration::from_secs(10))
            .await
            .unwrap_or_else(|| panic!("stream ended early at {}", idx + 1));
        let expected_id = expected.id.to_string();
        assert_eq!(
            block.id.as_deref(),
            Some(expected_id.as_str()),
            "event {} id",
            idx + 1
        );
        assert_eq!(block.event.as_deref(), Some("message.delta"));
        let data = block.json();
        assert_eq!(data["seq"], (idx + 1) as i64);
        assert_eq!(data["payload"]["i"], (idx + 1) as i64);
    }
    sse.assert_no_event(Duration::from_millis(150)).await;

    // Live delivery still works after recovering from the lag.
    let last = emit_ide(
        &app,
        "message.delta",
        Some(&session.id),
        Some(&run_id),
        json!({ "i": TOTAL + 1 }),
    )
    .await;
    let last_id = last.id.to_string();
    let block = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("live event after lag recovery");
    assert_eq!(block.id.as_deref(), Some(last_id.as_str()));
    assert_eq!(block.json()["seq"], (TOTAL + 1) as i64);

    app.shutdown();
    sse.expect_end(Duration::from_secs(5)).await;
}

// ---------------------------------------------------------------------------
// Phase 2: session stream, session.updated, cascade
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_sse_replays_across_runs_streams_live_patch_and_closes_on_shutdown() {
    let app = Harness::new().build().await;
    let session = seed_session(&app, "Session stream").await;
    let other_session = seed_session(&app, "Other session").await;
    let run1 = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Completed).await;
    let run2 = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    let other_run = seed_run(
        &app,
        RunId::new(),
        Some(&other_session.id),
        RunStatus::Running,
    )
    .await;

    let e1 = emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&run1),
        json!({ "status": "running" }),
    )
    .await;
    let e2 = emit_ide(
        &app,
        "message.delta",
        Some(&session.id),
        Some(&run1),
        json!({ "delta": "a" }),
    )
    .await;
    let e3 = emit_ide(
        &app,
        "run.completed",
        Some(&session.id),
        Some(&run1),
        json!({ "status": "completed" }),
    )
    .await;
    let s1 = emit_ide(
        &app,
        "session.updated",
        Some(&session.id),
        None,
        json!({
            "title": "T",
            "status": "idle",
            "updated_at": "2026-01-01T00:00:00.000Z"
        }),
    )
    .await;
    let e4 = emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&run2),
        json!({ "status": "running" }),
    )
    .await;
    let _other = emit_ide(
        &app,
        "run.started",
        Some(&other_session.id),
        Some(&other_run),
        json!({ "status": "running" }),
    )
    .await;

    // Store-level ordering: session_seq is global across runs, seq is per scope.
    let store = app.runtime.store();
    let stored = store
        .list_ide_session_events(&session.id, 0, 100)
        .await
        .unwrap();
    let stored_ids: Vec<String> = stored.iter().map(|e| e.id.to_string()).collect();
    let expected_ids: Vec<String> = [&e1, &e2, &e3, &s1, &e4]
        .iter()
        .map(|e| e.id.to_string())
        .collect();
    assert_eq!(stored_ids, expected_ids);
    let seqs: Vec<i64> = stored.iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        vec![1, 2, 3, 1, 1],
        "run1 seq 1..3, session-only event seq 1, run2 seq restarts at 1"
    );
    let session_seqs: Vec<i64> = stored.iter().map(|e| e.session_seq()).collect();
    assert_eq!(session_seqs, vec![1, 2, 3, 4, 5]);

    let mut sse = app
        .sse(&format!("/api/v1/sessions/{}/events", session.id))
        .await;
    for (expected, kind) in [
        (&e1, "run.started"),
        (&e2, "message.delta"),
        (&e3, "run.completed"),
        (&s1, "session.updated"),
        (&e4, "run.started"),
    ] {
        let block = sse
            .next_event(Duration::from_secs(5))
            .await
            .unwrap_or_else(|| panic!("missing replayed {kind}"));
        let expected_id = expected.id.to_string();
        assert_eq!(block.id.as_deref(), Some(expected_id.as_str()));
        assert_eq!(block.event.as_deref(), Some(kind));
        assert_eq!(block.retry.as_deref(), Some("2000"));
        let data = block.json();
        assert_eq!(data["id"], expected_id);
        assert_eq!(data["type"], kind);
        assert_eq!(data["session_id"], session.id.to_string());
        assert!(data.get("session_seq").is_none());
        if expected.run_id.is_none() {
            assert!(data["run_id"].is_null(), "session-only event: {data}");
        }
        if kind == "session.updated" {
            assert_eq!(data["payload"]["title"], "T");
            assert_eq!(data["payload"]["status"], "idle");
        }
    }
    sse.assert_no_event(Duration::from_millis(150)).await;

    // Live session.updated emitted by PATCH (after the row is durable).
    let (status, patched) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{}", session.id),
            Some(json!({ "title": "  Renamed live  " })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["title"], "Renamed live");
    let stored_session = store.get_session(&session.id).await.unwrap().unwrap();
    let expected_updated = stored_session
        .updated_at
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let after_patch = store
        .list_ide_session_events(&session.id, 0, 100)
        .await
        .unwrap();
    assert_eq!(after_patch.len(), 6);
    let persisted_patch = after_patch.last().unwrap();
    let persisted_patch_id = persisted_patch.id.to_string();
    assert_eq!(persisted_patch.event_type, "session.updated");
    assert!(persisted_patch.run_id.is_none());
    let patch_event = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("live session.updated");
    assert_eq!(patch_event.id.as_deref(), Some(persisted_patch_id.as_str()));
    assert_eq!(patch_event.event.as_deref(), Some("session.updated"));
    let patch_data = patch_event.json();
    assert_eq!(patch_data["session_id"], session.id.to_string());
    assert!(patch_data["run_id"].is_null());
    assert_eq!(
        patch_data["seq"], 2,
        "the second session-only event advances the session-only seq"
    );
    assert_eq!(persisted_patch.session_seq(), 6);
    assert_eq!(
        patch_data["payload"],
        json!({
            "title": "Renamed live",
            "status": "idle",
            "updated_at": expected_updated,
        })
    );

    // Live run event on the same session stream.
    let live = emit_ide(
        &app,
        "message.delta",
        Some(&session.id),
        Some(&run2),
        json!({ "delta": "z" }),
    )
    .await;
    let live_id = live.id.to_string();
    let block = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("live run event on session stream");
    assert_eq!(block.id.as_deref(), Some(live_id.as_str()));
    assert_eq!(block.event.as_deref(), Some("message.delta"));
    let data = block.json();
    assert_eq!(data["run_id"], run2.to_string());
    assert_eq!(data["seq"], 2, "run2's own seq advances independently");
    assert_eq!(data["payload"]["delta"], "z");

    // A terminal run event does not close the session stream.
    let done = emit_ide(
        &app,
        "run.completed",
        Some(&session.id),
        Some(&run2),
        json!({ "status": "completed" }),
    )
    .await;
    let done_id = done.id.to_string();
    let block = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("terminal run event on session stream");
    assert_eq!(block.id.as_deref(), Some(done_id.as_str()));
    assert_eq!(block.event.as_deref(), Some("run.completed"));
    sse.assert_no_event(Duration::from_millis(150)).await;

    // Graceful shutdown closes open session streams.
    app.shutdown();
    sse.expect_end(Duration::from_secs(5)).await;
    // Streams opened after shutdown was requested close immediately.
    let mut late = app
        .sse(&format!("/api/v1/sessions/{}/events", session.id))
        .await;
    late.expect_end(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn session_sse_cursors_use_session_order_and_reset_on_unknown_or_foreign_ids() {
    let app = Harness::new().build().await;
    let session = seed_session(&app, "Session cursors").await;
    let other_session = seed_session(&app, "Other").await;
    let run1 = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Completed).await;
    let run2 = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    let other_run = seed_run(
        &app,
        RunId::new(),
        Some(&other_session.id),
        RunStatus::Running,
    )
    .await;

    let e1 = emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&run1),
        json!({}),
    )
    .await;
    let e2 = emit_ide(
        &app,
        "message.delta",
        Some(&session.id),
        Some(&run1),
        json!({ "delta": "1" }),
    )
    .await;
    let e3 = emit_ide(
        &app,
        "run.completed",
        Some(&session.id),
        Some(&run1),
        json!({ "status": "completed" }),
    )
    .await;
    let s1 = emit_ide(
        &app,
        "session.updated",
        Some(&session.id),
        None,
        json!({
            "title": "X",
            "status": "idle",
            "updated_at": "2026-01-01T00:00:00.000Z"
        }),
    )
    .await;
    let e4 = emit_ide(
        &app,
        "run.started",
        Some(&session.id),
        Some(&run2),
        json!({}),
    )
    .await;
    let other = emit_ide(
        &app,
        "run.started",
        Some(&other_session.id),
        Some(&other_run),
        json!({}),
    )
    .await;

    let uri = format!("/api/v1/sessions/{}/events", session.id);
    let id = |e: &IdeEvent| e.id.to_string();
    let all_ids = || vec![id(&e1), id(&e2), id(&e3), id(&s1), id(&e4)];
    let mut open: Vec<SseReader> = Vec::new();

    // Header cursor is a session_seq, not the event's local `seq` (s1 has
    // session_seq 4 but run-less seq 1): only e4 follows.
    let s1_id = id(&s1);
    let e4_id = id(&e4);
    let mut stream = app.sse_with(&uri, &[("last-event-id", &s1_id)]).await;
    let blocks = read_n(&mut stream, 1).await;
    assert_eq!(blocks[0].id.as_deref(), Some(e4_id.as_str()));
    assert_eq!(blocks[0].event.as_deref(), Some("run.started"));
    stream.assert_no_event(Duration::from_millis(150)).await;
    open.push(stream);

    // ?after_seq= on a session stream compares session_seq: > 3 → s1, e4.
    let mut stream = app.sse(&format!("{uri}?after_seq=3")).await;
    let blocks = read_n(&mut stream, 2).await;
    let ids: Vec<String> = blocks.iter().map(|b| b.id.clone().unwrap()).collect();
    assert_eq!(ids, vec![id(&s1), id(&e4)]);
    stream.assert_no_event(Duration::from_millis(150)).await;
    open.push(stream);

    // Header precedence over ?after_seq=, and Last-Event-ID on a run-scoped
    // event uses its session_seq too (e2 = session_seq 2 → e3, s1, e4).
    let e2_id = id(&e2);
    let mut stream = app
        .sse_with(&format!("{uri}?after_seq=0"), &[("last-event-id", &e2_id)])
        .await;
    let blocks = read_n(&mut stream, 3).await;
    let ids: Vec<String> = blocks.iter().map(|b| b.id.clone().unwrap()).collect();
    assert_eq!(ids, vec![id(&e3), id(&s1), id(&e4)]);
    stream.assert_no_event(Duration::from_millis(150)).await;
    open.push(stream);

    // Negative after_seq replays from the beginning.
    let mut stream = app.sse(&format!("{uri}?after_seq=-1")).await;
    let blocks = read_n(&mut stream, 5).await;
    let ids: Vec<String> = blocks.iter().map(|b| b.id.clone().unwrap()).collect();
    assert_eq!(ids, all_ids());
    open.push(stream);

    // Unknown or foreign Last-Event-ID: synthetic stream.reset, then full replay.
    for bad in [id(&other), "evt_missing".to_string()] {
        let mut stream = app.sse_with(&uri, &[("last-event-id", &bad)]).await;
        let reset = stream
            .next_event(Duration::from_secs(5))
            .await
            .expect("reset marker");
        assert!(reset.id.is_none());
        assert_eq!(reset.event.as_deref(), Some("stream.reset"));
        assert_eq!(reset.json(), json!({ "reason": "unknown_last_event_id" }));
        let blocks = read_n(&mut stream, 5).await;
        let ids: Vec<String> = blocks.iter().map(|b| b.id.clone().unwrap()).collect();
        assert_eq!(ids, all_ids());
        stream.assert_no_event(Duration::from_millis(150)).await;
        open.push(stream);
    }

    app.shutdown();
    for mut stream in open {
        stream.expect_end(Duration::from_secs(5)).await;
    }
}

#[tokio::test]
async fn session_patch_is_the_only_session_event_source_and_delete_cascades_events() {
    let mut h = Harness::new();
    h.default_model = Some(("deepseek", "deepseek-chat"));
    let app = h.build().await;
    let store = app.runtime.store();

    let (status, created) = app
        .auth(Method::POST, "/api/v1/sessions", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let raw_id = created["id"].as_str().unwrap().to_string();
    let session_id = SessionId::from_string(raw_id.clone());

    // Creating the session and appending a message emit nothing.
    let (status, _) = app
        .auth(
            Method::POST,
            &format!("/api/v1/sessions/{raw_id}/messages"),
            Some(json!({ "role": "user", "content": "Hi" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(
        store
            .list_ide_session_events(&session_id, 0, 100)
            .await
            .unwrap()
            .is_empty(),
        "create/messages must not emit session events"
    );

    // PATCH emits exactly one session.updated event after persisting the row.
    let (status, patched) = app
        .auth(
            Method::PATCH,
            &format!("/api/v1/sessions/{raw_id}"),
            Some(json!({ "title": "Patched" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    let events = store
        .list_ide_session_events(&session_id, 0, 100)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    // Updating the session row in place must not cascade-delete its messages.
    let messages = store.list_messages(&session_id, 0, 100).await.unwrap();
    assert_eq!(messages.len(), 1, "PATCH must preserve session messages");
    assert_eq!(messages[0].content, "Hi");
    let event = &events[0];
    assert_eq!(event.event_type, "session.updated");
    assert_eq!(event.seq, 1);
    assert_eq!(event.session_seq(), 1);
    assert_eq!(event.session_id.as_ref(), Some(&session_id));
    assert!(event.run_id.is_none());
    let stored_session = store.get_session(&session_id).await.unwrap().unwrap();
    assert_eq!(
        event.payload,
        json!({
            "title": "Patched",
            "status": "idle",
            "updated_at": stored_session
                .updated_at
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        })
    );

    // Run events attach to the session; deleting the session cascades all of them.
    let run_id = seed_run(&app, RunId::new(), Some(&session_id), RunStatus::Running).await;
    let run_event = emit_ide(
        &app,
        "run.started",
        Some(&session_id),
        Some(&run_id),
        json!({ "status": "running" }),
    )
    .await;
    assert_eq!(
        store
            .list_ide_session_events(&session_id, 0, 100)
            .await
            .unwrap()
            .len(),
        2
    );
    let (status, body) = app
        .auth(Method::DELETE, &format!("/api/v1/sessions/{raw_id}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted"], true);
    assert!(store.get_ide_event(&event.id).await.unwrap().is_none());
    assert!(store.get_ide_event(&run_event.id).await.unwrap().is_none());
    assert!(store
        .list_ide_session_events(&session_id, 0, 100)
        .await
        .unwrap()
        .is_empty());
}

// ---------------------------------------------------------------------------
// Phase 2: route auth / validation, startup recovery
// ---------------------------------------------------------------------------

#[tokio::test]
async fn phase2_routes_require_auth_and_validate_scopes() {
    let mut h = Harness::new();
    h.auth_enabled = true;
    h.token = Some(TOKEN.to_string());
    let app = h.build().await;
    for uri in [
        "/api/v1/models",
        "/api/v1/runs/run_x/events",
        "/api/v1/sessions/ses_x/events",
    ] {
        let (status, _, body) = app.request(Method::GET, uri, None, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        assert_envelope(&body, "ACCESS_DENIED");
    }
    let (status, _, body) = app
        .request(Method::POST, "/api/v1/models/refresh", None, &[])
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_envelope(&body, "ACCESS_DENIED");

    let (status, body) = app
        .auth(Method::GET, "/api/v1/runs/run_missing/events", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");
    let (status, body) = app
        .auth(Method::GET, "/api/v1/sessions/ses_missing/events", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_envelope(&body, "NOT_FOUND");

    // Malformed cursor types are rejected with the unified error envelope.
    let session = seed_session(&app, "Bad cursor").await;
    let uri = format!("/api/v1/sessions/{}/events?after_seq=abc", session.id);
    let (status, body) = app.auth(Method::GET, &uri, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_envelope(&body, "CONFIGURATION_INVALID");
}

#[tokio::test]
async fn startup_recovery_emits_persisted_terminal_events_for_interrupted_runs() {
    let app = Harness::new().build().await;
    let store = app.runtime.store();
    let session = seed_session(&app, "Recovered session").await;
    let with_session = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    let missing_session_id = SessionId::from_string("ses_missing_after_restart");
    let missing_session = seed_run(
        &app,
        RunId::new(),
        Some(&missing_session_id),
        RunStatus::Pending,
    )
    .await;
    let no_session = seed_run(&app, RunId::new(), None, RunStatus::Running).await;

    // Mirrors the hydration performed by `RouterRuntime::builder().build()`.
    app.runtime.hydrate_from_store().await.unwrap();

    for (run_id, expected_session) in [
        (&with_session, Some(&session.id)),
        (&missing_session, None),
        (&no_session, None),
    ] {
        let run = store.get_run(run_id).await.unwrap().unwrap();
        assert_eq!(run.status, RunStatus::Failed);
        assert_eq!(
            run.error
                .as_ref()
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str),
            Some("interrupted by process restart")
        );
        let events = store.list_ide_run_events(run_id, 0, 10).await.unwrap();
        assert_eq!(events.len(), 1, "exactly one terminal event for {run_id}");
        let event = &events[0];
        assert_eq!(event.event_type, "run.failed");
        assert_eq!(event.seq, 1);
        assert_eq!(event.run_id.as_ref(), Some(run_id));
        assert_eq!(event.session_id.as_ref(), expected_session, "run {run_id}");
        assert_eq!(event.payload["status"], "failed");
        assert_eq!(event.payload["error"]["code"], "INTERNAL_ERROR");
        assert_eq!(
            event.payload["error"]["message"],
            "interrupted by process restart"
        );
        assert!(event.is_terminal());
    }

    // The recovered run.failed event is replayable and closes the run stream.
    let mut sse = app
        .sse(&format!("/api/v1/runs/{with_session}/events"))
        .await;
    let block = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("recovered run.failed");
    let events = store
        .list_ide_run_events(&with_session, 0, 10)
        .await
        .unwrap();
    let event_id = events[0].id.to_string();
    assert_eq!(block.id.as_deref(), Some(event_id.as_str()));
    assert_eq!(block.event.as_deref(), Some("run.failed"));
    let data = block.json();
    assert_eq!(data["session_id"], session.id.to_string());
    assert_eq!(data["payload"]["error"]["code"], "INTERNAL_ERROR");
    sse.expect_end(Duration::from_secs(5)).await;

    // The session stream sees only the run that is attached to this session.
    let mut sse = app
        .sse(&format!("/api/v1/sessions/{}/events", session.id))
        .await;
    let block = sse
        .next_event(Duration::from_secs(5))
        .await
        .expect("session stream recovered event");
    assert_eq!(block.id.as_deref(), Some(event_id.as_str()));
    assert_eq!(block.event.as_deref(), Some("run.failed"));
    sse.assert_no_event(Duration::from_millis(100)).await;

    // Idempotent: a second hydration emits nothing new.
    app.runtime.hydrate_from_store().await.unwrap();
    for run_id in [&with_session, &missing_session, &no_session] {
        assert_eq!(
            store
                .list_ide_run_events(run_id, 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
    }
    app.shutdown();
    sse.expect_end(Duration::from_secs(5)).await;
}

// ---------------------------------------------------------------------------
// Phase 2: retention / cleanup
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cleanup_prunes_expired_and_terminal_ephemeral_events_only() {
    let app = Harness::new().build().await;
    let store = app.runtime.store();
    let session = seed_session(&app, "Retention").await;
    let now = chrono::Utc::now();
    let ancient = now - chrono::Duration::days(40);
    let old = now - chrono::Duration::hours(2);
    let fresh = now - chrono::Duration::minutes(5);

    let running = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Running).await;
    let pending = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Pending).await;
    let orphan_run = RunId::new(); // never saved in `runs`

    let mut pruned = Vec::new();
    let mut kept = Vec::new();

    // Past the retention window: every type goes, regardless of run state.
    pruned.push(
        append_event_at(
            &app,
            "message.delta",
            Some(&session.id),
            Some(&running),
            json!({}),
            ancient,
        )
        .await,
    );
    pruned.push(
        append_event_at(
            &app,
            "run.completed",
            Some(&session.id),
            Some(&running),
            json!({}),
            ancient,
        )
        .await,
    );
    pruned.push(
        append_event_at(
            &app,
            "future.unknown",
            Some(&session.id),
            None,
            json!({}),
            ancient,
        )
        .await,
    );
    pruned.push(
        append_event_at(
            &app,
            "message.delta",
            Some(&session.id),
            None,
            json!({}),
            ancient,
        )
        .await,
    );

    // Within retention, past the ephemeral grace: only ephemeral events of
    // terminal runs are pruned.
    for status in [
        RunStatus::Completed,
        RunStatus::Failed,
        RunStatus::Cancelled,
        RunStatus::TimedOut,
    ] {
        let terminal = seed_run(&app, RunId::new(), Some(&session.id), status).await;
        for kind in ["message.delta", "tool_call.updated", "plan.updated"] {
            pruned.push(
                append_event_at(
                    &app,
                    kind,
                    Some(&session.id),
                    Some(&terminal),
                    json!({}),
                    old,
                )
                .await,
            );
        }
        // Critical and unknown types of the same terminal run stay.
        for kind in ["message.completed", "run.completed", "future.event"] {
            kept.push(
                append_event_at(
                    &app,
                    kind,
                    Some(&session.id),
                    Some(&terminal),
                    json!({}),
                    old,
                )
                .await,
            );
        }
        // Ephemeral events still within the grace window stay.
        kept.push(
            append_event_at(
                &app,
                "message.delta",
                Some(&session.id),
                Some(&terminal),
                json!({}),
                fresh,
            )
            .await,
        );
    }
    // Non-terminal runs, orphan runs and session-only events keep ephemerals.
    kept.push(
        append_event_at(
            &app,
            "message.delta",
            Some(&session.id),
            Some(&running),
            json!({}),
            old,
        )
        .await,
    );
    kept.push(
        append_event_at(
            &app,
            "plan.updated",
            Some(&session.id),
            Some(&pending),
            json!({}),
            old,
        )
        .await,
    );
    kept.push(
        append_event_at(
            &app,
            "tool_call.updated",
            Some(&session.id),
            Some(&orphan_run),
            json!({}),
            old,
        )
        .await,
    );
    kept.push(
        append_event_at(
            &app,
            "message.delta",
            Some(&session.id),
            None,
            json!({}),
            old,
        )
        .await,
    );
    kept.push(
        append_event_at(
            &app,
            "run.started",
            Some(&session.id),
            Some(&running),
            json!({}),
            fresh,
        )
        .await,
    );

    let config = IdeConfig::new(&app.dir); // defaults: 30 days, 1 hour grace
    let removed = crate::ide::cleanup::run_cleanup(&app.runtime, &config).await;
    let expected_pruned = (4 + 4 * 3) as u64;
    assert_eq!(
        removed,
        expected_pruned,
        "pruned={} kept={}",
        pruned.len(),
        kept.len()
    );
    assert_eq!(pruned.len(), expected_pruned as usize);
    for event in &pruned {
        assert!(
            store.get_ide_event(&event.id).await.unwrap().is_none(),
            "should be pruned: {} {}",
            event.event_type,
            event.timestamp
        );
    }
    for event in &kept {
        assert!(
            store.get_ide_event(&event.id).await.unwrap().is_some(),
            "should be kept: {} {}",
            event.event_type,
            event.timestamp
        );
    }
    assert_eq!(
        store
            .list_ide_session_events(&session.id, 0, 1000)
            .await
            .unwrap()
            .len(),
        kept.len()
    );
    // Idempotent second pass.
    assert_eq!(
        crate::ide::cleanup::run_cleanup(&app.runtime, &config).await,
        0
    );
}

#[tokio::test]
async fn spawn_cleanup_runs_first_pass_immediately_and_stops_on_shutdown() {
    let app = Harness::new().build().await;
    let store = app.runtime.store();
    let session = seed_session(&app, "Cleanup task").await;
    let run = seed_run(&app, RunId::new(), Some(&session.id), RunStatus::Cancelled).await;
    let now = chrono::Utc::now();
    let ancient = append_event_at(
        &app,
        "message.completed",
        Some(&session.id),
        Some(&run),
        json!({}),
        now - chrono::Duration::days(40),
    )
    .await;
    let kept = append_event_at(
        &app,
        "message.completed",
        Some(&session.id),
        Some(&run),
        json!({}),
        now - chrono::Duration::hours(2),
    )
    .await;

    let config = Arc::new(IdeConfig::new(&app.dir)); // 1 hour cleanup interval
    let (tx, rx) = tokio::sync::watch::channel(false);
    let handle =
        crate::ide::cleanup::spawn_cleanup(Arc::clone(&app.runtime), Arc::clone(&config), rx);

    // The interval's first tick is immediate, so the ancient event is pruned
    // without waiting for the (hourly) interval.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if store.get_ide_event(&ancient.id).await.unwrap().is_none() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "cleanup first tick did not run immediately"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(store.get_ide_event(&kept.id).await.unwrap().is_some());
    assert!(
        !handle.is_finished(),
        "cleanup task should stay alive until the next interval or shutdown"
    );

    let _ = tx.send(true);
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("cleanup task did not stop on shutdown");
    assert!(joined.is_ok(), "cleanup task exited cleanly");

    // A task spawned with shutdown already set exits without a pass.
    let (_stale_tx, stale_rx) = tokio::sync::watch::channel(true);
    let handle = crate::ide::cleanup::spawn_cleanup(Arc::clone(&app.runtime), config, stale_rx);
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("cleanup task ignored an already-set shutdown");
    assert!(joined.is_ok());

    // Dropping the shutdown sender also stops the task.
    let (dropped_tx, dropped_rx) = tokio::sync::watch::channel(false);
    let handle = crate::ide::cleanup::spawn_cleanup(
        Arc::clone(&app.runtime),
        Arc::new(IdeConfig::new(&app.dir)),
        dropped_rx,
    );
    drop(dropped_tx);
    let joined = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("cleanup task did not stop when the shutdown sender dropped");
    assert!(joined.is_ok());
}
