//! RouterAi HTTP API + embedded Web Console.

mod api;
mod credentials;
mod extensions_catalog;
mod ide;
mod pricing;
mod providers_config;
mod providers_import;
mod static_files;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::routing::get;
use axum::Router;
use clap::Parser;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;
use tracing_subscriber::EnvFilter;

use crate::api::AppState;
use crate::credentials::{build_ai_client, data_dir, routerai_db_path};
use routerai::{RouterRuntime, SqliteStore};
use routerai_adapters::webhook::{HttpWebhookSink, WebhookSinkConfig};

#[derive(Debug, Parser)]
#[command(name = "routerai-server", about = "RouterAi API + Web Console")]
struct Args {
    /// Listen port.
    #[arg(long, short = 'p', env = "ROUTERAI_PORT", default_value_t = 8080)]
    port: u16,

    /// Listen host / interface.
    #[arg(long, env = "ROUTERAI_HOST", default_value = "127.0.0.1")]
    host: String,

    /// Full bind address (`host:port`). Overrides `--host` / `--port` when set.
    #[arg(long, env = "ROUTERAI_BIND")]
    bind: Option<String>,

    /// Serve Console from this directory instead of the embedded build (dev override).
    #[arg(long, env = "ROUTERAI_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// Directory for secrets + credentials metadata (`ROUTERAI_DATA_DIR`).
    #[arg(long, env = "ROUTERAI_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Price sheet (default `<data dir>/pricing.toml`). Models without an entry
    /// are refused before any request is sent.
    #[arg(long, env = "ROUTERAI_PRICING_FILE")]
    pricing_file: Option<PathBuf>,

    /// OpenCode-style provider/model configuration JSON (default
    /// `<data dir>/providers.json` when present; `ROUTERAI_PROVIDERS_CONFIG`).
    #[arg(long, env = "ROUTERAI_PROVIDERS_CONFIG")]
    providers_config: Option<PathBuf>,

    /// Directory scanned for skill packages (default `<data dir>/skills`,
    /// `ROUTERAI_SKILLS_DIR`).
    #[arg(long, env = "ROUTERAI_SKILLS_DIR")]
    skills_dir: Option<PathBuf>,

    /// Runtime-editable MCP servers JSON (default `<data dir>/mcp.json`,
    /// `ROUTERAI_MCP_CONFIG`). Contains bearer tokens, written with mode 0600.
    #[arg(long, env = "ROUTERAI_MCP_CONFIG")]
    mcp_config: Option<PathBuf>,

    /// Optional allow-list root: IDE projects must live inside it
    /// (`ROUTERAI_WORKSPACE_ROOT`).
    #[arg(long, env = "ROUTERAI_WORKSPACE_ROOT")]
    workspace_root: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let args = Args::parse();
    let addr: SocketAddr = if let Some(bind) = &args.bind {
        bind.parse()?
    } else {
        format!("{}:{}", args.host, args.port).parse()?
    };

