//! Import provider/model settings from locally installed coding agents
//! (OpenCode, Cursor, Codex).
//!
//! Detection is read-only and best-effort: the backend looks under the home
//! directory (or `ROUTERAI_IMPORT_HOME`, used by the Docker compose setup) for
//! well-known config files. API keys found in those files are read on the
//! server and written into `providers.json`, but previews only ever expose
//! `hasApiKey` — secrets never leave the server.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use universal_ai::provider_catalog;

use crate::providers_config::{
    ModelCapabilitiesConfig, ModelConfig, ModelLimit, ProviderConfig, ProviderSettings,
    ProvidersConfig,
};

/// Overrides the home directory scanned for local agent configs
/// (Docker compose points this at the read-only host home mount).
pub const IMPORT_HOME_ENV: &str = "ROUTERAI_IMPORT_HOME";

/// Source id for the import API.
pub const SOURCE_OPENCODE: &str = "opencode";
pub const SOURCE_CURSOR: &str = "cursor";
pub const SOURCE_CODEX: &str = "codex";

/// Parsed provider entries of one source.
#[derive(Debug, Clone, Default)]
pub struct ParsedImport {
    pub providers: BTreeMap<String, ProviderConfig>,
    pub default_model: Option<String>,
}

/// One detected local source (config paths + importable providers).
#[derive(Debug, Clone, Default)]
pub struct ImportSource {
    pub id: &'static str,
    pub name: &'static str,
    /// Existing config files found on disk (empty → nothing detected).
    pub paths: Vec<PathBuf>,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub default_model: Option<String>,
    pub error: Option<String>,
}

impl ImportSource {
    fn new(id: &'static str, name: &'static str) -> Self {
        Self {
            id,
            name,
            ..Self::default()
        }
    }

    /// Secret-free preview returned by `GET /api/v1/providers/import/sources`.
    pub fn preview_json(&self) -> Value {
        let providers: Vec<Value> = self
            .providers
            .iter()
            .map(|(id, provider)| {
                json!({
                    "id": id,
                    "name": provider.name.clone().unwrap_or_else(|| id.clone()),
                    "baseURL": provider.settings.base_url.clone().unwrap_or_default(),
                    "modelIds": model_ids(provider),
                    "hasApiKey": provider
                        .settings
                        .api_key
                        .as_deref()
                        .map(|key| !key.trim().is_empty())
                        .unwrap_or(false),
                })
            })
            .collect();
        json!({
            "id": self.id,
            "name": self.name,
            "found": !self.paths.is_empty(),
            "configPaths": self
                .paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
            "providers": providers,
            "defaultModel": self.default_model,
            "error": self.error,
        })
    }
}

/// Outcome of merging an import source into the current config.
#[derive(Debug, Clone)]
pub struct ImportMerge {
    /// Payload for `ProviderConfigState::update` (contains imported secrets).
    pub payload: Value,
    pub added: Vec<String>,
    pub skipped: Vec<String>,
}

/// Home directory to scan: `ROUTERAI_IMPORT_HOME`, then `HOME` / `USERPROFILE`.
pub fn resolve_import_home() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var(IMPORT_HOME_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
}

fn model_ids(provider: &ProviderConfig) -> Vec<String> {
    let mut out = Vec::new();
    for (key, model) in &provider.models {
        let id = model
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(key.as_str());
        if !id.is_empty() && !out.iter().any(|existing| existing == id) {
            out.push(id.to_string());
        }
    }
    out
}

/// OpenCode uses `google` while Click's built-in catalog calls it `gemini`.
fn map_provider_id(raw: &str) -> String {
    match raw.trim() {
        "google" | "google-ai" => "gemini".to_string(),
        other => other.to_string(),
    }
}

fn valid_provider_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn valid_base_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn catalog_entry(id: &str) -> Option<universal_ai::ProviderDescriptor> {
    provider_catalog()
        .into_iter()
        .find(|descriptor| descriptor.id == id)
}

fn catalog_name(id: &str) -> Option<String> {
    catalog_entry(id).map(|descriptor| descriptor.name)
}

/// Known OpenAI-compatible endpoints for providers OpenCode knows about but
/// Click's built-in catalog does not (imported as generic compatible entries).
fn extra_base_url(id: &str) -> Option<&'static str> {
    match id {
        "groq" => Some("https://api.groq.com/openai/v1"),
        "mistral" => Some("https://api.mistral.ai/v1"),
        "together" | "togetherai" => Some("https://api.together.xyz/v1"),
        "fireworks" | "fireworks-ai" => Some("https://api.fireworks.ai/inference/v1"),
        "deepinfra" => Some("https://api.deepinfra.com/v1/openai"),
        "cerebras" => Some("https://api.cerebras.ai/v1"),
        "perplexity" => Some("https://api.perplexity.ai"),
        "moonshot" | "moonshotai" => Some("https://api.moonshot.ai/v1"),
        _ => None,
    }
}

/// Default OpenAI-compatible base URL for a provider id (raw or Click id).
fn default_base_url(raw_id: &str) -> Option<String> {
    let mapped = map_provider_id(raw_id);
    catalog_entry(&mapped)
        .and_then(|descriptor| descriptor.default_base_url)
        .or_else(|| extra_base_url(raw_id).map(str::to_string))
        .or_else(|| extra_base_url(&mapped).map(str::to_string))
}

// ---------------------------------------------------------------------------
// Lenient JSON (OpenCode supports JSONC-ish configs)
// ---------------------------------------------------------------------------

/// Strip `//` and `/* */` comments and trailing commas outside of strings.
fn lenient_json_text(text: &str) -> String {
    let mut no_comments = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            continue;
        }
        if ch == '/' {
            match chars.peek().copied() {
                Some('/') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\n' {
                            no_comments.push('\n');
                            break;
                        }
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    let mut prev = '\0';
                    for next in chars.by_ref() {
                        if prev == '*' && next == '/' {
                            break;
                        }
                        prev = next;
                    }
                    continue;
                }
                _ => {}
            }
        }
        no_comments.push(ch);
    }

    // Remove trailing commas before `}` / `]`, ignoring string literals.
    let mut out = String::with_capacity(no_comments.len());
    let mut chars = no_comments.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == ',' {
            // Look past whitespace for a closing bracket.
            let mut lookahead = chars.clone();
            let is_trailing = loop {
                match lookahead.next() {
                    Some(c) if c.is_whitespace() => continue,
                    Some('}') | Some(']') => break true,
                    _ => break false,
                }
            };
            if is_trailing {
                continue;
            }
        }
        out.push(ch);
    }
    out
}

