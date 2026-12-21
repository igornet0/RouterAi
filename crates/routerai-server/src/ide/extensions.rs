//! Extensions API: catalog search (`/api/v1/extensions/catalog`), skill
//! installation/removal (`/api/v1/skills/install`, `DELETE /api/v1/skills/{id}`)
//! and runtime MCP server management (`/api/v1/mcp/servers`).
//!
//! Everything from the catalog is untrusted data: nothing is executed or
//! installed without an explicit user action; downloaded skill files are size
//! limited and validated as `SkillManifest` before they are written; MCP URLs
//! are checked against the SSRF rules (public https only) and tokens live only
//! in the server-side `mcp.json` (mode 0600) — the API never returns them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::StatusCode;
use axum::Json;
use routerai::{SkillManifest, UnifiedError};
use routerai_mcp::{McpServerConfig, DEFAULT_TIMEOUT_SECS};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

#[cfg(test)]
use crate::extensions_catalog::{mcp_registry_name, CatalogEntryDetail, McpRemote};
use crate::extensions_catalog::{
    parse_skill_markdown, skill_md_url, split_skill_source, valid_skill_path_part, CatalogError,
    CatalogErrorKind, CatalogKind, MAX_SKILL_FILE_BYTES,
};
use crate::ide::error::{ApiError, ApiJson};
use crate::ide::routes::IdeState;

/// Prefix stored in `McpServerConfig::source` for servers installed from the
/// catalog (`catalog:<catalog entry id>`). Only such servers may be removed
/// through `PUT /api/v1/mcp/servers`; operator-configured servers (no source)
/// are immutable from the UI.
pub const CATALOG_SOURCE_PREFIX: &str = "catalog:";

/// Default max number of MCP servers configurable at runtime.
const MAX_MCP_SERVERS: usize = 64;
/// Max length of a static header value / bearer token.
const MAX_SECRET_LEN: usize = 8192;

// ---------------------------------------------------------------------------
// Error mapping
// ---------------------------------------------------------------------------

/// Map a catalog error onto the API error envelope (400 / 404 / 503).
pub fn catalog_api_error(err: CatalogError) -> ApiError {
    match err.kind {
        CatalogErrorKind::BadRequest => ApiError::bad_request(err.message),
        CatalogErrorKind::NotFound => ApiError::not_found(err.message),
        CatalogErrorKind::Upstream => ApiError::service_unavailable(err.message),
    }
}

// ---------------------------------------------------------------------------
// MCP configuration state (`<data>/mcp.json`)
// ---------------------------------------------------------------------------

/// Runtime-editable MCP server configuration, persisted to `<data>/mcp.json`
/// (mode 0600, tokens included) and mirrored into the live `McpRegistry`.
pub struct McpConfigState {
    path: PathBuf,
    /// Operator-configured servers from `ROUTERAI_MCP_SERVERS` (immutable from
    /// the API: they are always kept, in order, ahead of the stored servers).
    env_servers: Vec<McpServerConfig>,
    current: Mutex<Vec<McpServerConfig>>,
}

impl McpConfigState {
    /// New state seeded with the servers loaded from `mcp.json`.
    pub fn new(
        path: PathBuf,
        env_servers: Vec<McpServerConfig>,
        initial: Vec<McpServerConfig>,
    ) -> Self {
        Self {
            path,
            env_servers,
            current: Mutex::new(initial),
        }
    }

    /// Stored (runtime-editable) servers.
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn stored(&self) -> Vec<McpServerConfig> {
        self.current.lock().await.clone()
    }

    /// Whether `id` is one of the operator (env) servers.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_env_server(&self, id: &str) -> bool {
        self.env_servers.iter().any(|s| s.id == id)
    }

    /// All configured servers: env servers first, then the stored ones.
    pub async fn all(&self) -> Vec<McpServerConfig> {
        let mut all = self.env_servers.clone();
        all.extend(self.current.lock().await.iter().cloned());
        all
    }
}

