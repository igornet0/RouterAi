//! Runtime-editable provider/model configuration (`/api/v1/providers/config`).
//!
//! The settings panel in the client edits the same OpenCode-style
//! `providers.json` that the server loads at startup:
//!
//! * `GET  /api/v1/providers/config` — current config with secrets redacted
//!   (`settings.hasApiKey`) plus the built-in provider catalog;
//! * `PUT  /api/v1/providers/config` — replace the config atomically, persist
//!   it to disk and reconcile the live `AiClient` (register/unregister
//!   providers, models and auto zero-cost prices).
//!
//! API keys are never returned by the API. On update, omitting `apiKey` for a
//! provider keeps the stored secret; sending an empty string (or `null`)
//! removes it.

use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::Json;
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;
use universal_ai::{AiClient, ModelId, ProviderId};

use crate::ide::error::{ApiError, ApiJson};
use crate::ide::routes::IdeState;
use crate::pricing::PriceSheet;
use crate::providers_config::ProvidersConfig;

/// Effective model declarations of a config: `(provider, model_id)` pairs.
fn model_keys(cfg: &ProvidersConfig) -> std::collections::BTreeSet<(String, String)> {
    cfg.model_keys().into_iter().collect()
}

/// Error of a config update: client validation or a persistence/apply failure.
pub enum UpdateError {
    Invalid(String),
    Internal(String),
}

/// Shared, hot-swappable provider configuration.
pub struct ProviderConfigState {
    path: PathBuf,
    current: Mutex<ProvidersConfig>,
    /// Home directory scanned for OpenCode / Cursor / Codex configs.
    import_home: Option<PathBuf>,
}

impl ProviderConfigState {
    pub fn new(path: PathBuf, initial: ProvidersConfig) -> Self {
        Self {
            path,
            current: Mutex::new(initial),
            import_home: crate::providers_import::resolve_import_home(),
        }
    }