fn parse_json_lenient(text: &str) -> Result<Value, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(value) => Ok(value),
        Err(_) => {
            let cleaned = lenient_json_text(text);
            serde_json::from_str::<Value>(&cleaned).map_err(|_| "не удалось разобрать JSON".to_string())
        }
    }
}

fn nonempty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn get_str<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(value) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn extract_auth_key(value: &Value) -> Option<String> {
    match value {
        Value::String(raw) => {
            let trimmed = raw.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Object(obj) => {
            // OAuth logins carry refresh/access tokens that Click cannot reuse.
            if obj.get("type").and_then(Value::as_str) == Some("oauth") {
                return None;
            }
            get_str(obj, &["key", "apiKey", "api_key"]).map(str::to_string)
        }
        _ => None,
    }
}

fn lookup_bool(
    caps: Option<&Map<String, Value>>,
    obj: &Map<String, Value>,
    keys: &[&str],
) -> Option<bool> {
    for source in [caps, Some(obj)].into_iter().flatten() {
        for key in keys {
            if let Some(value) = source.get(*key).and_then(Value::as_bool) {
                return Some(value);
            }
        }
    }
    None
}

/// Parse one model entry from OpenCode / Click-style JSON configs.
fn parse_model_entry(key: &str, value: &Value) -> Option<(String, ModelConfig)> {
    let obj = value.as_object()?;
    let model_id = get_str(obj, &["modelID", "modelId", "model_id", "id"])
        .unwrap_or(key)
        .trim();
    if model_id.is_empty() {
        return None;
    }
    let name = get_str(obj, &["name"]).map(str::to_string);
    let caps = obj.get("capabilities").and_then(Value::as_object);
    let capabilities = ModelCapabilitiesConfig {
        tool_calling: lookup_bool(caps, obj, &["tool_calling", "toolCalling", "tool_call", "tools"]),
        structured_output: lookup_bool(caps, obj, &["structured_output", "structuredOutput"]),
        reasoning: lookup_bool(caps, obj, &["reasoning"]),
        vision: lookup_bool(caps, obj, &["vision", "attachment"]),
        chat: lookup_bool(caps, obj, &["chat"]),
        streaming: lookup_bool(caps, obj, &["streaming"]),
        embeddings: lookup_bool(caps, obj, &["embeddings"]),
        prompt_caching: lookup_bool(caps, obj, &["prompt_caching", "promptCaching"]),
    };
    let limit_src = obj.get("limit").and_then(Value::as_object);
    let limit = ModelLimit {
        context: limit_src
            .and_then(|l| l.get("context"))
            .and_then(Value::as_u64),
        output: limit_src
            .and_then(|l| l.get("output"))
            .and_then(Value::as_u64),
    };
    Some((
        model_id.to_string(),
        ModelConfig {
            model_id: Some(model_id.to_string()),
            name,
            capabilities,
            limit,
        },
    ))
}

/// Parse one provider entry from OpenCode-style JSON (`provider` map:
/// `options.baseURL/apiKey`, or Click-style `providers` map: `settings.*`).
fn parse_json_provider(
    raw_id: &str,
    value: &Value,
    auth: &Map<String, Value>,
) -> Option<(String, ProviderConfig)> {
    let obj = value.as_object()?;
    let raw_id = raw_id.trim();
    let id = map_provider_id(raw_id);
    if !valid_provider_id(&id) {
        return None;
    }
    let settings_src = obj.get("settings").and_then(Value::as_object);
    let options_src = obj.get("options").and_then(Value::as_object);

    let pick_str = |keys: &[&str]| -> Option<&str> {
        for source in [settings_src, options_src].into_iter().flatten() {
            if let Some(found) = get_str(source, keys) {
                return Some(found);
            }
        }
        None
    };

    let base_url = pick_str(&["baseURL", "baseUrl", "base_url"])
        .map(str::to_string)
        .or_else(|| default_base_url(raw_id));
    let base_url = base_url?;
    if !valid_base_url(&base_url) {
        return None;
    }

    let mut api_key = pick_str(&["apiKey", "api_key"]).map(str::to_string);
    if api_key.is_none() {
        api_key = auth
            .get(raw_id)
            .or_else(|| auth.get(&id))
            .and_then(extract_auth_key);
    }

    let mut headers = BTreeMap::new();
    for source in [settings_src, options_src].into_iter().flatten() {
        if let Some(Value::Object(map)) = source.get("headers") {
            for (name, header_value) in map {
                if let Some(text) = header_value.as_str() {
                    headers.insert(name.clone(), text.to_string());
                }
            }
        }
    }

    let name = get_str(obj, &["name"])
        .map(str::to_string)
        .or_else(|| catalog_name(&id))
        .unwrap_or_else(|| id.clone());
    let package = get_str(obj, &["package"]).map(str::to_string);

    let mut models = BTreeMap::new();
    if let Some(Value::Object(map)) = obj.get("models") {
        for (model_key, model_value) in map {
            if let Some((model_id, model)) = parse_model_entry(model_key, model_value) {
                models.insert(model_id, model);
            }
        }
    }

    Some((
        id,
        ProviderConfig {
            name: Some(name),
            package,
            settings: ProviderSettings {
                base_url: Some(base_url),
                api_key,
                headers,
            },
            models,
        },
    ))
}

/// Add `provider/model` as the default if the provider imported and the model
/// is declared (adding a model entry when the source only names it as default).
fn apply_default_model(
    root_model: Option<&str>,
    providers: &mut BTreeMap<String, ProviderConfig>,
) -> Option<String> {
    let raw = root_model?.trim();
    let (provider_raw, model) = raw.split_once('/')?;
    let provider_id = map_provider_id(provider_raw.trim());
    let model = model.trim();
    if provider_id.is_empty() || model.is_empty() {
        return None;
    }
    let provider = providers.get_mut(&provider_id)?;
    let exists = provider.models.iter().any(|(key, entry)| {
        let id = entry
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(key.as_str());
        id == model
    });
    if !exists {
        provider.models.insert(
            model.to_string(),
            ModelConfig {
                model_id: Some(model.to_string()),
                name: Some(model.to_string()),
                capabilities: ModelCapabilitiesConfig::default(),
                limit: ModelLimit::default(),
            },
        );
    }
    Some(format!("{provider_id}/{model}"))
}

fn parse_auth_object(auth_text: Option<&str>) -> Map<String, Value> {
    auth_text
        .and_then(|text| parse_json_lenient(text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn json_providers_from_root(
    root: &Value,
    auth: &Map<String, Value>,
    providers: &mut BTreeMap<String, ProviderConfig>,
) -> Option<String> {
    let obj = root.as_object()?;
    // OpenCode's native config uses `provider`; Click-style exports (and this
    // project's own OpenCode profile) use `providers`.
    for key in ["provider", "providers"] {
        if let Some(Value::Object(map)) = obj.get(key) {
            for (raw_id, value) in map {
                if let Some((id, parsed)) = parse_json_provider(raw_id, value, auth) {
                    providers.insert(id, parsed);
                }
            }
        }
    }
    nonempty_str(obj.get("model"))
}

// ---------------------------------------------------------------------------
// OpenCode
// ---------------------------------------------------------------------------

/// Parse OpenCode `opencode.json` (+ optional `auth.json`). With no config
/// text, API-key entries from `auth.json` are still importable via built-in
/// catalog / known base URLs.
pub fn parse_opencode(
    config_text: Option<&str>,
    auth_text: Option<&str>,
) -> Result<ParsedImport, String> {
    let auth = parse_auth_object(auth_text);
    let mut providers: BTreeMap<String, ProviderConfig> = BTreeMap::new();
    let mut root_model: Option<String> = None;

    if let Some(text) = config_text {
        let root = parse_json_lenient(text)?;
        root_model = json_providers_from_root(&root, &auth, &mut providers);

        // Auth-only providers (e.g. `opencode auth login` with no explicit
        // provider block in opencode.json).
        let mut extra = Vec::new();
        for (raw_id, value) in &auth {
            let Some(key) = extract_auth_key(value) else {
                continue;
            };
            let id = map_provider_id(raw_id);
            if !valid_provider_id(&id) || providers.contains_key(&id) {
                continue;
            }
            if let Some(base_url) = default_base_url(raw_id) {
                extra.push((
                    id.clone(),
                    ProviderConfig {
                        name: Some(catalog_name(&id).unwrap_or_else(|| id.clone())),
                        package: None,
                        settings: ProviderSettings {
                            base_url: Some(base_url),
                            api_key: Some(key),
                            headers: BTreeMap::new(),
                        },
                        models: BTreeMap::new(),
                    },
                ));
            }
        }
        providers.extend(extra);
    } else if !auth.is_empty() {
        for (raw_id, value) in &auth {
            let Some(key) = extract_auth_key(value) else {
                continue;
            };
            let id = map_provider_id(raw_id);
            if !valid_provider_id(&id) || providers.contains_key(&id) {
                continue;
            }
            if let Some(base_url) = default_base_url(raw_id) {
                providers.insert(
                    id.clone(),
                    ProviderConfig {
                        name: Some(catalog_name(&id).unwrap_or_else(|| id.clone())),
                        package: None,
                        settings: ProviderSettings {
                            base_url: Some(base_url),
                            api_key: Some(key),
                            headers: BTreeMap::new(),
                        },
                        models: BTreeMap::new(),
                    },
                );
            }
        }
    }

    let default_model = apply_default_model(root_model.as_deref(), &mut providers);
    Ok(ParsedImport {
        providers,
        default_model,
    })
}

// ---------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------

fn toml_str<'a>(table: &'a toml::map::Map<String, toml::Value>, key: &str) -> Option<&'a str> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn codex_auth_key(auth_text: Option<&str>) -> Option<String> {
    let value = parse_json_lenient(auth_text?).ok()?;
    let obj = value.as_object()?;
    for key in ["OPENAI_API_KEY", "openai_api_key", "api_key"] {
        if let Some(raw) = obj.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    // OAuth-only auth.json (`tokens`) is not reusable as an API key.
    None
}

/// Parse Codex `config.toml` (+ optional `auth.json`).
pub fn parse_codex(config_text: Option<&str>, auth_text: Option<&str>) -> Result<ParsedImport, String> {
    let auth_key = codex_auth_key(auth_text);

    let Some(config_text) = config_text else {
        let mut out = ParsedImport::default();
        if let Some(key) = auth_key {
            if let Some(base_url) = default_base_url("openai") {
                out.providers.insert(
                    "openai".to_string(),
                    ProviderConfig {
                        name: catalog_name("openai").or_else(|| Some("OpenAI".to_string())),
                        package: None,
                        settings: ProviderSettings {
                            base_url: Some(base_url),
                            api_key: Some(key),
                            headers: BTreeMap::new(),
                        },
                        models: BTreeMap::new(),
                    },
                );
            }
        }
        return Ok(out);
    };

    let root: toml::Value =
        toml::from_str(config_text).map_err(|_| "не удалось разобрать config.toml".to_string())?;
    let table = root
        .as_table()
        .ok_or_else(|| "не удалось разобрать config.toml".to_string())?;

    let top_model = toml_str(table, "model").map(str::to_string);
    let top_provider_raw = toml_str(table, "model_provider").unwrap_or("openai");
    let top_provider_id = map_provider_id(top_provider_raw);

    // Collect model ids referenced by top-level `model` and `[profiles.*]`.
    let mut models_by_provider: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if let Some(model) = &top_model {
        if valid_provider_id(&top_provider_id) {
            models_by_provider
                .entry(top_provider_id.clone())
                .or_default()
                .insert(model.clone());
        }
    }
    if let Some(profiles) = table.get("profiles").and_then(toml::Value::as_table) {
        for profile in profiles.values().filter_map(toml::Value::as_table) {
            let provider_raw = toml_str(profile, "model_provider").unwrap_or(top_provider_raw);
            let provider_id = map_provider_id(provider_raw);
            if !valid_provider_id(&provider_id) {
                continue;
            }
            if let Some(model) = toml_str(profile, "model") {
                models_by_provider
                    .entry(provider_id)
                    .or_default()
                    .insert(model.to_string());
            }
        }
    }

    let mut providers: BTreeMap<String, ProviderConfig> = BTreeMap::new();

    // Explicit `[model_providers.<id>]` blocks.
    if let Some(defs) = table.get("model_providers").and_then(toml::Value::as_table) {
        for (raw_id, value) in defs {
            let Some(def) = value.as_table() else {
                continue;
            };
            let id = map_provider_id(raw_id);
            if !valid_provider_id(&id) {
                continue;
            }
            let base_url = toml_str(def, "base_url")
                .map(str::to_string)
                .or_else(|| default_base_url(raw_id));
            let Some(base_url) = base_url else {
                continue;
            };
            if !valid_base_url(&base_url) {
                continue;
            }
            let mut api_key = None;
            // `env_key` names an environment variable with the API key; use it
            // when the server process has it set.
            if let Some(env_key) = toml_str(def, "env_key") {
                if let Ok(value) = std::env::var(env_key) {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        api_key = Some(trimmed.to_string());
                    }
                }
            }
            if api_key.is_none() && raw_id == "openai" {
                api_key = auth_key.clone();
            }
            let mut headers = BTreeMap::new();
            if let Some(http_headers) = def.get("http_headers").and_then(toml::Value::as_table) {
                for (name, header_value) in http_headers {
                    if let Some(text) = header_value.as_str() {
                        headers.insert(name.clone(), text.to_string());
                    }
                }
            }
            let name = toml_str(def, "name")
                .map(str::to_string)
                .or_else(|| catalog_name(&id))
                .unwrap_or_else(|| id.clone());
            providers.insert(
                id,
                ProviderConfig {
                    name: Some(name),
                    package: None,
                    settings: ProviderSettings {
                        base_url: Some(base_url),
                        api_key,
                        headers,
                    },
                    models: BTreeMap::new(),
                },
            );
        }
    }

    // Built-in `openai` provider (or any catalog id referenced by model
    // settings without an explicit `[model_providers.*]` block).
    for provider_id in models_by_provider.keys() {
        if providers.contains_key(provider_id) {
            continue;
        }
        let Some(base_url) = default_base_url(provider_id) else {
            continue;
        };
        let api_key = if provider_id == "openai" {
            auth_key.clone()
        } else {
            None
        };
        providers.insert(
            provider_id.clone(),
            ProviderConfig {
                name: Some(catalog_name(provider_id).unwrap_or_else(|| provider_id.clone())),
                package: None,
                settings: ProviderSettings {
                    base_url: Some(base_url),
                    api_key,
                    headers: BTreeMap::new(),
                },
                models: BTreeMap::new(),
            },
        );
    }
    if let Some(key) = &auth_key {
        if !providers.contains_key("openai") {
            if let Some(base_url) = default_base_url("openai") {
                providers.insert(
                    "openai".to_string(),
                    ProviderConfig {
                        name: catalog_name("openai").or_else(|| Some("OpenAI".to_string())),
                        package: None,
                        settings: ProviderSettings {
                            base_url: Some(base_url),
                            api_key: Some(key.clone()),
                            headers: BTreeMap::new(),
                        },
                        models: BTreeMap::new(),
                    },
                );
            }
        }
    }

    for (provider_id, model_ids) in &models_by_provider {
        let Some(provider) = providers.get_mut(provider_id) else {
            continue;
        };
        for model in model_ids {
            provider
                .models
                .entry(model.clone())
                .or_insert_with(|| ModelConfig {
                    model_id: Some(model.clone()),
                    name: Some(model.clone()),
                    capabilities: ModelCapabilitiesConfig::default(),
                    limit: ModelLimit::default(),
                });
        }
    }

    let default_model = top_model.and_then(|model| {
        let provider = providers.get(&top_provider_id)?;
        let has_model = provider.models.iter().any(|(key, entry)| {
            let id = entry
                .model_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .unwrap_or(key.as_str());
            id == model
        });
        has_model.then(|| format!("{top_provider_id}/{model}"))
    });

    Ok(ParsedImport {
        providers,
        default_model,
    })
}

// ---------------------------------------------------------------------------
// Cursor
// ---------------------------------------------------------------------------

/// Decode a plaintext value from Cursor's VS Code state DB. Encrypted
/// (`cursor-safe-storage:v1:...`, `{"type":"Buffer",...}`) values are ignored.
fn decode_state_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("cursor-safe-storage:") {
        return None;
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        let value: Value = serde_json::from_str(trimmed).ok()?;
        match value {
            Value::String(text) => {
                let t = text.trim();
                (!t.is_empty() && !t.starts_with("cursor-safe-storage:")).then(|| t.to_string())
            }
            _ => None,
        }
    } else if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let unquoted = &trimmed[1..trimmed.len() - 1];
        (!unquoted.trim().is_empty()).then(|| unquoted.trim().to_string())
    } else {
        Some(trimmed.to_string())
    }
}