/// Load `<data>/mcp.json`. A missing file is an empty list; an invalid file is
/// an error (startup reports it, the API keeps working with the env servers).
pub async fn load_mcp_config(path: &Path) -> Result<Vec<McpServerConfig>, String> {
    let raw = match tokio::fs::read_to_string(path).await {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("invalid MCP config JSON: {e}"))?;
    let servers: Vec<McpServerConfig> = if value.is_array() {
        let items = value.as_array().cloned().unwrap_or_default();
        parse_persisted_servers(items)?
    } else {
        let obj = value
            .as_object()
            .ok_or_else(|| "invalid MCP config: expected an array or an object".to_string())?;
        match obj.get("servers") {
            Some(Value::Array(items)) => parse_persisted_servers(items.clone())?,
            Some(_) => return Err("invalid MCP config: `servers` must be an array".to_string()),
            None => Vec::new(),
        }
    };
    Ok(servers)
}

fn parse_persisted_servers(items: Vec<Value>) -> Result<Vec<McpServerConfig>, String> {
    let mut out = Vec::with_capacity(items.len());
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let cfg = McpServerConfig::from_persisted_json(item)?;
        if !seen.insert(cfg.id.clone()) {
            return Err(format!("duplicate MCP server id `{}` in mcp.json", cfg.id));
        }
        out.push(cfg);
    }
    Ok(out)
}

