//! Operator-managed provider / model configuration (OpenCode-style JSON).
//!
//! Loaded from the file named by `ROUTERAI_PROVIDERS_CONFIG`, else
//! `<data dir>/providers.json` when present:
//!
//! ```json
//! {
//!   "model": "llamacpp-qwen3/qwen3-8b",
//!   "providers": {
//!     "llamacpp-qwen3": {
//!       "name": "llama.cpp (Qwen3 8B)",
//!       "package": "@opencode/ai/providers/openai-compatible",
//!       "settings": { "baseURL": "http://127.0.0.1:1234/v1" },
//!       "models": {
//!         "qwen3-8b": {
//!           "modelID": "qwen3-8b",
//!           "name": "Qwen3 8B",
//!           "capabilities": { "chat": true, "streaming": true, "tool_calling": true },
//!           "limit": { "context": 32768, "output": 8192 }
//!         }
//!       }
//!     },
//!     "aikeys": {
//!       "name": "AI Keys",
//!       "settings": {
//!         "baseURL": "https://api.example.com/v1",
//!         "apiKey": "<secret>"
//!       },
//!       "models": { "some-model": { "modelID": "some-model", "name": "Some Model" } }
//!     }
//!   }
//! }
//! ```
//!
//! Every provider is registered as an OpenAI-compatible adapter under its
//! configured id; `settings.apiKey` is optional (local servers without auth).
//! Each configured model is registered in the model registry (and, unless the
//! price sheet already prices it, as a zero-cost model so budgeted runs are
//! bounded) so `GET /api/v1/models` and model validation work without live
//! discovery.
//!
//! Secrets from the file are never logged or exposed by the API: only provider
//! ids, model ids and base URLs appear in logs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use routerai::ide::ContextLevel;
use universal_ai::{
    build_provider, build_provider_template, provider::DynProvider, provider_catalog, AiClient,
    ModelCapabilities, ModelId, ModelInfo, ModelPricing, OpenAICompatible, ProviderId, SecretString,
};

/// Default file name inside the data directory.
pub const PROVIDERS_CONFIG_FILE: &str = "providers.json";

/// Environment variable naming the provider configuration file.
pub const PROVIDERS_CONFIG_ENV: &str = "ROUTERAI_PROVIDERS_CONFIG";

/// Path the provider configuration is read from and written to: explicit flag,
/// else env, else `<data dir>/providers.json` (even when the file does not exist
/// yet — the UI saves new providers there).
pub fn config_path(data_dir: &Path, flag: Option<&Path>) -> PathBuf {
    if let Some(path) = flag {
        return path.to_path_buf();
    }
    if let Ok(raw) = std::env::var(PROVIDERS_CONFIG_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    data_dir.join(PROVIDERS_CONFIG_FILE)
}

/// Parsed configuration file.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProvidersConfig {
    /// Default model as `"<provider>/<model>"` (split on the first `/`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Providers keyed by provider id.
    pub providers: BTreeMap<String, ProviderConfig>,
}

/// One provider entry.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProviderConfig {
    /// Human-readable name (display only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Package identifier (informational).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    /// Endpoint settings (`baseURL`, optional `apiKey`, `headers`).
    pub settings: ProviderSettings,
    /// Models keyed by the model id used by the client.
    pub models: BTreeMap<String, ModelConfig>,
}

/// Endpoint settings.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ProviderSettings {
    /// OpenAI-compatible base URL including the version prefix, e.g.
    /// `http://127.0.0.1:1234/v1`.
    #[serde(rename = "baseURL", alias = "baseUrl", alias = "base_url", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Optional static API key.
    #[serde(rename = "apiKey", alias = "api_key", skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Optional extra headers sent with every request.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// One model entry.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ModelConfig {
    /// Model id sent to the provider (defaults to the map key).
    #[serde(rename = "modelID", alias = "modelId", alias = "model_id", alias = "id", skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// Display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Capability flags.
    pub capabilities: ModelCapabilitiesConfig,
    /// Token limits.
    pub limit: ModelLimit,
}

/// Capability flags as written in the config (snake_case or camelCase).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ModelCapabilitiesConfig {
    #[serde(alias = "toolCalling", skip_serializing_if = "Option::is_none")]
    pub tool_calling: Option<bool>,
    #[serde(alias = "structuredOutput", skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embeddings: Option<bool>,
    #[serde(alias = "promptCaching", skip_serializing_if = "Option::is_none")]
    pub prompt_caching: Option<bool>,
}

/// Token limits as written in the config.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ModelLimit {
    /// Context window in tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    /// Max output tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
}