/// Cursor setting keys (`ItemTable.key`) → `(provider id, is base URL)`.
fn cursor_setting_target(key: &str) -> Option<(&'static str, bool)> {
    let key = key.trim().to_ascii_lowercase();
    let key = key.strip_prefix("cursorauth/").unwrap_or(&key);
    match key {
        "openaikey" | "openai_key" | "openaiapikey" | "openai_api_key" => {
            Some((SOURCE_OPENAI, false))
        }
        "openaibaseurl" | "openaibase_url" | "openai_api_base" | "openai_base_url" => {
            Some((SOURCE_OPENAI, true))
        }
        "anthropickey" | "anthropic_key" | "anthropicapikey" | "anthropic_api_key" => {
            Some(("anthropic", false))
        }
        "anthropicbaseurl" | "anthropic_base_url" => Some(("anthropic", true)),
        "googleapikey" | "google_api_key" | "googlekey" | "geminiapikey" | "gemini_api_key" => {
            Some(("gemini", false))
        }
        "googlebaseurl" | "google_base_url" | "geminibaseurl" | "gemini_base_url" => {
            Some(("gemini", true))
        }
        "openrouterapikey" | "openrouter_api_key" | "openrouterkey" => {
            Some(("openrouter", false))
        }
        "openrouterbaseurl" | "openrouter_base_url" => Some(("openrouter", true)),
        "azureapikey" | "azure_api_key" | "azureopenaiapikey" | "azure_openai_api_key" => {
            Some(("azure", false))
        }
        "azurebaseurl" | "azure_base_url" | "azureopenaibaseurl" | "azure_openai_base_url" => {
            Some(("azure", true))
        }
        _ => None,
    }
}