/// Persist the stored servers atomically (temp file + rename, mode 0600: the
/// file may contain bearer tokens).
async fn save_mcp_config(path: &Path, servers: &[McpServerConfig]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let persisted: Vec<Value> = servers
        .iter()
        .map(McpServerConfig::to_persisted_json)
        .collect();
    let text = serde_json::to_string_pretty(&json!({ "servers": persisted }))
        .map_err(|e| format!("cannot serialize MCP config: {e}"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("mcp.json");
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        // `tokio::fs::OpenOptions` exposes `mode` natively on unix.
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

// ---------------------------------------------------------------------------
// Catalog handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct CatalogQuery {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// `GET /api/v1/extensions/catalog?kind=&q=&cursor=&limit=`
pub async fn get_catalog(
    State(state): State<IdeState>,
    Query(query): Query<CatalogQuery>,
) -> Result<Json<Value>, ApiError> {
    let kind = match query
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        Some(raw) => Some(CatalogKind::parse(raw).ok_or_else(|| {
            ApiError::bad_request(format!(
                "неизвестный тип расширения `{raw}` (mcp, skill, plugin, lsp)"
            ))
        })?),
        None => None,
    };
    let page = state
        .catalog
        .search(
            kind,
            query.q.as_deref().unwrap_or(""),
            query.cursor.as_deref(),
            query.limit,
        )
        .await
        .map_err(catalog_api_error)?;
    Ok(Json(
        serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

/// `GET /api/v1/extensions/catalog/{kind}/{*id}` — entry ids may contain `/`
/// (MCP registry names, skill sources), so the tail is a wildcard.
pub async fn get_catalog_entry(
    State(state): State<IdeState>,
    AxumPath((kind, id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let kind = CatalogKind::parse(&kind)
        .ok_or_else(|| ApiError::bad_request(format!("неизвестный тип расширения `{kind}`")))?;
    let detail = state
        .catalog
        .details(kind, &id)
        .await
        .map_err(catalog_api_error)?;
    Ok(Json(
        serde_json::to_value(detail).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

// ---------------------------------------------------------------------------
// Skills install / remove
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct InstallSkillBody {
    /// Skill source: `owner/repo/skillId` (the catalog entry id).
    pub source: String,
    /// Optional branch / ref (default `main`).
    #[serde(default)]
    pub git_ref: Option<String>,
    /// Optional explicit skill directory name override (default: `skillId`).
    #[serde(default)]
    pub id: Option<String>,
}

/// TOML string literal with escaping.
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_string_array(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|v| toml_string(v)).collect();
    format!("[{}]", items.join(", "))
}

/// Build the `skill.toml` for a skill downloaded from the catalog.
fn render_skill_toml(
    id: &str,
    name: &str,
    description: &str,
    when_to_use: &[String],
    tags: &[String],
) -> String {
    let mut out = String::new();
    out.push_str(&format!("id = {}\n", toml_string(id)));
    out.push_str(&format!("name = {}\n", toml_string(name)));
    out.push_str("version = \"1.0.0\"\n");
    out.push_str("api_version = 1\n");
    if !description.is_empty() {
        out.push_str(&format!("description = {}\n", toml_string(description)));
    }
    if !when_to_use.is_empty() {
        out.push_str(&format!(
            "when_to_use = {}\n",
            toml_string_array(when_to_use)
        ));
    }
    if !tags.is_empty() {
        out.push_str(&format!("tags = {}\n", toml_string_array(tags)));
    }
    out.push_str("instructions_file = \"instructions.md\"\n");
    out
}

/// `POST /api/v1/skills/install { source }`
///
/// Downloads `SKILL.md` from the skill repository, converts it into
/// `skill.toml` + `instructions.md`, validates the manifest and registers the
/// skill in the live runtime. Nothing is written when validation fails.
pub async fn install_skill(
    State(state): State<IdeState>,
    ApiJson(body): ApiJson<InstallSkillBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let source_raw = body.source.trim().to_string();
    let (repo, skill_id) = split_skill_source(&source_raw).ok_or_else(|| {
        ApiError::bad_request(
            "ожидается источник навыка вида owner/repo/skill (латиница, цифры, '-', '_', '.')",
        )
    })?;
    let git_ref = body
        .git_ref
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .unwrap_or("main")
        .to_string();
    if !valid_skill_path_part(&git_ref) {
        return Err(ApiError::bad_request("некорректное имя ветки/тега"));
    }
    let dir_id = body
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| skill_id.clone());
    // The directory name is derived from the catalog source; restrict it to
    // the manifest id charset (lowercase) to keep paths predictable.
    let dir_id = dir_id.to_ascii_lowercase();

    let url = skill_md_url(&repo, &skill_id, &git_ref);
    let raw = match state
        .catalog
        .http()
        .get_raw_skill_file(&url, MAX_SKILL_FILE_BYTES)
        .await
    {
        Ok(raw) => raw,
        Err(err) if err.is_not_found() => {
            // Skills live under arbitrary repository subdirectories (e.g.
            // `skills/<name>/SKILL.md`, `skills/engineering/<name>/SKILL.md`):
            // ask GitHub for the tree and retry the unique match.
            let located = state
                .catalog
                .http()
                .locate_skill_md(&repo, &skill_id, &git_ref)
                .await;
            match located {
                Some(located) => state
                    .catalog
                    .http()
                    .get_raw_skill_file(&located, MAX_SKILL_FILE_BYTES)
                    .await
                    .map_err(|err| {
                        ApiError::service_unavailable(format!(
                            "не удалось скачать навык: {}",
                            err.message
                        ))
                    })?,
                None => {
                    return Err(ApiError::not_found(format!(
                        "навык `{source_raw}` не найден в источнике"
                    )))
                }
            }
        }
        Err(err) => {
            return Err(ApiError::service_unavailable(format!(
                "не удалось скачать навык: {}",
                err.message
            )))
        }
    };
    let parsed = parse_skill_markdown(&raw);
    let instructions = parsed.body.trim().to_string();
    if instructions.is_empty() {
        return Err(ApiError::bad_request(
            "файл SKILL.md не содержит инструкций",
        ));
    }
    let name = parsed
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .unwrap_or(&skill_id)
        .to_string();
    let description = parsed.description.unwrap_or_default();
    let when_to_use: Vec<String> = parsed
        .extra
        .iter()
        .filter(|(k, _)| k == "when_to_use" || k == "when-to-use")
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect();
    let tags = vec!["catalog".to_string(), repo.clone()];

    let toml = render_skill_toml(&dir_id, &name, &description, &when_to_use, &tags);
    let manifest = SkillManifest::from_toml(&toml).map_err(|e| {
        ApiError::bad_request(format!(
            "навык из каталога не прошёл проверку: {}",
            e.message
        ))
    })?;
    if manifest.id != dir_id {
        return Err(ApiError::bad_request("некорректный идентификатор навыка"));
    }

    // Existing skills cannot be overwritten: 409 (the catalog is untrusted).
    if state.runtime.skills().get(&manifest.id).await.is_some() {
        return Err(ApiError::from(UnifiedError::new(
            routerai::ErrorCode::Conflict,
            routerai::ErrorCategory::Runtime,
            routerai::ErrorSeverity::Warning,
            format!("навык `{}` уже установлен", manifest.id),
        )));
    }
    let target_dir = state.skills_dir.join(&manifest.id);
    if target_dir.exists() {
        return Err(ApiError::from(UnifiedError::new(
            routerai::ErrorCode::Conflict,
            routerai::ErrorCategory::Runtime,
            routerai::ErrorSeverity::Warning,
            format!("каталог навыка `{}` уже существует", target_dir.display()),
        )));
    }
    let written = write_skill_files(&state.skills_dir, &manifest.id, &toml, &instructions).await;
    if let Err(err) = written {
        let _ = tokio::fs::remove_dir_all(&target_dir).await;
        return Err(ApiError::internal(err));
    }
    if let Err(err) = state.runtime.reload_skills(&state.skills_dir).await {
        let _ = tokio::fs::remove_dir_all(&target_dir).await;
        return Err(ApiError::from(err));
    }
    let Some(entry) = state.runtime.skills().get(&manifest.id).await else {
        let _ = tokio::fs::remove_dir_all(&target_dir).await;
        return Err(ApiError::internal(
            "навык не зарегистрирован после установки",
        ));
    };
    let entry_json = json!({
        "manifest": entry.manifest,
        "dir": entry.dir,
        "enabled": entry.enabled,
    });
    tracing::info!(skill = %manifest.id, source = %source_raw, "skill installed from catalog");
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "skill": entry_json,
            "source": source_raw,
        })),
    ))
}

async fn write_skill_files(
    skills_dir: &Path,
    id: &str,
    toml: &str,
    instructions: &str,
) -> Result<(), String> {
    tokio::fs::create_dir_all(skills_dir)
        .await
        .map_err(|e| format!("cannot create {}: {e}", skills_dir.display()))?;
    let dir = skills_dir.join(id);
    tokio::fs::create_dir(&dir)
        .await
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    tokio::fs::write(dir.join("skill.toml"), toml)
        .await
        .map_err(|e| format!("cannot write skill.toml: {e}"))?;
    tokio::fs::write(dir.join("instructions.md"), instructions)
        .await
        .map_err(|e| format!("cannot write instructions.md: {e}"))?;
    Ok(())
}

/// `DELETE /api/v1/skills/{id}` — remove an installed skill from the registry
/// and its directory inside the configured skills dir.
pub async fn delete_skill(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(entry) = state.runtime.skills().get(&id).await else {
        return Err(ApiError::from(UnifiedError::new(
            routerai::ErrorCode::SkillNotFound,
            routerai::ErrorCategory::Runtime,
            routerai::ErrorSeverity::Warning,
            format!("skill {id}"),
        )));
    };
    // Only skills that live inside the configured skills directory are removed
    // from disk; others (registered programmatically) are only unregistered.
    let mut removed_dir: Option<PathBuf> = None;
    if let Some(dir) = &entry.dir {
        let canonical_root = tokio::fs::canonicalize(&state.skills_dir).await.ok();
        let canonical_dir = tokio::fs::canonicalize(dir).await.ok();
        if let (Some(root), Some(dir)) = (canonical_root, canonical_dir) {
            if dir.starts_with(&root) && dir != root {
                removed_dir = Some(dir);
            }
        }
    }
    state
        .runtime
        .remove_skill(&id)
        .await
        .map_err(ApiError::from)?;
    if let Some(dir) = removed_dir {
        if let Err(err) = tokio::fs::remove_dir_all(&dir).await {
            tracing::warn!(skill = %id, dir = %dir.display(), error = %err, "failed to remove skill directory");
        }
    }
    tracing::info!(skill = %id, "skill removed");
    Ok(Json(json!({ "removed": id })))
}

// ---------------------------------------------------------------------------
// MCP server handlers
// ---------------------------------------------------------------------------

/// Public view of one server: `public_json()` plus `source` when present.
fn server_public_json(config: &McpServerConfig) -> Value {
    config.public_json()
}

/// `GET /api/v1/mcp/servers`
pub async fn get_mcp_servers(State(state): State<IdeState>) -> Json<Value> {
    let servers = state.mcp_config.all().await;
    let statuses = state.runtime.mcp_statuses().await;
    Json(json!({
        "servers": servers.iter().map(server_public_json).collect::<Vec<_>>(),
        "statuses": statuses,
    }))
}

#[derive(Deserialize)]
pub struct McpServerInput {
    pub id: String,
    pub url: String,
    /// Bearer token. Omitted → keep the stored token; `null` or `""` → remove.
    #[serde(default, deserialize_with = "double_option")]
    pub token: Option<Option<String>>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Static headers. Omitted → keep the stored headers; `{}` → clear.
    #[serde(default)]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Catalog entry id the server was installed from (`catalog:` is added).
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Deserialize)]
pub struct PutMcpServersBody {
    pub servers: Vec<McpServerInput>,
}

/// Distinguish `"token": null` (`Some(None)`) from an omitted field (`None`).
fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // `deserialize_option` is called only for an explicit `null` (serde uses
    // `missing_field`'s default when the key is absent), so `null` must come
    // out as `Some(None)` — "clear the stored token".
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(Some(value))
}

fn valid_server_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn validate_headers(headers: &BTreeMap<String, String>) -> Result<(), String> {
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        // Protocol headers are controlled by the client, never by config.
        if matches!(
            lower.as_str(),
            "authorization" | "content-type" | "accept" | "mcp-session-id" | "mcp-protocol-version"
        ) {
            return Err(format!(
                "заголовок `{name}` управляется протоколом MCP и не может быть задан вручную"
            ));
        }
        let parsed = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("некорректное имя заголовка `{name}`"))?;
        if parsed.as_str() != lower {
            return Err(format!(
                "имя заголовка `{name}` должно быть в нижнем регистре"
            ));
        }
        if value.len() > MAX_SECRET_LEN {
            return Err(format!("значение заголовка `{name}` слишком длинное"));
        }
        reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| format!("некорректное значение заголовка `{name}`"))?;
    }
    Ok(())
}