/// Default output bound for a configured model that declares no
/// `limit.output`, so budgeted runs do not fail with `OutputLimitUnknown`.
pub const DEFAULT_CONFIGURED_OUTPUT_TOKENS: u64 = 4096;

impl ProvidersConfig {
    /// Parse a configuration file (tolerant of unknown fields and of
    /// camelCase / snake_case spellings).
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(text).map_err(|e| format!("invalid providers config JSON: {e}"))?;
        Self::from_value(value)
    }

    /// Build from a JSON value.
    pub fn from_value(value: Value) -> Result<Self, String> {
        let mut cfg: ProvidersConfig = serde_json::from_value(value)
            .map_err(|e| format!("invalid providers config: {e}"))?;
        // `model` may also be an object `{ provider, model }`.
        cfg.normalize();
        Ok(cfg)
    }

    fn normalize(&mut self) {
        if let Some(model) = self.model.take() {
            let trimmed = model.trim();
            if !trimmed.is_empty() {
                self.model = Some(trimmed.to_string());
            }
        }
    }

    /// Load from `path`. A missing file is an error only when `required`.
    pub async fn load(path: &Path, required: bool) -> Result<Option<Self>, String> {
        match tokio::fs::read_to_string(path).await {
            Ok(text) => Self::parse(&text).map(Some),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !required => Ok(None),
            Err(err) => Err(format!("cannot read {}: {err}", path.display())),
        }
    }

    /// Default model split into `(provider, model)`, ignoring an optional
    /// `#level` suffix (`provider/model#high`).
    pub fn default_model(&self) -> Option<(String, String)> {
        let (provider, model, _level) = self.default_model_parts()?;
        Some((provider, model))
    }

    /// Default model split into `(provider, model, context_level)`. An optional
    /// `#<level>` suffix (`#default`, `#low`, `#medium`, `#high`) selects the
    /// context level; an unknown suffix is treated as part of the model id.
    pub fn default_model_parts(&self) -> Option<(String, String, ContextLevel)> {
        let raw = self.model.as_deref()?.trim();
        let (provider, rest) = raw.split_once('/')?;
        let (provider, rest) = (provider.trim(), rest.trim());
        let (model, level) = match rest.rsplit_once('#') {
            Some((model, raw_level)) => match ContextLevel::parse(raw_level) {
                Some(level) => (model.trim(), level),
                None => (rest, ContextLevel::Default),
            },
            None => (rest, ContextLevel::Default),
        };
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some((provider.to_string(), model.to_string(), level))
    }

    /// Strip a trailing `#<level>` suffix from a default-model string, if it
    /// names a known context level.
    pub fn strip_level_suffix(raw: &str) -> &str {
        let trimmed = raw.trim();
        match trimmed.rsplit_once('#') {
            Some((model, raw_level)) if ContextLevel::parse(raw_level).is_some() => model.trim(),
            _ => trimmed,
        }
    }

    /// Public (secret-free) JSON view for the settings API. API keys are
    /// replaced with `hasApiKey: true/false` in `settings`.
    pub fn public_json(&self) -> Value {
        let mut providers = serde_json::Map::new();
        for (provider_id, provider) in &self.providers {
            let mut settings = serde_json::Map::new();
            if let Some(base_url) = &provider.settings.base_url {
                settings.insert("baseURL".into(), Value::String(base_url.clone()));
            }
            settings.insert(
                "hasApiKey".into(),
                Value::Bool(
                    provider
                        .settings
                        .api_key
                        .as_deref()
                        .map(|k| !k.trim().is_empty())
                        .unwrap_or(false),
                ),
            );
            if !provider.settings.headers.is_empty() {
                settings.insert(
                    "headers".into(),
                    serde_json::to_value(&provider.settings.headers).unwrap_or(Value::Null),
                );
            }
            let mut models = serde_json::Map::new();
            for (model_key, model) in &provider.models {
                let mut entry = serde_json::Map::new();
                entry.insert(
                    "modelID".into(),
                    Value::String(
                        model
                            .model_id
                            .clone()
                            .unwrap_or_else(|| model_key.clone()),
                    ),
                );
                if let Some(name) = &model.name {
                    entry.insert("name".into(), Value::String(name.clone()));
                }
                entry.insert(
                    "capabilities".into(),
                    serde_json::to_value(&model.capabilities).unwrap_or(Value::Null),
                );
                entry.insert(
                    "limit".into(),
                    serde_json::to_value(&model.limit).unwrap_or(Value::Null),
                );
                models.insert(model_key.clone(), Value::Object(entry));
            }
            providers.insert(
                provider_id.clone(),
                serde_json::json!({
                    "name": provider.name,
                    "package": provider.package,
                    "settings": Value::Object(settings),
                    "models": Value::Object(models),
                }),
            );
        }
        serde_json::json!({
            "model": self.model,
            "providers": Value::Object(providers),
        })
    }

    /// Effective `(provider, model_id)` pairs declared by this config.
    pub fn model_keys(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (provider_id, provider) in &self.providers {
            for (model_key, model) in &provider.models {
                let model_id = model
                    .model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .unwrap_or(model_key.as_str());
                if !model_id.is_empty() {
                    out.push((provider_id.clone(), model_id.to_string()));
                }
            }
        }
        out
    }

    /// Register every configured provider and model on `ai`.
    ///
    /// Providers without a `baseURL` are skipped with a warning. Configured
    /// models are registered in the model registry and, when the price sheet
    /// does not price them, as zero-cost models so the fail-closed budget gate
    /// admits requests (a local / self-hosted model has no per-token bill).
    /// Secrets are never logged.
    pub async fn apply(&self, ai: &AiClient) -> ApplyReport {
        let mut report = ApplyReport::default();
        for (provider_id, provider) in &self.providers {
            let Some(base_url) = provider
                .settings
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
            else {
                tracing::warn!(
                    provider = %provider_id,
                    "providers config: provider has no settings.baseURL; skipped"
                );
                report.skipped.push(provider_id.clone());
                continue;
            };
            let id = ProviderId::new(provider_id.clone());
            let api_key = provider
                .settings
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|key| !key.is_empty());
            // Known providers from the built-in catalog use their native
            // adapters (OpenAI, DeepSeek, Anthropic, Gemini, OpenRouter, xAI);
            // `openai-compatible` and custom ids use the generic
            // OpenAI-compatible adapter with the configured base URL.
            let is_native_catalog = provider_id != "openai-compatible"
                && provider_catalog()
                    .iter()
                    .any(|descriptor| descriptor.id == *provider_id);
            let adapted: Result<DynProvider, universal_ai::AiError> = if is_native_catalog {
                match api_key {
                    Some(key) => build_provider(
                        &id,
                        SecretString::new(key.to_string().into()),
                        Some(base_url),
                        ai.http().clone(),
                    ),
                    None => build_provider_template(&id, Some(base_url), ai.http().clone()),
                }
            } else {
                let mut builder = OpenAICompatible::builder()
                    .base_url(base_url)
                    .provider_id(id.clone())
                    .http(ai.http().clone());
                if let Some(key) = api_key {
                    builder = builder.api_key(SecretString::new(key.to_string().into()));
                }
                for (name, value) in &provider.settings.headers {
                    builder = builder.header(name.clone(), value.clone());
                }
                // `build_keyless` marks the adapter as config-owned: the
                // configured static `apiKey` (when present) is sent, and
                // managed keys stored in the client can never override it or
                // leak to a local endpoint.
                builder
                    .build_keyless()
                    .map(|adapter| std::sync::Arc::new(adapter) as DynProvider)
            };
            match adapted {
                Ok(adapter) => {
                    // The config is the source of truth for this provider:
                    // drop any managed key left from an earlier setup so it
                    // cannot override the configured `apiKey` (or break a
                    // keyless local endpoint).
                    ai.remove_managed_keys(&id).await;
                    ai.register_provider(adapter);
                    report.providers.push(provider_id.clone());
                }
                Err(err) => {
                    tracing::warn!(
                        provider = %provider_id,
                        error = %err,
                        "providers config: cannot register provider; skipped"
                    );
                    report.skipped.push(provider_id.clone());
                    continue;
                }
            }
            for (model_key, model) in &provider.models {
                let model_id = model
                    .model_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .unwrap_or(model_key.as_str());
                if model_id.is_empty() {
                    continue;
                }
                let model_id = ModelId::new(model_id.to_string());
                let capabilities = model.capabilities.to_model_capabilities();
                let max_output_tokens = Some(
                    model
                        .limit
                        .output
                        .filter(|n| *n > 0)
                        .unwrap_or(DEFAULT_CONFIGURED_OUTPUT_TOKENS),
                );
                let context_window = model.limit.context.filter(|n| *n > 0);
                let pricing = if ai.pricing().get_price_sync(&id, &model_id).is_some() {
                    None
                } else {
                    let free = ModelPricing::free(id.clone(), model_id.clone());
                    ai.pricing().upsert(free.clone());
                    Some(free)
                };
                ai.models().register(ModelInfo {
                    id: model_id.clone(),
                    provider: id.clone(),
                    name: Some(
                        model
                            .name
                            .clone()
                            .filter(|n| !n.trim().is_empty())
                            .unwrap_or_else(|| model_key.clone()),
                    ),
                    context_window,
                    max_output_tokens,
                    capabilities,
                    pricing,
                });
                report.models.push((provider_id.clone(), model_id.to_string()));
            }
        }
        report
    }
}