const SOURCE_OPENAI: &str = "openai";

fn cursor_provider_name(id: &str) -> String {
    catalog_name(id).unwrap_or_else(|| match id {
        "azure" => "Azure OpenAI".to_string(),
        other => other.to_string(),
    })
}

fn apply_cursor_state_rows(
    rows: &[(String, String)],
    providers: &mut BTreeMap<String, ProviderConfig>,
) {
    let mut keys: BTreeMap<&'static str, String> = BTreeMap::new();
    let mut base_urls: BTreeMap<&'static str, String> = BTreeMap::new();
    for (key, raw_value) in rows {
        let Some((provider_id, is_base_url)) = cursor_setting_target(key) else {
            continue;
        };
        let Some(decoded) = decode_state_value(raw_value) else {
            continue;
        };
        if is_base_url {
            if valid_base_url(&decoded) {
                base_urls.entry(provider_id).or_insert(decoded);
            }
        } else {
            keys.entry(provider_id).or_insert(decoded);
        }
    }
    for (provider_id, key) in keys {
        let base_url = base_urls
            .get(provider_id)
            .cloned()
            .or_else(|| default_base_url(provider_id));
        let Some(base_url) = base_url else {
            continue;
        };
        if let Some(existing) = providers.get_mut(provider_id) {
            if existing
                .settings
                .api_key
                .as_deref()
                .map(|k| k.trim().is_empty())
                .unwrap_or(true)
            {
                existing.settings.api_key = Some(key);
            }
            if existing.settings.base_url.is_none() {
                existing.settings.base_url = Some(base_url);
            }
        } else {
            providers.insert(
                provider_id.to_string(),
                ProviderConfig {
                    name: Some(cursor_provider_name(provider_id)),
                    package: None,
                    settings: ProviderSettings {
                        base_url: Some(base_url),
                        api_key: Some(key),
                        headers: BTreeMap::new(),
                    },
                    models: BTreeMap::new(),
                },
            );
        }
    }
}