/// Validate and merge the requested server list against the stored config.
fn build_next_servers(
    env_servers: &[McpServerConfig],
    stored: &[McpServerConfig],
    inputs: Vec<McpServerInput>,
) -> Result<Vec<McpServerConfig>, ApiError> {
    if inputs.len() > MAX_MCP_SERVERS {
        return Err(ApiError::bad_request(format!(
            "слишком много MCP-серверов (макс. {MAX_MCP_SERVERS})"
        )));
    }
    let mut next: Vec<McpServerConfig> = Vec::with_capacity(inputs.len());
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for input in inputs {
        let id = input.id.trim().to_string();
        if !valid_server_id(&id) {
            return Err(ApiError::bad_request(format!(
                "некорректный id MCP-сервера `{}`: используйте [A-Za-z0-9_-], до 32 символов",
                input.id
            )));
        }
        if !seen.insert(id.clone()) {
            return Err(ApiError::bad_request(format!(
                "MCP-сервер `{id}` указан дважды"
            )));
        }
        if env_servers.iter().any(|s| s.id == id) {
            return Err(ApiError::conflict(format!(
                "MCP-сервер `{id}` задан через ROUTERAI_MCP_SERVERS и не изменяется из интерфейса"
            )));
        }
        let existing = stored.iter().find(|s| s.id == id);
        // An operator server id is only reachable through env_servers (checked
        // above), so every existing stored server is runtime-editable.
        // `source: null` / `""` means "explicitly operator-managed" (no
        // source); omitted keeps the stored source.
        let explicit_source = input.source.is_some();
        let url = input.url.trim().to_string();
        let Some(url) = crate::extensions_catalog::validate_public_url(&url, false) else {
            return Err(ApiError::bad_request(format!(
                "MCP-сервер `{id}`: URL должен быть публичным https-адресом (без localhost и приватных сетей)"
            )));
        };

        let token: Option<Option<String>> = match input.token {
            Some(Some(raw)) => {
                let trimmed = raw.trim().to_string();
                if trimmed.len() > MAX_SECRET_LEN {
                    return Err(ApiError::bad_request(format!(
                        "MCP-сервер `{id}`: токен слишком длинный"
                    )));
                }
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Some(trimmed))
                }
            }
            Some(None) => None,
            None => existing.and_then(|s| s.token.clone()),
        };

        let headers = match input.headers {
            Some(headers) => {
                validate_headers(&headers)
                    .map_err(|msg| ApiError::bad_request(format!("MCP-сервер `{id}`: {msg}")))?;
                headers
            }
            None => existing.map(|s| s.headers.clone()).unwrap_or_default(),
        };

        let timeout_secs = input
            .timeout_secs
            .or_else(|| existing.map(|s| s.timeout_secs))
            .unwrap_or(DEFAULT_TIMEOUT_SECS);

        let source = match input
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) if raw.starts_with(CATALOG_SOURCE_PREFIX) => Some(Some(raw.to_string())),
            Some(raw) => Some(Some(format!("{CATALOG_SOURCE_PREFIX}{raw}"))),
            None if explicit_source => Some(None),
            None => existing.and_then(|s| s.source.clone()),
        };

        let mut config = McpServerConfig::new(id.clone(), url).with_timeout_secs(timeout_secs);
        config.token = token;
        config.headers = headers;
        config.enabled = input
            .enabled
            .unwrap_or_else(|| existing.map(|s| s.enabled).unwrap_or(true));
        config.source = source;
        next.push(config);
    }
    // A server is considered changed when anything except its source marker
    // differs (source only affects the UI).
    Ok(next)
}