    let data = args.data_dir.unwrap_or_else(data_dir);
    tokio::fs::create_dir_all(&data).await?;
    let db_path = routerai_db_path(&data);
    let pricing_path = args
        .pricing_file
        .clone()
        .unwrap_or_else(|| pricing::default_pricing_path(&data));
    let prices = pricing::load_price_sheet(&pricing_path).await?;
    let secrets_key = credentials::secret_store_key(&data).await?;
    let ai = build_ai_client(&data, &prices, &secrets_key).await?;
    // Operator-managed providers/models (OpenCode-style JSON): registers
    // OpenAI-compatible adapters, model metadata and zero-cost pricing for
    // configured models that the price sheet does not price.
    let mut providers_default_model: Option<(String, String, routerai::ide::ContextLevel)> = None;
    let providers_path = providers_config::config_path(&data, args.providers_config.as_deref());
    let mut providers_required = args.providers_config.is_some();
    if providers_required {
        // Explicit flag: must exist.
    } else if let Ok(raw) = std::env::var(providers_config::PROVIDERS_CONFIG_ENV) {
        providers_required = !raw.trim().is_empty();
    }
    let loaded_providers_config =
        match providers_config::ProvidersConfig::load(&providers_path, providers_required).await {
            Ok(Some(cfg)) => {
                providers_default_model = cfg.default_model_parts();
                let report = cfg.apply(&ai).await;
                tracing::info!(
                    path = %providers_path.display(),
                    providers = ?report.providers,
                    models = report.models.len(),
                    skipped = ?report.skipped,
                    "providers config loaded"
                );
                cfg
            }
            Ok(None) => {
                tracing::info!(
                    path = %providers_path.display(),
                    "providers config not found; starting with no configured providers"
                );
                providers_config::ProvidersConfig::default()
            }
            Err(err) => {
                return Err(
                    format!("invalid providers config {}: {err}", providers_path.display())
                        .into(),
                );
            }
        };
    let provider_config = Arc::new(crate::ide::providers::ProviderConfigState::new(
        providers_path,
        loaded_providers_config,
    ));
    tracing::info!(
        data_dir = %data.display(),
        providers = ai.provider_summaries().len(),
        "AiClient ready"
    );

    let store =
        Arc::new(SqliteStore::connect(&format!("sqlite://{}?mode=rwc", db_path.display())).await?);
    tracing::info!(db = %db_path.display(), "RouterAi SQLite store ready");