/// Parse Cursor `cli-config.json` and/or `state.vscdb` rows.
pub fn parse_cursor(
    cli_config_text: Option<&str>,
    state_rows: Option<&[(String, String)]>,
) -> Result<ParsedImport, String> {
    let mut providers: BTreeMap<String, ProviderConfig> = BTreeMap::new();
    let mut root_model: Option<String> = None;
    if let Some(text) = cli_config_text {
        let root = parse_json_lenient(text)?;
        let auth = Map::new();
        root_model = json_providers_from_root(&root, &auth, &mut providers);
    }
    if let Some(rows) = state_rows {
        apply_cursor_state_rows(rows, &mut providers);
    }
    let default_model = apply_default_model(root_model.as_deref(), &mut providers);
    Ok(ParsedImport {
        providers,
        default_model,
    })
}

// ---------------------------------------------------------------------------
// Discovery on disk
// ---------------------------------------------------------------------------

fn first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
}

fn read_text_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|_| "файл недоступен для чтения".to_string())?;
    if meta.len() > 5 * 1024 * 1024 {
        return Err("файл слишком большой".to_string());
    }
    std::fs::read_to_string(path).map_err(|_| "файл недоступен для чтения".to_string())
}

fn read_optional(path: &Option<PathBuf>) -> Result<Option<String>, String> {
    match path {
        Some(path) => read_text_file(path).map(Some),
        None => Ok(None),
    }
}

fn scan_opencode(home: &Path) -> ImportSource {
    let mut source = ImportSource::new(SOURCE_OPENCODE, "OpenCode");
    let config = first_existing(&[
        home.join(".config/opencode/opencode.json"),
        home.join(".config/opencode/opencode.jsonc"),
        home.join(".config/opencode/config.json"),
    ]);
    let auth = first_existing(&[
        home.join(".local/share/opencode/auth.json"),
        home.join(".config/opencode/auth.json"),
    ]);
    if let Some(path) = &config {
        source.paths.push(path.clone());
    }
    if let Some(path) = &auth {
        source.paths.push(path.clone());
    }
    if source.paths.is_empty() {
        return source;
    }
    let mut read = || -> Result<(), String> {
        let config_text = read_optional(&config)?;
        let auth_text = read_optional(&auth)?;
        let parsed = parse_opencode(config_text.as_deref(), auth_text.as_deref())?;
        source.providers = parsed.providers;
        source.default_model = parsed.default_model;
        Ok(())
    };
    if let Err(error) = read() {
        source.error = Some(error);
    }
    source
}

fn scan_codex(home: &Path) -> ImportSource {
    let mut source = ImportSource::new(SOURCE_CODEX, "Codex");
    let config = first_existing(&[home.join(".codex/config.toml")]);
    let auth = first_existing(&[home.join(".codex/auth.json")]);
    if let Some(path) = &config {
        source.paths.push(path.clone());
    }
    if let Some(path) = &auth {
        source.paths.push(path.clone());
    }
    if source.paths.is_empty() {
        return source;
    }
    let mut read = || -> Result<(), String> {
        let config_text = read_optional(&config)?;
        let auth_text = read_optional(&auth)?;
        let parsed = parse_codex(config_text.as_deref(), auth_text.as_deref())?;
        source.providers = parsed.providers;
        source.default_model = parsed.default_model;
        Ok(())
    };
    if let Err(error) = read() {
        source.error = Some(error);
    }
    source
}