/// `PUT /api/v1/mcp/servers { servers: [...] }` — replace the runtime-editable
/// servers, persist them to `mcp.json` (0600) and connect new/changed enabled
/// servers.
pub async fn put_mcp_servers(
    State(state): State<IdeState>,
    ApiJson(body): ApiJson<PutMcpServersBody>,
) -> Result<Json<Value>, ApiError> {
    let mut guard = state.mcp_config.current.lock().await;
    let previous = guard.clone();
    let next = build_next_servers(&state.mcp_config.env_servers, &previous, body.servers)?;
    save_mcp_config(&state.mcp_config.path, &next)
        .await
        .map_err(ApiError::internal)?;

    let Some(mcp) = state.runtime.mcp() else {
        *guard = next;
        return Err(ApiError::internal("MCP registry недоступен"));
    };

    // Connect the new/changed enabled servers BEFORE swapping the live list so
    // an existing connection keeps serving tools until its replacement is
    // ready (connections of removed or changed servers are dropped inside
    // `apply_runtime_connections`).
    // Changed servers (including ones just disabled: connecting them with
    // `enabled == false` records the "disabled" status and drops the old
    // connection in `apply_runtime_connections`).
    let changed: Vec<McpServerConfig> = next
        .iter()
        .filter(|cfg| match previous.iter().find(|s| s.id == cfg.id) {
            None => cfg.enabled,
            Some(old) => {
                old.url != cfg.url
                    || old.token != cfg.token
                    || old.headers != cfg.headers
                    || old.timeout_secs != cfg.timeout_secs
                    || old.enabled != cfg.enabled
            }
        })
        .cloned()
        .collect();

    let outcomes = mcp.connect_runtime(&changed).await;
    mcp.apply_runtime_connections(next.clone(), outcomes).await;
    *guard = next.clone();
    drop(guard);

    let statuses = mcp.statuses().await;
    tracing::info!(
        servers = next.len(),
        connected = statuses.iter().filter(|s| s.connected).count(),
        path = %state.mcp_config.path.display(),
        "MCP servers updated"
    );
    Ok(Json(json!({
        "servers": next.iter().map(server_public_json).collect::<Vec<_>>(),
        "statuses": statuses,
    })))
}