impl ModelCapabilitiesConfig {
    /// Map the config flags onto [`ModelCapabilities`]. Unspecified flags fall
    /// back to a typical chat model (chat, streaming, tool calling).
    pub fn to_model_capabilities(&self) -> ModelCapabilities {
        let default = ModelCapabilities::chat_default();
        ModelCapabilities {
            chat: self.chat.unwrap_or(default.chat),
            streaming: self.streaming.unwrap_or(default.streaming),
            embeddings: self.embeddings.unwrap_or(default.embeddings),
            vision: self.vision.unwrap_or(default.vision),
            tool_calling: self.tool_calling.unwrap_or(default.tool_calling),
            structured_output: self.structured_output.unwrap_or(default.structured_output),
            reasoning: self.reasoning.unwrap_or(default.reasoning),
            prompt_caching: self.prompt_caching.unwrap_or(default.prompt_caching),
        }
    }
}

/// What [`ProvidersConfig::apply`] registered.
#[derive(Debug, Clone, Default)]
pub struct ApplyReport {
    /// Provider ids registered.
    pub providers: Vec<String>,
    /// `(provider, model)` pairs registered.
    pub models: Vec<(String, String)>,
    /// Provider ids skipped (missing base URL or invalid config).
    pub skipped: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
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
                        "capabilities": { "chat": true, "streaming": true, "toolCalling": true },
                        "limit": { "context": 32768, "output": 8192 }
                    }
                }
            },
            "remote": {
                "name": "Remote",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {
                    "baseURL": "https://api.example.com/v1",
                    "apiKey": "sk-test-not-a-real-key"
                },
                "models": {
                    "m1": { "modelID": "m1", "name": "Model One" }
                }
            }
        }
    }"#;

    #[test]
    fn parses_opencode_style_config() {
        let cfg = ProvidersConfig::parse(SAMPLE).unwrap();
        assert_eq!(
            cfg.default_model(),
            Some(("llamacpp-qwen3".to_string(), "qwen3-8b".to_string()))
        );
        assert_eq!(cfg.providers.len(), 2);
        let local = &cfg.providers["llamacpp-qwen3"];
        assert_eq!(
            local.settings.base_url.as_deref(),
            Some("http://127.0.0.1:1234/v1")
        );
        assert!(local.settings.api_key.is_none());
        let model = &local.models["qwen3-8b"];
        assert_eq!(model.model_id.as_deref(), Some("qwen3-8b"));
        assert_eq!(model.limit.context, Some(32768));
        assert_eq!(model.limit.output, Some(8192));
        let caps = model.capabilities.to_model_capabilities();
        assert!(caps.chat && caps.streaming && caps.tool_calling);
        let remote = &cfg.providers["remote"];
        assert!(remote.settings.api_key.is_some());
    }

    #[test]
    fn default_model_splits_on_first_slash_and_rejects_invalid() {
        let cfg = ProvidersConfig {
            model: Some("openrouter/anthropic/claude".into()),
            ..Default::default()
        };
        assert_eq!(
            cfg.default_model(),
            Some(("openrouter".to_string(), "anthropic/claude".to_string()))
        );
        for bad in ["", "noslash", "/model", "provider/"] {
            let cfg = ProvidersConfig {
                model: Some(bad.into()),
                ..Default::default()
            };
            assert_eq!(cfg.default_model(), None, "{bad:?}");
        }
    }

    #[test]
    fn default_model_parses_context_level_suffix() {
        let cfg = ProvidersConfig {
            model: Some("deepseek/deepseek-chat#high".into()),
            ..Default::default()
        };
        assert_eq!(
            cfg.default_model(),
            Some(("deepseek".to_string(), "deepseek-chat".to_string()))
        );
        assert_eq!(
            cfg.default_model_parts(),
            Some((
                "deepseek".to_string(),
                "deepseek-chat".to_string(),
                ContextLevel::High
            ))
        );
        let low = ProvidersConfig {
            model: Some("openrouter/anthropic/claude#low".into()),
            ..Default::default()
        };
        assert_eq!(
            low.default_model_parts(),
            Some((
                "openrouter".to_string(),
                "anthropic/claude".to_string(),
                ContextLevel::Low
            ))
        );
        // No suffix / unknown suffix → default level, suffix kept in the id.
        let plain = ProvidersConfig {
            model: Some("deepseek/deepseek-chat".into()),
            ..Default::default()
        };
        assert_eq!(
            plain.default_model_parts(),
            Some((
                "deepseek".to_string(),
                "deepseek-chat".to_string(),
                ContextLevel::Default
            ))
        );
        let unknown = ProvidersConfig {
            model: Some("deepseek/model#turbo".into()),
            ..Default::default()
        };
        assert_eq!(
            unknown.default_model_parts(),
            Some((
                "deepseek".to_string(),
                "model#turbo".to_string(),
                ContextLevel::Default
            ))
        );
        assert_eq!(
            ProvidersConfig::strip_level_suffix("deepseek/deepseek-chat#medium"),
            "deepseek/deepseek-chat"
        );
        assert_eq!(
            ProvidersConfig::strip_level_suffix("deepseek/model#turbo"),
            "deepseek/model#turbo"
        );
    }

    #[test]
    fn unknown_fields_are_tolerated() {
        let cfg = ProvidersConfig::parse(
            r#"{ "extra": 1, "providers": { "p": { "settings": { "baseURL": "http://x/v1", "timeout": 5 }, "models": { "m": { "foo": "bar" } } } } }"#,
        )
        .unwrap();
        assert!(cfg.providers.contains_key("p"));
        assert!(cfg.providers["p"].models.contains_key("m"));
    }

    #[tokio::test]
    async fn apply_registers_keyless_and_keyed_providers_models_and_free_pricing() {
        let cfg = ProvidersConfig::parse(SAMPLE).unwrap();
        let ai = AiClient::builder().allow_empty_providers().build().unwrap();
        let report = cfg.apply(&ai).await;
        assert_eq!(report.providers.len(), 2, "{report:?}");
        assert!(report.skipped.is_empty());
        let ids: Vec<String> = ai
            .provider_summaries()
            .into_iter()
            .map(|p| p.id.to_string())
            .collect();
        assert!(ids.contains(&"llamacpp-qwen3".to_string()));
        assert!(ids.contains(&"remote".to_string()));
        let models = ai.models().list().await.unwrap();
        let qwen = models
            .iter()
            .find(|m| m.provider.as_str() == "llamacpp-qwen3" && m.id.as_str() == "qwen3-8b")
            .expect("configured model registered");
        assert_eq!(qwen.context_window, Some(32768));
        assert_eq!(qwen.max_output_tokens, Some(8192));
        assert_eq!(qwen.name.as_deref(), Some("Qwen3 8B"));
        // Zero-cost pricing so budgeted runs are bounded.
        let price = ai
            .pricing()
            .get_price_sync(&ProviderId::new("llamacpp-qwen3"), &ModelId::new("qwen3-8b"))
            .expect("configured model priced");
        assert_eq!(price.input_per_million, Some(rust_decimal::Decimal::ZERO));
        assert_eq!(price.output_per_million, Some(rust_decimal::Decimal::ZERO));
        // Model without limit.output gets the default output bound.
        let m1 = models
            .iter()
            .find(|m| m.provider.as_str() == "remote" && m.id.as_str() == "m1")
            .unwrap();
        assert_eq!(m1.max_output_tokens, Some(DEFAULT_CONFIGURED_OUTPUT_TOKENS));
    }

    #[tokio::test]
    async fn existing_price_sheet_entry_is_kept() {
        let cfg = ProvidersConfig::parse(SAMPLE).unwrap();
        let ai = AiClient::builder().allow_empty_providers().build().unwrap();
        ai.pricing()
            .upsert(ModelPricing::per_million(
                ProviderId::new("remote"),
                "m1",
                "1".parse().unwrap(),
                "2".parse().unwrap(),
            ));
        cfg.apply(&ai).await;
        let price = ai
            .pricing()
            .get_price_sync(&ProviderId::new("remote"), &ModelId::new("m1"))
            .unwrap();
        assert_eq!(price.input_per_million, Some("1".parse().unwrap()));
    }

    #[tokio::test]
    async fn provider_without_base_url_is_skipped() {
        let cfg = ProvidersConfig::parse(
            r#"{ "providers": { "nourl": { "models": { "m": {} } } } }"#,
        )
        .unwrap();
        let ai = AiClient::builder().allow_empty_providers().build().unwrap();
        let report = cfg.apply(&ai).await;
        assert_eq!(report.skipped, vec!["nourl".to_string()]);
        assert!(report.providers.is_empty());
    }
}