async fn read_cursor_state_rows(path: &Path) -> Result<Vec<(String, String)>, String> {
    use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
    use sqlx::{Connection, Row};

    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true);
    let mut conn = SqliteConnection::connect_with(&options)
        .await
        .map_err(|_| "не удалось открыть базу настроек Cursor".to_string())?;
    let rows = sqlx::query(
        "SELECT key, value FROM ItemTable WHERE key LIKE 'cursorAuth/%' OR key LIKE 'cursor/%'",
    )
    .fetch_all(&mut conn)
    .await
    .map_err(|_| "не удалось прочитать базу настроек Cursor".to_string())?;
    let _ = conn.close().await;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let key: String = row
            .try_get::<String, _>(0)
            .map_err(|_| "не удалось прочитать базу настроек Cursor".to_string())?;
        let value: String = match row.try_get::<String, _>(1) {
            Ok(text) => text,
            Err(_) => {
                let bytes: Vec<u8> = row
                    .try_get::<Vec<u8>, _>(1)
                    .map_err(|_| "не удалось прочитать базу настроек Cursor".to_string())?;
                String::from_utf8_lossy(&bytes).into_owned()
            }
        };
        out.push((key, value));
    }
    Ok(out)
}

async fn scan_cursor(home: &Path) -> ImportSource {
    let mut source = ImportSource::new(SOURCE_CURSOR, "Cursor");
    let cli_config = first_existing(&[home.join(".cursor/cli-config.json")]);
    let state_db = first_existing(&[
        home.join("Library/Application Support/Cursor/User/globalStorage/state.vscdb"),
        home.join(".config/Cursor/User/globalStorage/state.vscdb"),
        home.join("AppData/Roaming/Cursor/User/globalStorage/state.vscdb"),
    ]);
    if let Some(path) = &cli_config {
        source.paths.push(path.clone());
    }
    if let Some(path) = &state_db {
        source.paths.push(path.clone());
    }
    if source.paths.is_empty() {
        return source;
    }
    let cli_text = match read_optional(&cli_config) {
        Ok(text) => text,
        Err(error) => {
            source.error = Some(error);
            return source;
        }
    };
    let rows = match &state_db {
        Some(path) => match read_cursor_state_rows(path).await {
            Ok(rows) => Some(rows),
            Err(_) => {
                // Encrypted/locked DB: still import CLI config if present.
                if cli_text.is_none() {
                    source.error = Some("не удалось прочитать базу настроек Cursor".to_string());
                }
                None
            }
        },
        None => None,
    };
    match parse_cursor(cli_text.as_deref(), rows.as_deref()) {
        Ok(parsed) => {
            source.providers = parsed.providers;
            source.default_model = parsed.default_model;
        }
        Err(error) => source.error = Some(error),
    }
    source
}

/// Scan all supported sources under `home` (or return empty sources when no
/// home directory is known).
pub async fn discover_sources(home: Option<&Path>) -> Vec<ImportSource> {
    let Some(home) = home else {
        return vec![
            ImportSource::new(SOURCE_OPENCODE, "OpenCode"),
            ImportSource::new(SOURCE_CURSOR, "Cursor"),
            ImportSource::new(SOURCE_CODEX, "Codex"),
        ];
    };
    vec![
        scan_opencode(home),
        scan_cursor(home).await,
        scan_codex(home),
    ]
}

// ---------------------------------------------------------------------------
// Merge into the current configuration
// ---------------------------------------------------------------------------