/// `POST /api/v1/mcp/servers/{id}/test` — reconnect one configured server and
/// return its status.
pub async fn test_mcp_server(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let servers = state.mcp_config.all().await;
    let config = servers
        .iter()
        .find(|s| s.id == id)
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("MCP-сервер `{id}` не найден")))?;
    let Some(mcp) = state.runtime.mcp() else {
        return Err(ApiError::internal("MCP registry недоступен"));
    };
    let status = mcp.connect_server_runtime(&config).await;
    Ok(Json(json!({ "status": status })))
}

/// Test helper: attach `detail` to a skill entry id (`owner/repo/skill`).
#[cfg(test)]
pub fn installable_remotes(detail: &CatalogEntryDetail) -> Vec<McpRemote> {
    let mut remotes = detail.remotes.clone();
    remotes.sort_by_key(|r| {
        if r.transport == "streamable-http" {
            0
        } else {
            1
        }
    });
    remotes
}

/// Test helper: true when `id` is a valid MCP catalog entry id.
#[cfg(test)]
pub fn is_mcp_registry_entry(id: &str) -> bool {
    mcp_registry_name(id).is_some()
}

/// Connect the stored (runtime-editable) servers at startup, ahead of the
/// builder's own `connect_all` (which skips ids that already have an outcome).
/// Called from `main.rs` and `Harness::build`.
pub async fn connect_stored_servers(
    runtime: &routerai::RouterRuntime,
    servers: &[McpServerConfig],
) {
    let Some(mcp) = runtime.mcp() else {
        return;
    };
    for cfg in servers {
        // Register first so `statuses()`/`connect_all()` see the server even
        // before (or when) the builder connects its own list.
        mcp.register_configured(cfg);
        mcp.connect_server_runtime(cfg).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_rendering_escapes_values() {
        let toml = render_skill_toml(
            "pdf",
            "PDF \"tools\"",
            "line1\nline2",
            &["when \"a\"".to_string()],
            &["catalog".to_string()],
        );
        let manifest = SkillManifest::from_toml(&toml).expect("valid manifest");
        assert_eq!(manifest.id, "pdf");
        assert_eq!(manifest.name, "PDF \"tools\"");
        assert_eq!(manifest.description, "line1\nline2");
        assert_eq!(manifest.when_to_use, vec!["when \"a\"".to_string()]);
        assert_eq!(manifest.instructions_file, "instructions.md");
        assert_eq!(manifest.version, "1.0.0");
    }

    #[test]
    fn build_next_servers_keeps_secrets_and_rejects_bad_input() {
        let env = vec![McpServerConfig::new("env1", "https://env.example.com/mcp")];
        let stored = vec![{
            let mut cfg =
                McpServerConfig::new("crm", "https://mcp.example.com/mcp").with_token("secret");
            cfg.headers.insert("x-tenant".into(), "acme".into());
            cfg.source = Some(Some("catalog:registry:io.github.acme/crm".into()));
            cfg
        }];
        // Token and headers omitted → kept; source kept.
        let next = build_next_servers(
            &env,
            &stored,
            vec![McpServerInput {
                id: "crm".into(),
                url: "https://mcp.example.com/mcp".into(),
                token: None,
                timeout_secs: None,
                headers: None,
                enabled: Some(false),
                source: None,
            }],
        )
        .unwrap();
        assert_eq!(next[0].token(), Some("secret"));
        assert_eq!(
            next[0].headers.get("x-tenant").map(String::as_str),
            Some("acme")
        );
        assert_eq!(
            next[0].source(),
            Some("catalog:registry:io.github.acme/crm")
        );
        assert!(!next[0].enabled);

        // Empty token removes it; explicit headers replace the stored ones.
        let next = build_next_servers(
            &env,
            &stored,
            vec![McpServerInput {
                id: "crm".into(),
                url: "https://mcp.example.com/mcp".into(),
                token: Some(Some(String::new())),
                timeout_secs: Some(5),
                headers: Some(BTreeMap::new()),
                enabled: None,
                source: Some("registry:x".into()),
            }],
        )
        .unwrap();
        assert!(next[0].token.is_none());
        assert!(next[0].headers.is_empty());
        assert_eq!(next[0].timeout_secs, 5);
        assert_eq!(next[0].source(), Some("catalog:registry:x"));

        // Errors.
        let err = build_next_servers(
            &env,
            &stored,
            vec![McpServerInput {
                id: "env1".into(),
                url: "https://x.example.com/mcp".into(),
                token: None,
                timeout_secs: None,
                headers: None,
                enabled: None,
                source: None,
            }],
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::CONFLICT);
        let err = build_next_servers(
            &env,
            &stored,
            vec![McpServerInput {
                id: "local".into(),
                url: "http://127.0.0.1:9/mcp".into(),
                token: None,
                timeout_secs: None,
                headers: None,
                enabled: None,
                source: None,
            }],
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        let err = build_next_servers(
            &env,
            &stored,
            vec![McpServerInput {
                id: "bad id".into(),
                url: "https://x.example.com/mcp".into(),
                token: None,
                timeout_secs: None,
                headers: None,
                enabled: None,
                source: None,
            }],
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        let err = build_next_servers(
            &env,
            &stored,
            vec![McpServerInput {
                id: "crm".into(),
                url: "https://mcp.example.com/mcp".into(),
                token: None,
                timeout_secs: None,
                headers: Some(BTreeMap::from([(
                    "Authorization".to_string(),
                    "Bearer x".to_string(),
                )])),
                enabled: None,
                source: None,
            }],
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
    }
}