    let prices = Arc::new(prices);
    let mut ide_config = routerai::ide::IdeConfig::new(&data);
    if let Some(root) = args.workspace_root.clone() {
        ide_config = ide_config.with_workspace_root(root);
    }
    if let Ok(raw) = std::env::var("ROUTERAI_DEFAULT_MODEL") {
        let parsed = providers_config::ProvidersConfig {
            model: Some(raw.trim().to_string()),
            ..Default::default()
        };
        if let Some((provider, model, level)) = parsed.default_model_parts() {
            ide_config = ide_config.with_default_model_and_level(provider, model, level);
        }
    } else if let Some((provider, model, level)) = &providers_default_model {
        ide_config = ide_config.with_default_model_and_level(
            provider.clone(),
            model.clone(),
            *level,
        );
    }
    if let Ok(raw) = std::env::var("ROUTERAI_ALLOWED_ORIGINS") {
        ide_config.allowed_origins = routerai::ide::IdeConfig::parse_origins(&raw);
    }
    if let Ok(raw) = std::env::var("ROUTERAI_MAX_CONCURRENT_RUNS") {
        match routerai::ide::IdeConfig::parse_positive_u64(&raw) {
            Some(value) => ide_config.max_concurrent_runs = value.min(usize::MAX as u64) as usize,
            None => tracing::warn!(
                env = "ROUTERAI_MAX_CONCURRENT_RUNS",
                value = %raw,
                "ignoring invalid positive-integer env override; using default"
            ),
        }
    }
    for (env_name, slot) in [
        (
            "ROUTERAI_EVENT_RETENTION_DAYS",
            &mut ide_config.event_retention_days,
        ),
        (
            "ROUTERAI_EPHEMERAL_EVENT_GRACE_SECS",
            &mut ide_config.ephemeral_event_grace_secs,
        ),
        (
            "ROUTERAI_EVENT_CLEANUP_INTERVAL_SECS",
            &mut ide_config.event_cleanup_interval_secs,
        ),
        (
            "ROUTERAI_APPROVAL_TIMEOUT_SECS",
            &mut ide_config.approval_timeout_secs,
        ),
        (
            "ROUTERAI_DRAIN_TIMEOUT_SECS",
            &mut ide_config.drain_timeout_secs,
        ),
        (
            "ROUTERAI_BACKUP_INTERVAL_SECS",
            &mut ide_config.backup_interval_secs,
        ),
    ] {
        if let Ok(raw) = std::env::var(env_name) {
            match routerai::ide::IdeConfig::parse_positive_u64(&raw) {
                Some(value) => *slot = value,
                None => tracing::warn!(
                    env = env_name,
                    value = %raw,
                    "ignoring invalid positive-integer env override; using default"
                ),
            }
        }
    }
    // Phase 5: body limit, run rate limit, backup retention and backup dir.
    if let Ok(raw) = std::env::var("ROUTERAI_MAX_BODY_BYTES") {
        match raw.trim().parse::<usize>() {
            Ok(value) if value > 0 => ide_config.max_body_bytes = value,
            _ => tracing::warn!(
                env = "ROUTERAI_MAX_BODY_BYTES",
                value = %raw,
                "ignoring invalid positive-integer env override; using default"
            ),
        }
    }
    if let Ok(raw) = std::env::var("ROUTERAI_BACKUP_RETENTION") {
        match raw.trim().parse::<usize>() {
            Ok(value) if value > 0 => ide_config.backup_retention = value,
            _ => tracing::warn!(
                env = "ROUTERAI_BACKUP_RETENTION",
                value = %raw,
                "ignoring invalid positive-integer env override; using default"
            ),
        }
    }
    if let Ok(raw) = std::env::var("ROUTERAI_BACKUP_DIR") {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") || trimmed == "0" {
            ide_config.backup_enabled = false;
            ide_config.backup_dir = None;
        } else if trimmed.eq_ignore_ascii_case("false") || trimmed.eq_ignore_ascii_case("off") {
            ide_config.backup_enabled = false;
        } else {
            ide_config.backup_enabled = true;
            ide_config.backup_dir = Some(PathBuf::from(trimmed));
        }
    }
    // `ROUTERAI_RUN_RATE_LIMIT_MAX=0` disables the limiter.
    if let Ok(raw) = std::env::var("ROUTERAI_RUN_RATE_LIMIT_MAX") {
        match raw.trim().parse::<u64>() {
            Ok(value) => ide_config.run_rate_limit_max = value,
            Err(_) => tracing::warn!(
                env = "ROUTERAI_RUN_RATE_LIMIT_MAX",
                value = %raw,
                "ignoring invalid non-negative-integer env override; using default"
            ),
        }
    }
    if let Ok(raw) = std::env::var("ROUTERAI_RUN_RATE_LIMIT_WINDOW_SECS") {
        match routerai::ide::IdeConfig::parse_positive_u64(&raw) {
            Some(value) => ide_config.run_rate_limit_window_secs = value,
            None => tracing::warn!(
                env = "ROUTERAI_RUN_RATE_LIMIT_WINDOW_SECS",
                value = %raw,
                "ignoring invalid positive-integer env override; using default"
            ),
        }
    }
    // Phase 6: external MCP servers and LSP servers.
    if let Ok(raw) = std::env::var("ROUTERAI_MCP_SERVERS") {
        if !raw.trim().is_empty() {
            match routerai_mcp::McpClientConfig::parse_json(&raw) {
                Ok(parsed) => ide_config.mcp_servers = parsed.servers,
                Err(err) => tracing::warn!(
                    env = "ROUTERAI_MCP_SERVERS",
                    error = %err,
                    "ignoring invalid MCP server configuration; MCP disabled"
                ),
            }
        }
    }
    if let Ok(raw) = std::env::var("ROUTERAI_LSP_SERVERS") {
        if !raw.trim().is_empty() {
            match rtools::diagnostics::lsp::LspServerConfig::parse_env_json(&raw) {
                Ok(parsed) => ide_config.lsp_servers = parsed,
                Err(err) => tracing::warn!(
                    env = "ROUTERAI_LSP_SERVERS",
                    error = %err,
                    "ignoring invalid LSP server configuration; diagnostics.lsp disabled"
                ),
            }
        }
    }
    // Skills are always discovered from a directory (`<data>/skills` by
    // default) so catalog-installed skills are picked up at startup and
    // can be installed/removed at runtime.
    let skills_dir = args
        .skills_dir
        .clone()
        .unwrap_or_else(|| data.join("skills"));
    let runtime = {
        let mut builder = RouterRuntime::builder()
            .ai(Arc::clone(&ai))
            .store(store.clone() as Arc<dyn routerai::Store>)
            .max_concurrent_runs(ide_config.max_concurrent_runs)
            .workspace_root(ide_config.workspace_root.clone())
            .approval_timeout_secs(ide_config.approval_timeout_secs);
        if let Err(err) = tokio::fs::create_dir_all(&skills_dir).await {
            tracing::warn!(
                skills_dir = %skills_dir.display(),
                error = %err,
                "cannot create skills directory"
            );
        }
        tracing::info!(skills_dir = %skills_dir.display(), "discovering skills");
        builder = builder.discover_skills(skills_dir.clone());
        if !ide_config.mcp_servers.is_empty() {
            tracing::info!(
                servers = ide_config.mcp_servers.len(),
                "connecting MCP servers"
            );
            builder = builder.mcp_servers(ide_config.mcp_servers.clone());
        }
        Arc::new(builder.build().await?)
    };
    // Stored (runtime-editable) MCP servers from `<data>/mcp.json`: connect
    // them at startup alongside the operator `ROUTERAI_MCP_SERVERS`.
    let mcp_config_path = args
        .mcp_config
        .clone()
        .unwrap_or_else(|| data.join("mcp.json"));
    let stored_mcp_servers = match crate::ide::extensions::load_mcp_config(&mcp_config_path).await {
        Ok(servers) => servers,
        Err(err) => {
            tracing::warn!(
                path = %mcp_config_path.display(),
                error = %err,
                "ignoring invalid MCP config; stored MCP servers disabled"
            );
            Vec::new()
        }
    };
    if !stored_mcp_servers.is_empty() {
        tracing::info!(
            servers = stored_mcp_servers.len(),
            path = %mcp_config_path.display(),
            "connecting stored MCP servers"
        );
        crate::ide::extensions::connect_stored_servers(&runtime, &stored_mcp_servers).await;
    }
    let mcp_config = Arc::new(crate::ide::extensions::McpConfigState::new(
        mcp_config_path,
        ide_config.mcp_servers.clone(),
        stored_mcp_servers,
    ));
    tracing::info!(
        skills = runtime.skills().list().await.len(),
        max_concurrent_runs = runtime.runs().max_concurrent_runs(),
        "skills ready"
    );

    let sink = Arc::new(HttpWebhookSink::new(
        runtime.sinks().clone(),
        WebhookSinkConfig::default(),
    )?);
    runtime.sinks().add_sink(sink).await;

    // Local client: token login is removed; no bearer token is created or
    // required. `AuthState::new(None)` makes `auth_middleware` a pass-through
    // and `/api/v1/auth/login` reports `auth_enabled: false`.
    ide_config.auth_enabled = false;
    tracing::info!("local client mode: bearer-token authentication disabled");
    ide_config.schema_version = store.schema_version().await.unwrap_or(0);

    let data_for_state = data.clone();

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let auth_state = crate::ide::AuthState::new(None);
    let ide_config = Arc::new(ide_config);

    // IDE routes are registered before `api::router(state)` consumes `state`.
    let ide_state = crate::ide::IdeState {
        runtime: Arc::clone(&runtime),
        config: Arc::clone(&ide_config),
        prices: Arc::clone(&prices),
        started_at: chrono::Utc::now(),
        shutdown: shutdown_rx.clone(),
        auth: auth_state.clone(),
        // With auth disabled there is no per-client identity (every local
        // browser shares 127.0.0.1), so the limiter is bypassed unless the
        // operator explicitly set ROUTERAI_RUN_RATE_LIMIT_MAX.
        rate_limiter: Arc::new(crate::ide::rate_limit::RunRateLimiter::new(
            crate::ide::routes::effective_run_rate_limit(&ide_config),
            ide_config.run_rate_limit_window(),
        )),
        peer_addr: None,
        providers: Arc::clone(&provider_config),
        catalog: Arc::new(crate::extensions_catalog::ExtensionsCatalog::new()),
        mcp_config,
        skills_dir,
    };
    let ide_router = crate::ide::routes::router(ide_state);
    let cleanup_handle = crate::ide::cleanup::spawn_cleanup(
        Arc::clone(&runtime),
        Arc::clone(&ide_config),
        shutdown_rx.clone(),
    );
    let backup_handle = crate::ide::backup::spawn_backup(
        Arc::clone(&runtime),
        Arc::clone(&ide_config),
        shutdown_rx,
    );

    let webhook_secret = std::env::var("ROUTERAI_WEBHOOK_SECRET").ok();
    let state = AppState {
        runtime: Arc::clone(&runtime),
        webhook_secret,
        credentials_path: credentials::credentials_path(&data_for_state),
        prices: Arc::clone(&prices),
    };

    let api = api::router(state).merge(ide_router);
    let app = build_app(api, args.web_dir.as_deref())
        .layer(axum::extract::DefaultBodyLimit::max(
            ide_config.max_body_bytes(),
        ))
        .layer(axum::middleware::from_fn_with_state(
            auth_state,
            crate::ide::auth_middleware,
        ))
        .layer(axum::middleware::from_fn(
            crate::ide::error_envelope_middleware,
        ))
        .layer(cors_layer(&ide_config.allowed_origins))
        .layer(TraceLayer::new_for_http());

    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(
        %addr,
        console = static_files::has_console(),
        auth_enabled = ide_config.auth_enabled,
        schema_version = ide_config.schema_version,
        max_body_bytes = ide_config.max_body_bytes(),
        run_rate_limit_max = ide_config.run_rate_limit_max,
        "routerai-server listening"
    );
    // `ConnectInfo` gives handlers the peer address for rate limiting.
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    let serve_result = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_tx.clone()))
        .await;
    let _ = shutdown_tx.send(true);
    // Phase 5: stop accepting new runs, cancel active ones and wait (bounded)
    // for their terminal state to be persisted.
    let drain = runtime.runs().drain(ide_config.drain_timeout()).await;
    tracing::info!(
        cancelled = drain.cancelled,
        remaining = drain.remaining,
        waited_ms = drain.waited_ms,
        completed = drain.completed,
        "active IDE runs drained"
    );
    // Phase 4: tear down every live terminal session so no child process
    // outlives the server.
    rtools::terminal::stop_all_sessions();
    match cleanup_handle.await {
        Ok(()) => {}
        Err(err) => tracing::warn!(error = %err, "IDE event cleanup task stopped unexpectedly"),
    }
    match backup_handle.await {
        Ok(()) => {}
        Err(err) => tracing::warn!(error = %err, "IDE backup task stopped unexpectedly"),
    }
    serve_result?;
    tracing::info!("routerai-server shut down gracefully");
    Ok(())
}

/// Cross-origin policy: explicit allow-list only. With no configured origins no
/// `Access-Control-Allow-Origin` header is ever sent (same-origin Console only).
fn cors_layer(allowed_origins: &[String]) -> CorsLayer {
    use axum::http::{header, HeaderValue, Method};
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

/// Resolve when the process receives Ctrl+C, or SIGTERM on Unix, then flip the
/// shutdown watch so SSE streams and the cleanup task finish promptly.
async fn shutdown_signal(shutdown_tx: tokio::sync::watch::Sender<bool>) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    let _ = shutdown_tx.send(true);
}

fn build_app(api: Router, web_dir: Option<&std::path::Path>) -> Router {
    if let Some(dir) = web_dir {
        let index = dir.join("index.html");
        return api.fallback_service(ServeDir::new(dir).not_found_service(ServeFile::new(index)));
    }
    api.fallback(get(static_files::static_handler))
}