    /// Override the home directory scanned for importable agent configs
    /// (tests point this at a fixture home).
    pub fn with_import_home(mut self, home: Option<PathBuf>) -> Self {
        self.import_home = home;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn import_home(&self) -> Option<&Path> {
        self.import_home.as_deref()
    }

    pub async fn current(&self) -> ProvidersConfig {
        self.current.lock().await.clone()
    }

    /// Validate, persist and apply a new configuration. Returns the stored config.
    pub async fn update(
        &self,
        payload: &Value,
        ai: &AiClient,
        prices: &PriceSheet,
    ) -> Result<ProvidersConfig, UpdateError> {
        let mut guard = self.current.lock().await;
        let current = guard.clone();
        let next = parse_payload(&current, payload).map_err(UpdateError::Invalid)?;
        let serialized = serde_json::to_string_pretty(&next)
            .map_err(|e| UpdateError::Internal(format!("cannot serialize providers config: {e}")))?;
        write_config_file(&self.path, &serialized)
            .await
            .map_err(UpdateError::Internal)?;

        reconcile_removed(&current, &next, ai, prices).await;
        let report = next.apply(ai).await;
        if !report.skipped.is_empty() {
            tracing::warn!(
                skipped = ?report.skipped,
                "providers config update: some providers were skipped"
            );
        }
        tracing::info!(
            providers = ?report.providers,
            models = report.models.len(),
            path = %self.path.display(),
            "providers config updated"
        );
        *guard = next.clone();
        Ok(next)
    }
}

/// Build the next config from an API payload. Unknown fields are ignored (like
/// in `providers.json` itself); `apiKey` is merged against the stored config.
pub fn parse_payload(current: &ProvidersConfig, payload: &Value) -> Result<ProvidersConfig, String> {
    let Some(root) = payload.as_object() else {
        return Err("ожидается JSON-объект".into());
    };
    let Some(providers_value) = root.get("providers") else {
        return Err("поле providers обязательно".into());
    };
    let Some(providers_obj) = providers_value.as_object() else {
        return Err("providers должно быть объектом".into());
    };

    let mut sanitized = Map::new();
    for (id, provider_value) in providers_obj {
        let Some(provider_obj) = provider_value.as_object() else {
            return Err(format!("провайдер \"{id}\": ожидается объект"));
        };
        let mut provider = provider_obj.clone();
        let mut settings = provider
            .get("settings")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        // The public view carries a read-only `hasApiKey` flag — drop it.
        settings.remove("hasApiKey");

        let provided_key = settings.remove("apiKey").or_else(|| settings.remove("api_key"));
        match provided_key {
            Some(Value::String(key)) => {
                let trimmed = key.trim();
                if !trimmed.is_empty() {
                    settings.insert("apiKey".into(), Value::String(trimmed.to_string()));
                }
            }
            Some(Value::Null) => {}
            Some(_) => return Err(format!("провайдер \"{id}\": apiKey должен быть строкой")),
            None => {
                // Omitted: keep the stored secret of an existing provider.
                if let Some(existing_key) = current
                    .providers
                    .get(id)
                    .and_then(|p| p.settings.api_key.as_deref())
                    .map(str::trim)
                    .filter(|k| !k.is_empty())
                {
                    settings.insert("apiKey".into(), Value::String(existing_key.to_string()));
                }
            }
        }
        if let Some(Value::String(base_url)) = settings.get("baseURL").cloned() {
            settings.insert("baseURL".into(), Value::String(base_url.trim().to_string()));
        }
        provider.insert("settings".into(), Value::Object(settings));
        if !provider.contains_key("models") {
            provider.insert("models".into(), Value::Object(Map::new()));
        }
        sanitized.insert(id.clone(), Value::Object(provider));
    }

    let model_value = match root.get("model") {
        Some(Value::Null) => Value::Null,
        Some(Value::String(model)) => Value::String(model.trim().to_string()),
        Some(_) => return Err("model должен быть строкой или null".into()),
        None => match &current.model {
            Some(model) => Value::String(model.clone()),
            None => Value::Null,
        },
    };
    let built = json!({ "model": model_value, "providers": Value::Object(sanitized) });
    let config = ProvidersConfig::from_value(built)?;
    validate_config(&config)?;
    Ok(config)
}

fn validate_config(config: &ProvidersConfig) -> Result<(), String> {
    if let Some(model) = &config.model {
        if !model.is_empty() {
            let Some((provider, model_id)) = model.split_once('/') else {
                return Err("model должен иметь вид \"провайдер/модель\"".into());
            };
            let (provider, model_id) = (provider.trim(), model_id.trim());
            // Optional `#default|#low|#medium|#high` context-level suffix.
            let model_id = ProvidersConfig::strip_level_suffix(model_id);
            let Some(entry) = config.providers.get(provider) else {
                return Err(format!("модель по умолчанию ссылается на неизвестного провайдера \"{provider}\""));
            };
            let exists = entry.models.iter().any(|(key, model)| {
                let id = model
                    .model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .unwrap_or(key.as_str());
                id == model_id
            });
            if !exists {
                return Err(format!(
                    "модель по умолчанию \"{model}\" не найдена в конфигурации"
                ));
            }
        }
    }
    for (id, provider) in &config.providers {
        if id.is_empty() || id.len() > 64 {
            return Err("идентификатор провайдера должен быть длиной от 1 до 64 символов".into());
        }
        if !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(format!(
                "провайдер \"{id}\": используйте латиницу, цифры, дефис, точку или подчёркивание"
            ));
        }
        let base_url = provider
            .settings
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| format!("провайдер \"{id}\": укажите baseURL"))?;
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(format!(
                "провайдер \"{id}\": baseURL должен начинаться с http:// или https://"
            ));
        }
        for (key, model) in &provider.models {
            let model_id = model
                .model_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(key.as_str());
            if model_id.trim().is_empty() {
                return Err(format!("провайдер \"{id}\": у модели пустой идентификатор"));
            }
            if let Some(context) = model.limit.context {
                if context == 0 {
                    return Err(format!(
                        "провайдер \"{id}\", модель \"{model_id}\": context должен быть больше нуля"
                    ));
                }
            }
            if let Some(output) = model.limit.output {
                if output == 0 {
                    return Err(format!(
                        "провайдер \"{id}\", модель \"{model_id}\": output должен быть больше нуля"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Drop providers/models that disappeared from the config so `/api/v1/models`
/// and routing only see the new configuration.
async fn reconcile_removed(
    current: &ProvidersConfig,
    next: &ProvidersConfig,
    ai: &AiClient,
    prices: &PriceSheet,
) {
    for provider_id in current.providers.keys() {
        if !next.providers.contains_key(provider_id) {
            ai.unregister_provider(&ProviderId::new(provider_id.clone()));
        }
    }
    let old_models = model_keys(current);
    let new_models = model_keys(next);
    for (provider, model) in old_models.difference(&new_models) {
        let provider_id = ProviderId::new(provider.clone());
        let model_id = ModelId::new(model.clone());
        ai.models().remove(&provider_id, &model_id);
        let in_price_sheet = prices
            .prices
            .iter()
            .any(|entry| entry.provider == *provider && entry.model == *model);
        if !in_price_sheet {
            ai.pricing().remove_price(&provider_id, &model_id);
        }
    }
}

async fn write_config_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("providers.json");
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        // The file contains API keys: keep it owner-only.
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .await
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    use tokio::io::AsyncWriteExt;
    file.write_all(text.as_bytes())
        .await
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    file.flush()
        .await
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    drop(file);
    tokio::fs::rename(&tmp, path)
        .await
        .map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(())
}

fn public_response(config: &ProvidersConfig, path: &Path) -> Value {
    json!({
        "config": config.public_json(),
        "path": path.display().to_string(),
        "catalog": universal_ai::provider_catalog(),
    })
}

/// `GET /api/v1/providers/import/sources`
///
/// Read-only discovery of locally installed OpenCode / Cursor / Codex configs.
/// The preview only exposes provider ids, names, base URLs, model ids and
/// `hasApiKey` — never secrets.
pub(crate) async fn get_import_sources(State(state): State<IdeState>) -> Json<Value> {
    let sources = crate::providers_import::discover_sources(state.providers.import_home()).await;
    let configured: std::collections::BTreeSet<String> = state
        .providers
        .current()
        .await
        .providers
        .keys()
        .cloned()
        .collect();
    let sources: Vec<Value> = sources
        .iter()
        .map(|source| {
            let mut preview = source.preview_json();
            let new_count = source
                .providers
                .keys()
                .filter(|id| !configured.contains(*id))
                .count();
            preview["newProviders"] = json!(new_count);
            preview
        })
        .collect();
    Json(json!({ "sources": sources }))
}

fn parse_import_request(payload: &Value) -> Result<(String, Option<Vec<String>>), String> {
    let root = payload
        .as_object()
        .ok_or_else(|| "ожидается JSON-объект".to_string())?;
    let source = root
        .get("source")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "поле source обязательно".to_string())?;
    let providers = match root.get("providers") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut ids = Vec::with_capacity(items.len());
            for item in items {
                let id = item
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "providers должен быть списком идентификаторов".to_string())?;
                ids.push(id.to_string());
            }
            Some(ids)
        }
        Some(_) => return Err("providers должен быть списком идентификаторов".into()),
    };
    Ok((source.to_string(), providers))
}