/// Build the `ProviderConfigState::update` payload that adds providers from
/// `source` that are not configured yet. Existing providers are kept intact
/// (reported in `skipped`); the imported source's default model is adopted
/// only when the current config has none.
pub fn build_import_payload(
    current: &ProvidersConfig,
    source: &ImportSource,
    only: Option<&[String]>,
) -> ImportMerge {
    let mut providers = current
        .public_json()
        .get("providers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut added = Vec::new();
    let mut skipped = Vec::new();

    for (id, entry) in &source.providers {
        if let Some(selected) = only {
            if !selected.iter().any(|candidate| candidate == id) {
                continue;
            }
        }
        if current.providers.contains_key(id) {
            skipped.push(id.clone());
            continue;
        }
        match serde_json::to_value(entry) {
            Ok(value) => {
                providers.insert(id.clone(), value);
                added.push(id.clone());
            }
            Err(_) => skipped.push(id.clone()),
        }
    }

    let mut model = current.model.clone();
    if model.is_none() && !added.is_empty() {
        if let Some(candidate) = &source.default_model {
            if let Some((provider_id, model_id)) = candidate.split_once('/') {
                let selected = only
                    .map(|ids| ids.iter().any(|id| id == provider_id))
                    .unwrap_or(true);
                let provider_available = added.iter().any(|id| id == provider_id)
                    || current.providers.contains_key(provider_id);
                let model_exists = source
                    .providers
                    .get(provider_id)
                    .map(|provider| {
                        provider.models.iter().any(|(key, entry)| {
                            let id = entry
                                .model_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|value| !value.is_empty())
                                .unwrap_or(key.as_str());
                            id == model_id
                        })
                    })
                    .unwrap_or(false)
                    || current
                        .providers
                        .get(provider_id)
                        .map(|provider| {
                            provider.models.iter().any(|(key, entry)| {
                                let id = entry
                                    .model_id
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                    .unwrap_or(key.as_str());
                                id == model_id
                            })
                        })
                        .unwrap_or(false);
                if selected
                    && provider_available
                    && model_exists
                    && providers.contains_key(provider_id)
                {
                    model = Some(candidate.clone());
                }
            }
        }
    }

    ImportMerge {
        payload: json!({ "model": model, "providers": Value::Object(providers) }),
        added,
        skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_click_style_opencode_profile_without_leaking_secrets() {
        let config = r#"{
            // JSONC comment
            "model": "llamacpp-qwen3/qwen3-8b",
            "providers": {
                "llamacpp-qwen3": {
                    "name": "llama.cpp · Qwen3 8B (local)",
                    "package": "@opencode/ai/providers/openai-compatible",
                    "settings": { "baseURL": "http://127.0.0.1:1235/v1" },
                    "models": {
                        "qwen3-8b": {
                            "modelID": "qwen3-8b",
                            "name": "Qwen3 8B Q4_K_M (local)",
                            "capabilities": { "tools": true },
                            "limit": { "context": 16384, "output": 8192 }
                        }
                    }
                },
                "aikeys": {
                    "name": "AI Keys",
                    "settings": {
                        "baseURL": "https://api.aikeysforyou.com/v1",
                        "apiKey": "sk-import-secret"
                    },
                    "models": { "gpt-6.2-sol": { "modelID": "gpt-6.2-sol", "name": "GPT 6.2 Sol" } }
                }
            }
        }"#;
        let parsed = parse_opencode(Some(config), None).unwrap();
        assert_eq!(
            parsed.default_model.as_deref(),
            Some("llamacpp-qwen3/qwen3-8b")
        );
        let local = &parsed.providers["llamacpp-qwen3"];
        assert_eq!(
            local.settings.base_url.as_deref(),
            Some("http://127.0.0.1:1235/v1")
        );
        assert!(local.settings.api_key.is_none());
        let model = &local.models["qwen3-8b"];
        assert_eq!(model.capabilities.tool_calling, Some(true));
        assert_eq!(model.limit.context, Some(16384));
        let keyed = &parsed.providers["aikeys"];
        assert_eq!(keyed.settings.api_key.as_deref(), Some("sk-import-secret"));
        assert_eq!(keyed.package, None);

        let source = ImportSource {
            id: SOURCE_OPENCODE,
            name: "OpenCode",
            paths: vec![PathBuf::from("/tmp/opencode.json")],
            providers: parsed.providers,
            default_model: parsed.default_model,
            error: None,
        };
        let preview = source.preview_json().to_string();
        assert!(!preview.contains("sk-import-secret"), "{preview}");
        let parsed_preview: Value = serde_json::from_str(&preview).unwrap();
        assert_eq!(parsed_preview["found"], true);
        assert_eq!(parsed_preview["defaultModel"], "llamacpp-qwen3/qwen3-8b");
        let providers = parsed_preview["providers"].as_array().unwrap();
        let keyed_preview = providers.iter().find(|p| p["id"] == "aikeys").unwrap();
        assert_eq!(keyed_preview["hasApiKey"], true);
        assert_eq!(keyed_preview["modelIds"], json!(["gpt-6.2-sol"]));
        assert_eq!(keyed_preview["baseURL"], "https://api.aikeysforyou.com/v1");
    }

    #[test]
    fn parses_native_opencode_format_with_auth_and_google_mapping() {
        let config = r#"{
            "model": "google/gemini-2.5-pro",
            "provider": {
                "google": {
                    "name": "Google",
                    "models": {
                        "gemini-2.5-pro": {
                            "name": "Gemini 2.5 Pro",
                            "limit": { "context": 1048576, "output": 65536 }
                        }
                    }
                },
                "openai-compatible": {
                    "options": {
                        "baseURL": "https://gateway.example.com/v1",
                        "apiKey": "sk-gateway",
                        "headers": { "X-Tenant": "demo" }
                    },
                    "models": { "gateway-model": { "name": "Gateway Model" } }
                },
                "unknown-local": {
                    "options": { "baseURL": "http://127.0.0.1:9999/v1" }
                },
                "broken-no-url": { "models": {} }
            }
        }"#;
        let auth = r#"{
            "openai": { "type": "api", "key": "sk-openai-auth" },
            "anthropic": { "type": "oauth", "refresh": "x", "access": "y" },
            "openrouter": { "type": "api", "key": "sk-or-auth" }
        }"#;
        let parsed = parse_opencode(Some(config), Some(auth)).unwrap();
        assert_eq!(
            parsed.default_model.as_deref(),
            Some("gemini/gemini-2.5-pro")
        );
        let gemini = &parsed.providers["gemini"];
        assert_eq!(
            gemini.settings.base_url.as_deref(),
            Some("https://generativelanguage.googleapis.com/v1beta")
        );
        assert!(gemini.models.contains_key("gemini-2.5-pro"));
        assert!(gemini.settings.api_key.is_none());
        assert!(!parsed.providers.contains_key("google"));

        let gateway = &parsed.providers["openai-compatible"];
        assert_eq!(gateway.settings.api_key.as_deref(), Some("sk-gateway"));
        assert_eq!(
            gateway.settings.headers.get("X-Tenant").map(String::as_str),
            Some("demo")
        );
        assert!(gateway
            .models
            .contains_key("gateway-model"));

        // Auth-only providers are added from auth.json; OAuth entries are skipped.
        assert_eq!(
            parsed.providers["openai"].settings.api_key.as_deref(),
            Some("sk-openai-auth")
        );
        assert_eq!(
            parsed.providers["openrouter"].settings.api_key.as_deref(),
            Some("sk-or-auth")
        );
        assert!(!parsed.providers.contains_key("anthropic"));
        assert!(!parsed.providers.contains_key("broken-no-url"));
        assert!(parsed.providers.contains_key("unknown-local"));
    }

    #[test]
    fn parses_codex_config_profiles_and_auth_without_exposing_keys() {
        let config = r#"
model = "gpt-5-codex"
model_provider = "openai"

[profiles.local]
model = "llama-3.1-8b"
model_provider = "freellmapi"

[model_providers.freellmapi]
name = "Free LLM API"
base_url = "http://127.0.0.1:31415/v1"
wire_api = "responses"
http_headers = { "X-Test" = "yes" }
"#;
        let auth = r#"{ "OPENAI_API_KEY": "sk-codex-secret", "tokens": { "id_token": "ignored" } }"#;
        let parsed = parse_codex(Some(config), Some(auth)).unwrap();
        assert_eq!(parsed.default_model.as_deref(), Some("openai/gpt-5-codex"));
        let openai = &parsed.providers["openai"];
        assert_eq!(
            openai.settings.base_url.as_deref(),
            Some("https://api.openai.com/v1")
        );
        assert_eq!(
            openai.settings.api_key.as_deref(),
            Some("sk-codex-secret")
        );
        assert!(openai.models.contains_key("gpt-5-codex"));

        let custom = &parsed.providers["freellmapi"];
        assert_eq!(custom.name.as_deref(), Some("Free LLM API"));
        assert_eq!(
            custom.settings.base_url.as_deref(),
            Some("http://127.0.0.1:31415/v1")
        );
        assert_eq!(custom.settings.headers.get("X-Test").map(String::as_str), Some("yes"));
        assert!(custom.models.contains_key("llama-3.1-8b"));

        let source = ImportSource {
            id: SOURCE_CODEX,
            name: "Codex",
            paths: vec![PathBuf::from("/tmp/config.toml")],
            providers: parsed.providers,
            default_model: parsed.default_model,
            error: None,
        };
        let preview = source.preview_json().to_string();
        assert!(!preview.contains("sk-codex-secret"), "{preview}");
        assert!(preview.contains("\"hasApiKey\":true"), "{preview}");
    }

    #[test]
    fn parses_cursor_state_rows_and_ignores_encrypted_values() {
        let rows: Vec<(String, String)> = vec![
            ("cursorAuth/openAIKey".into(), "sk-cursor-openai".into()),
            (
                "cursorAuth/openAIBaseUrl".into(),
                "https://proxy.example.com/v1".into(),
            ),
            (
                "cursorAuth/anthropicKey".into(),
                "cursor-safe-storage:v1:ENCRYPTED".into(),
            ),
            (
                "cursorAuth/googleApiKey".into(),
                r#"{"type":"Buffer","data":[1,2,3]}"#.into(),
            ),
            ("cursor/selectedModel".into(), "gpt-5".into()),
            ("cursorAuth/stripeMembershipType".into(), "plus".into()),
        ];
        let parsed = parse_cursor(None, Some(&rows)).unwrap();
        assert_eq!(parsed.providers.len(), 1);
        let openai = &parsed.providers["openai"];
        assert_eq!(openai.settings.api_key.as_deref(), Some("sk-cursor-openai"));
        assert_eq!(
            openai.settings.base_url.as_deref(),
            Some("https://proxy.example.com/v1")
        );
        assert!(openai.models.is_empty());
        assert!(parsed.default_model.is_none());

        let cli = r#"{
            "model": "my-gateway/qwen",
            "providers": {
                "my-gateway": {
                    "name": "Cursor Gateway",
                    "settings": { "baseURL": "http://127.0.0.1:8080/v1" },
                    "models": { "qwen": { "modelID": "qwen", "name": "Qwen" } }
                }
            }
        }"#;
        let parsed = parse_cursor(Some(cli), None).unwrap();
        assert_eq!(
            parsed.default_model.as_deref(),
            Some("my-gateway/qwen")
        );
        assert!(parsed.providers.contains_key("my-gateway"));
    }

    #[test]
    fn merge_skips_existing_providers_and_adopts_default_model_when_unset() {
        let current = ProvidersConfig::parse(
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
        .unwrap();
        let parsed = parse_opencode(
            Some(
                r#"{
                    "model": "opencode-local/qwen",
                    "providers": {
                        "existing": {
                            "settings": { "baseURL": "http://127.0.0.1:9999/v1", "apiKey": "sk-other" },
                            "models": { "m2": { "modelID": "m2" } }
                        },
                        "opencode-local": {
                            "settings": { "baseURL": "http://127.0.0.1:1235/v1", "apiKey": "sk-new" },
                            "models": { "qwen": { "modelID": "qwen" } }
                        }
                    }
                }"#,
            ),
            None,
        )
        .unwrap();
        let source = ImportSource {
            id: SOURCE_OPENCODE,
            name: "OpenCode",
            paths: vec![PathBuf::from("/tmp/opencode.json")],
            providers: parsed.providers,
            default_model: parsed.default_model,
            error: None,
        };
        let merge = build_import_payload(&current, &source, None);
        assert_eq!(merge.added, vec!["opencode-local".to_string()]);
        assert_eq!(merge.skipped, vec!["existing".to_string()]);
        assert_eq!(merge.payload["model"], "opencode-local/qwen");
        // Existing provider stays as configured, including its stored key semantics.
        let providers = merge.payload["providers"].as_object().unwrap();
        assert_eq!(
            providers["existing"]["settings"]["baseURL"],
            "http://127.0.0.1:1234/v1"
        );
        assert_eq!(providers["opencode-local"]["settings"]["apiKey"], "sk-new");
        // The merged payload must pass the same validation as PUT /providers/config.
        let next = crate::ide::providers::parse_payload(&current, &merge.payload).unwrap();
        assert_eq!(next.model.as_deref(), Some("opencode-local/qwen"));
        assert_eq!(next.providers.len(), 2);
        assert_eq!(
            next.providers["opencode-local"].settings.api_key.as_deref(),
            Some("sk-new")
        );
        // A second import finds nothing new to add.
        let again = build_import_payload(&next, &source, None);
        assert!(again.added.is_empty());
        assert_eq!(again.skipped.len(), 2);
    }

    #[test]
    fn merge_respects_selected_providers_and_keeps_existing_default_model() {
        let current = ProvidersConfig::parse(
            r#"{
                "model": "existing/m1",
                "providers": {
                    "existing": {
                        "settings": { "baseURL": "http://127.0.0.1:1234/v1" },
                        "models": { "m1": { "modelID": "m1" } }
                    }
                }
            }"#,
        )
        .unwrap();
        let parsed = parse_opencode(
            Some(
                r#"{
                    "model": "a/qwen",
                    "providers": {
                        "a": {
                            "settings": { "baseURL": "http://127.0.0.1:1001/v1" },
                            "models": { "qwen": { "modelID": "qwen" } }
                        },
                        "b": {
                            "settings": { "baseURL": "http://127.0.0.1:1002/v1" },
                            "models": { "llama": { "modelID": "llama" } }
                        }
                    }
                }"#,
            ),
            None,
        )
        .unwrap();
        let source = ImportSource {
            id: SOURCE_OPENCODE,
            name: "OpenCode",
            paths: vec![PathBuf::from("/tmp/opencode.json")],
            providers: parsed.providers,
            default_model: parsed.default_model,
            error: None,
        };
        let merge = build_import_payload(&current, &source, Some(&["b".to_string()]));
        assert_eq!(merge.added, vec!["b".to_string()]);
        assert_eq!(merge.payload["model"], "existing/m1");
        let providers = merge.payload["providers"].as_object().unwrap();
        assert!(!providers.contains_key("a"));
        assert!(providers.contains_key("b"));
    }
}