/// `POST /api/v1/providers/import`
///
/// Reads the selected local source again on the server, adds providers that
/// are not configured yet (existing ids are reported in `skipped`), persists
/// `providers.json` through the regular update pipeline and reconciles the
/// live `AiClient`. Secrets are written to disk but never returned.
pub(crate) async fn import_provider_source(
    State(state): State<IdeState>,
    ApiJson(payload): ApiJson<Value>,
) -> Result<Json<Value>, ApiError> {
    let (source_id, only) = parse_import_request(&payload).map_err(ApiError::bad_request)?;
    let sources = crate::providers_import::discover_sources(state.providers.import_home()).await;
    let Some(source) = sources.into_iter().find(|source| source.id == source_id) else {
        return Err(ApiError::bad_request(format!(
            "неизвестный источник импорта: {source_id}"
        )));
    };
    if source.paths.is_empty() {
        return Err(ApiError::bad_request(
            "конфигурация источника не найдена на этом компьютере",
        ));
    }
    if let Some(error) = &source.error {
        return Err(ApiError::bad_request(format!(
            "не удалось прочитать конфигурацию {}: {error}",
            source.name
        )));
    }
    let Some(ai) = state.runtime.ai() else {
        return Err(ApiError::service_unavailable(
            "AI client is not configured on the server",
        ));
    };
    let current = state.providers.current().await;
    let merge = crate::providers_import::build_import_payload(&current, &source, only.as_deref());
    if merge.added.is_empty() {
        return Ok(Json(json!({
            "config": current.public_json(),
            "path": state.providers.path().display().to_string(),
            "catalog": universal_ai::provider_catalog(),
            "imported": Vec::<String>::new(),
            "skipped": merge.skipped,
        })));
    }
    let config = state
        .providers
        .update(&merge.payload, ai, &state.prices)
        .await
        .map_err(|err| match err {
            UpdateError::Invalid(message) => ApiError::bad_request(message),
            UpdateError::Internal(message) => {
                tracing::error!(error = %message, "providers import failed");
                ApiError::internal(message)
            }
        })?;
    tracing::info!(
        source = source.id,
        imported = ?merge.added,
        skipped = ?merge.skipped,
        "providers imported from local agent config"
    );
    let mut response = public_response(&config, state.providers.path());
    response["imported"] = json!(merge.added);
    response["skipped"] = json!(merge.skipped);
    Ok(Json(response))
}

/// `GET /api/v1/providers/config`
pub(crate) async fn get_config(State(state): State<IdeState>) -> Json<Value> {
    let config = state.providers.current().await;
    Json(public_response(&config, state.providers.path()))
}

/// `PUT /api/v1/providers/config`
pub(crate) async fn put_config(
    State(state): State<IdeState>,
    ApiJson(payload): ApiJson<Value>,
) -> Result<Json<Value>, ApiError> {
    let Some(ai) = state.runtime.ai() else {
        return Err(ApiError::service_unavailable(
            "AI client is not configured on the server",
        ));
    };
    let config = state
        .providers
        .update(&payload, ai, &state.prices)
        .await
        .map_err(|err| match err {
            UpdateError::Invalid(message) => ApiError::bad_request(message),
            UpdateError::Internal(message) => {
                tracing::error!(error = %message, "providers config update failed");
                ApiError::internal(message)
            }
        })?;
    Ok(Json(public_response(&config, state.providers.path())))
}
