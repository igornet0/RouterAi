//! Extensions catalog (`/api/v1/extensions/catalog`): search plugins, skills,
//! MCP servers and LSP servers in external registries.
//!
//! Sources:
//! - **MCP** — the official MCP Registry (`registry.modelcontextprotocol.io`,
//!   `GET /v0/servers?search=…&limit=…`);
//! - **Skills** — skills.sh (`GET /api/search?q=…`);
//! - **Plugins** — the built-in catalog (compiled-in `routerai-plugin`
//!   plugins) plus npm packages tagged `opencode-plugin` (shown honestly as
//!   incompatible: OpenCode TypeScript plugins cannot run in the Rust plugin
//!   host);
//! - **LSP** — a small built-in reference catalog (not installable from here:
//!   language servers must be present in the container/host).
//!
//! Everything the catalog returns is **untrusted data**: entries are
//! normalized and bounded, URLs are validated (public https only, no
//! redirects), response sizes are capped, and nothing is executed or installed
//! without an explicit user action.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::RwLock;

/// Maximum upstream response size accepted from a catalog provider.
pub const MAX_CATALOG_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Default page size for catalog search.
pub const DEFAULT_LIMIT: usize = 20;
/// Upper bound for a single catalog page.
pub const MAX_LIMIT: usize = 50;
/// TTL of the in-memory search cache.
pub const CACHE_TTL: Duration = Duration::from_secs(600);

/// Built-in provider ids.
pub const PROVIDER_MCP_REGISTRY: &str = "mcp-registry";
pub const PROVIDER_SKILLS_SH: &str = "skills.sh";
pub const PROVIDER_BUILTIN: &str = "builtin";
pub const PROVIDER_NPM: &str = "npm";

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Extension kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogKind {
    Mcp,
    Skill,
    Plugin,
    Lsp,
}

impl CatalogKind {
    /// Parse `mcp|skill|plugin|lsp` (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mcp" => Some(Self::Mcp),
            "skill" => Some(Self::Skill),
            "plugin" => Some(Self::Plugin),
            "lsp" => Some(Self::Lsp),
            _ => None,
        }
    }

    /// Wire string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Skill => "skill",
            Self::Plugin => "plugin",
            Self::Lsp => "lsp",
        }
    }

    /// All kinds in display order.
    pub fn all() -> [CatalogKind; 4] {
        [Self::Mcp, Self::Skill, Self::Plugin, Self::Lsp]
    }
}

/// One catalog entry (list or detail view).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntry {
    /// Stable id unique within its kind.
    pub id: String,
    /// Kind.
    pub kind: CatalogKind,
    /// Display name.
    pub name: String,
    /// Short description.
    pub description: String,
    /// Version when the source reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Provider id that produced the entry (`mcp-registry`, `skills.sh`, …).
    pub source: String,
    /// Human-readable source label (e.g. `anthropics/skills`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    /// Public homepage URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// Machine-readable install specification:
    /// - skill: `{ "source": "owner/repo", "skillId": "…", "ref": "main" }`
    /// - mcp: `{ "remotes": [{ "type": "streamable-http", "url": "…" }], "packages": [...], "requiresAuth": bool }`
    /// - plugin: `{ "installable": bool, "reason": "…" }`
    #[serde(default)]
    pub install_spec: Value,
    /// Whether this entry can be installed from the client.
    pub installable: bool,
    /// Why it cannot be installed (shown to the user), when applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incompatible_reason: Option<String>,
    /// Popularity hint (installs / stars) when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub popularity: Option<u64>,
    /// Required environment variables / headers (MCP).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_env: Vec<EnvRequirement>,
    /// Tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// Environment variable / header required by an MCP server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvRequirement {
    /// Variable / header name.
    pub name: String,
    /// Human description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Secret values must be stored server-side and never echoed back.
    pub is_secret: bool,
    /// Whether the value is mandatory.
    pub required: bool,
    /// Default value (never a secret).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// A remote endpoint offered by an MCP server entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpRemote {
    /// Transport type (`streamable-http`, `sse`, …).
    #[serde(rename = "type")]
    pub transport: String,
    /// Endpoint URL.
    pub url: String,
    /// Header requirements for this remote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<EnvRequirement>,
}

/// A package distribution offered by an MCP server entry (not installable in
/// the HTTP-only runtime; shown for transparency).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpPackage {
    /// Package registry (`npm`, `pypi`, `oci`, …).
    pub registry_type: String,
    /// Package identifier.
    pub identifier: String,
    /// Version reported by the registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Launch command hint (e.g. `npx`, `uvx`, `docker`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_hint: Option<String>,
    /// Transport types offered by the package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<String>,
}

/// One page of catalog results.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogPage {
    /// Kind searched.
    pub kind: CatalogKind,
    /// Query string.
    pub query: String,
    /// Entries.
    pub entries: Vec<CatalogEntry>,
    /// Cursor for the next page (provider-specific, opaque).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Providers that answered, with counts.
    pub providers: Vec<ProviderReport>,
}

/// Per-provider outcome of a search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderReport {
    /// Provider id.
    pub id: String,
    /// Number of entries contributed.
    pub count: usize,
    /// Error message when the provider could not be reached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Detail view of one catalog entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntryDetail {
    /// Base entry.
    #[serde(flatten)]
    pub entry: CatalogEntry,
    /// MCP remotes (HTTP transports installable as `McpServerConfig`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remotes: Vec<McpRemote>,
    /// MCP packages (stdio distributions; not installable in HTTP-only runtime).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<McpPackage>,
    /// Skill metadata (from `SKILL.md` frontmatter when fetched).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillDetail>,
    /// Free-form notes shown to the user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// Skill-specific detail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillDetail {
    /// `owner/repo` on GitHub.
    pub source: String,
    /// Skill directory name inside the repository.
    pub skill_id: String,
    /// Branch/ref.
    pub git_ref: String,
    /// Frontmatter license, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// First lines of the instructions (preview only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions_preview: Option<String>,
}

/// Catalog error.
#[derive(Debug, Clone)]
pub struct CatalogError {
    /// HTTP-ish kind: `bad_request`, `not_found`, `upstream`.
    pub kind: CatalogErrorKind,
    /// Human message.
    pub message: String,
}

/// Catalog error kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogErrorKind {
    BadRequest,
    NotFound,
    Upstream,
}

impl CatalogError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            kind: CatalogErrorKind::BadRequest,
            message: message.into(),
        }
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self {
            kind: CatalogErrorKind::NotFound,
            message: message.into(),
        }
    }
    fn upstream(message: impl Into<String>) -> Self {
        Self {
            kind: CatalogErrorKind::Upstream,
            message: message.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// URL helpers
// ---------------------------------------------------------------------------

/// Validate that `raw` is a public `https://` URL (or `http://` when
/// `allow_http`). Used for catalog-provided links before they are shown.
pub fn validate_public_url(raw: &str, allow_http: bool) -> Option<String> {
    let trimmed = raw.trim();
    match routerai_security::check_url(trimmed) {
        Ok(url) => {
            let scheme = url.scheme();
            if scheme == "https" || (allow_http && scheme == "http") {
                Some(url.to_string())
            } else {
                None
            }
        }
        Err(_) => None,
    }
}

/// Error of a catalog provider request. `status` is the upstream HTTP status
/// when the source answered with a non-success code; `transport` is true for
/// network/timeout failures (as opposed to "not found" / bad payload).
#[derive(Debug, Clone)]
pub struct HttpError {
    /// Upstream status code (e.g. 404, 502), when there was a response.
    pub status: Option<u16>,
    /// True when the request never got a usable response (DNS, timeout, …).
    pub transport: bool,
    /// Human message.
    pub message: String,
}

impl HttpError {
    /// 404/410 from the source.
    pub fn is_not_found(&self) -> bool {
        matches!(self.status, Some(404 | 410))
    }

    /// User-facing summary for provider reports.
    pub fn short(&self) -> String {
        match self.status {
            Some(code) => format!("источник ответил статусом {code}"),
            None if self.transport => format!("источник недоступен: {}", self.message),
            None => self.message.clone(),
        }
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn transport_err(err: reqwest::Error) -> HttpError {
    let message = if err.is_timeout() {
        "превышено время ожидания ответа источника".to_string()
    } else {
        format!("upstream request failed: {err}")
    };
    HttpError {
        status: None,
        transport: true,
        message,
    }
}

/// Hosts the catalog client is allowed to talk to (fixed allow-list; the
/// client never follows redirects).
const CATALOG_HOSTS: &[&str] = &[
    "registry.modelcontextprotocol.io",
    "skills.sh",
    "registry.npmjs.org",
    "api.github.com",
];

/// Host serving raw skill files (`SKILL.md`). Not reachable through the
/// generic JSON/text API: only `get_raw_skill_file` targets it, and only with
/// paths validated by `split_skill_source`.
const RAW_HOST: &str = "raw.githubusercontent.com";

fn ensure_allowed_host(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("invalid catalog URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("catalog URLs must use https".into());
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    if !CATALOG_HOSTS.contains(&host.as_str()) {
        return Err(format!("host `{host}` is not in the catalog allow-list"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP client with size cap + TTL cache
// ---------------------------------------------------------------------------

/// Shared HTTP fetcher for catalog providers.
#[derive(Clone)]
pub struct CatalogHttp {
    client: reqwest::Client,
    /// Base URL override (tests point providers at a wiremock server).
    base_overrides: Arc<HashMap<String, String>>,
}

impl Default for CatalogHttp {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogHttp {
    /// New client: no redirects, 20 s timeout, bounded response bodies.
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("click-catalog/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest client");
        Self {
            client,
            base_overrides: Arc::new(HashMap::new()),
        }
    }

    /// Test hook: route requests for `host` to `base` (e.g. a wiremock URL).
    #[cfg_attr(not(test), allow(dead_code))]
    #[doc(hidden)]
    pub fn with_base_override(mut self, host: &str, base: impl Into<String>) -> Self {
        let mut map = (*self.base_overrides).clone();
        map.insert(host.to_string(), base.into());
        self.base_overrides = Arc::new(map);
        self
    }

    /// Resolve a URL to its request target. With `allow_raw` the raw skill
    /// host is permitted in addition to the catalog allow-list.
    fn resolve(&self, url: &str, allow_raw: bool) -> Result<String, String> {
        let parsed = reqwest::Url::parse(url).map_err(|e| format!("invalid catalog URL: {e}"))?;
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        if let Some(base) = self.base_overrides.get(&host) {
            let rest = format!(
                "{}{}",
                parsed.path(),
                parsed.query().map(|q| format!("?{q}")).unwrap_or_default()
            );
            return Ok(format!("{}{}", base.trim_end_matches('/'), rest));
        }
        if allow_raw && host == RAW_HOST {
            if parsed.scheme() != "https" {
                return Err("catalog URLs must use https".into());
            }
            return Ok(url.to_string());
        }
        ensure_allowed_host(url)?;
        Ok(url.to_string())
    }

    async fn get_checked(
        &self,
        url: &str,
        accept: Option<&str>,
    ) -> Result<reqwest::Response, HttpError> {
        let target = self.resolve(url, false).map_err(|message| HttpError {
            status: None,
            transport: false,
            message,
        })?;
        let mut request = self.client.get(&target);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        let response = request.send().await.map_err(transport_err)?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        Err(HttpError {
            status: Some(status.as_u16()),
            transport: false,
            message: format!("источник ответил статусом {}", status.as_u16()),
        })
    }

    /// GET a JSON document (bounded size, no redirects).
    pub async fn get_json(&self, url: &str) -> Result<Value, HttpError> {
        let response = self.get_checked(url, Some("application/json")).await?;
        let bytes = read_bounded(response, MAX_CATALOG_RESPONSE_BYTES)
            .await
            .map_err(|message| HttpError {
                status: None,
                transport: true,
                message,
            })?;
        serde_json::from_slice(&bytes).map_err(|e| HttpError {
            status: None,
            transport: false,
            message: format!("invalid JSON from source: {e}"),
        })
    }

    /// GET a text document (bounded size, no redirects).
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn get_text(&self, url: &str, cap: usize) -> Result<String, HttpError> {
        let response = self.get_checked(url, None).await?;
        let bytes = read_bounded(response, cap)
            .await
            .map_err(|message| HttpError {
                status: None,
                transport: true,
                message,
            })?;
        String::from_utf8(bytes).map_err(|_| HttpError {
            status: None,
            transport: false,
            message: "источник вернул не UTF-8 текст".into(),
        })
    }

    /// GET a raw skill file from `raw.githubusercontent.com` (the only host
    /// accepted here besides test overrides). No redirects, bounded size.
    pub async fn get_raw_skill_file(&self, url: &str, cap: usize) -> Result<String, HttpError> {
        let parsed = reqwest::Url::parse(url).map_err(|e| HttpError {
            status: None,
            transport: false,
            message: format!("invalid skill file URL: {e}"),
        })?;
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        if host != RAW_HOST {
            return Err(HttpError {
                status: None,
                transport: false,
                message: format!("host `{host}` is not allowed for skill downloads"),
            });
        }
        let target = self.resolve(url, true).map_err(|message| HttpError {
            status: None,
            transport: false,
            message,
        })?;
        let response = self
            .client
            .get(&target)
            .send()
            .await
            .map_err(transport_err)?;
        let status = response.status();
        if !status.is_success() {
            return Err(HttpError {
                status: Some(status.as_u16()),
                transport: false,
                message: format!("источник ответил статусом {}", status.as_u16()),
            });
        }
        let bytes = read_bounded(response, cap)
            .await
            .map_err(|message| HttpError {
                status: None,
                transport: true,
                message,
            })?;
        String::from_utf8(bytes).map_err(|_| HttpError {
            status: None,
            transport: false,
            message: "файл навыка не является UTF-8 текстом".into(),
        })
    }

    /// Locate `SKILL.md` inside a GitHub repository via the git-trees API.
    ///
    /// skills.sh catalog entries use `owner/repo/<skill>` where `<skill>` is
    /// the directory name of the skill, not its full path in the repository
    /// (e.g. `obra/superpowers` keeps skills under `skills/<name>/SKILL.md`,
    /// `mattpocock/skills` under `skills/engineering/<name>/SKILL.md`). We list
    /// the repository tree for `git_ref` and pick the unique path whose
    /// parent directory is `skill_id`; `None` when the tree cannot be fetched
    /// or no such file exists (the caller falls back to the canonical path).
    pub async fn locate_skill_md(
        &self,
        source: &str,
        skill_id: &str,
        git_ref: &str,
    ) -> Option<String> {
        let (owner, repo) = source.split_once('/')?;
        let url = format!(
            "https://api.github.com/repos/{owner}/{repo}/git/trees/{}?recursive=1",
            urlencode(git_ref)
        );
        let body = self.get_json(&url).await.ok()?;
        if body.get("truncated").and_then(Value::as_bool) == Some(true) {
            // Incomplete tree: guessing could pick the wrong skill.
            return None;
        }
        let mut matches: Vec<&str> = body
            .get("tree")
            .and_then(Value::as_array)?
            .iter()
            .filter(|node| node.get("type").and_then(Value::as_str) == Some("blob"))
            .filter_map(|node| node.get("path").and_then(Value::as_str))
            .filter(|path| {
                path.rsplit('/').next() == Some("SKILL.md")
                    && path
                        .rsplit('/')
                        .nth(1)
                        .is_some_and(|dir| dir.eq_ignore_ascii_case(skill_id))
            })
            .collect();
        if matches.len() != 1 {
            return None;
        }
        let path = matches.pop()?;
        if path.contains("..") {
            return None;
        }
        Some(format!(
            "https://raw.githubusercontent.com/{source}/{git_ref}/{path}"
        ))
    }
}

/// Read a response body up to `cap` bytes (streaming, so an oversized body
/// is never fully buffered).
pub async fn read_bounded(mut response: reqwest::Response, cap: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("failed to read response: {e}"))?
    {
        if out.len() + chunk.len() > cap {
            return Err(format!("response exceeds {cap} bytes limit"));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Simple TTL cache for catalog search pages.
pub struct CatalogCache {
    ttl: Duration,
    entries: RwLock<HashMap<String, (Instant, Value)>>,
}

impl CatalogCache {
    /// Cache with the given TTL.
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: RwLock::new(HashMap::new()),
        }
    }

    /// Get a fresh value.
    pub async fn get(&self, key: &str) -> Option<Value> {
        let guard = self.entries.read().await;
        let (at, value) = guard.get(key)?;
        if at.elapsed() < self.ttl {
            Some(value.clone())
        } else {
            None
        }
    }

    /// Store a value, pruning expired entries.
    pub async fn put(&self, key: String, value: Value) {
        let mut guard = self.entries.write().await;
        if guard.len() > 256 {
            let ttl = self.ttl;
            guard.retain(|_, (at, _)| at.elapsed() < ttl);
        }
        guard.insert(key, (Instant::now(), value));
    }

    /// Number of cached entries.
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn len(&self) -> usize {
        self.entries.read().await.len()
    }

    /// Whether the cache is empty.
    #[cfg_attr(not(test), allow(dead_code))]
    pub async fn is_empty(&self) -> bool {
        self.entries.read().await.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Pure parsers: MCP registry
// ---------------------------------------------------------------------------

/// Parse one MCP registry server object (`servers[].server`).
pub fn parse_mcp_registry_server(server: &Value) -> Option<CatalogEntry> {
    let name = server.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let description = server
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let version = server
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .map(|v| v.trim().to_string());
    let homepage = server
        .get("websiteUrl")
        .and_then(Value::as_str)
        .and_then(|u| validate_public_url(u, false));

    let mut remotes = Vec::new();
    let mut required_env: Vec<EnvRequirement> = Vec::new();
    if let Some(list) = server.get("remotes").and_then(Value::as_array) {
        for remote in list {
            let transport = remote
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let url = remote
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let Some(url) = validate_public_url(url, false) else {
                continue;
            };
            let mut headers = Vec::new();
            if let Some(items) = remote.get("headers").and_then(Value::as_array) {
                for header in items {
                    let Some(hname) = header.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let is_secret = header
                        .get("isSecret")
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| {
                            header
                                .get("isRequired")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                        });
                    let item = EnvRequirement {
                        name: hname.trim().to_string(),
                        description: header
                            .get("description")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty()),
                        is_secret,
                        required: header
                            .get("isRequired")
                            .and_then(Value::as_bool)
                            .unwrap_or(true),
                        default: header
                            .get("default")
                            .and_then(Value::as_str)
                            .map(|s| s.to_string()),
                    };
                    if item.is_secret && !required_env.iter().any(|e| e.name == item.name) {
                        required_env.push(item.clone());
                    }
                    headers.push(item);
                }
            }
            remotes.push(McpRemote {
                transport,
                url,
                headers,
            });
        }
    }

    let mut packages = Vec::new();
    let mut package_env: Vec<EnvRequirement> = Vec::new();
    if let Some(list) = server.get("packages").and_then(Value::as_array) {
        for package in list {
            let registry_type = package
                .get("registryType")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let identifier = package
                .get("identifier")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            if identifier.is_empty() {
                continue;
            }
            let mut transports = Vec::new();
            if let Some(transport) = package.get("transport") {
                if let Some(t) = transport.get("type").and_then(Value::as_str) {
                    transports.push(t.to_ascii_lowercase());
                }
            }
            if let Some(items) = package
                .get("environmentVariables")
                .and_then(Value::as_array)
            {
                for env in items {
                    let Some(vname) = env.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let item = EnvRequirement {
                        name: vname.trim().to_string(),
                        description: env
                            .get("description")
                            .and_then(Value::as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty()),
                        is_secret: env
                            .get("isSecret")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        required: env
                            .get("isRequired")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        default: env
                            .get("default")
                            .and_then(Value::as_str)
                            .map(|s| s.to_string()),
                    };
                    if item.required && !package_env.iter().any(|e| e.name == item.name) {
                        package_env.push(item);
                    }
                }
            }
            packages.push(McpPackage {
                registry_type,
                identifier,
                version: package
                    .get("version")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string()),
                runtime_hint: package
                    .get("runtimeHint")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string()),
                transports,
            });
        }
    }
    for item in package_env {
        // Packages (stdio) are not installable over HTTP: surface their secret
        // env vars only when the entry has no HTTP remote requirements, so the
        // UI does not ask for secrets that cannot be used yet.
        if remotes.is_empty() && !required_env.iter().any(|e| e.name == item.name) {
            required_env.push(item);
        }
    }

    let has_http_remote = remotes.iter().any(|r| r.transport == "streamable-http");
    let install_spec = json!({
        "remotes": remotes,
        "packages": packages,
        "requiresAuth": !required_env.is_empty(),
        "transport": if has_http_remote { "streamable-http" } else { "" },
    });
    let installable = has_http_remote;
    let incompatible_reason = if installable {
        None
    } else if !remotes.is_empty() {
        Some("доступен только транспорт, отличный от Streamable HTTP".to_string())
    } else {
        Some("сервер распространяется пакетом (stdio); в этой версии поддерживается только Streamable HTTP".to_string())
    };

    // Id: last path segment of the reverse-DNS name, sanitized to the MCP
    // server id charset (`[A-Za-z0-9_-]`, max 32 chars) and unique enough to
    // avoid collisions between namespaces.
    let short = name.rsplit('/').next().unwrap_or(name);
    let id = format!("registry:{}", name.trim_start_matches('/'));

    Some(CatalogEntry {
        id,
        kind: CatalogKind::Mcp,
        name: short.to_string(),
        description,
        version,
        source: PROVIDER_MCP_REGISTRY.to_string(),
        source_label: Some(name.to_string()),
        homepage,
        install_spec,
        installable,
        incompatible_reason,
        popularity: None,
        required_env,
        tags: Vec::new(),
    })
}

/// Parse an MCP registry search response into entries + next cursor.
pub fn parse_mcp_registry_search(body: &Value) -> (Vec<CatalogEntry>, Option<String>) {
    let mut out = Vec::new();
    if let Some(servers) = body.get("servers").and_then(Value::as_array) {
        for item in servers {
            let server = item.get("server").unwrap_or(item);
            if let Some(entry) = parse_mcp_registry_server(server) {
                out.push(entry);
            }
        }
    }
    let next = body
        .get("metadata")
        .and_then(|m| m.get("nextCursor"))
        .and_then(Value::as_str)
        .filter(|c| !c.trim().is_empty())
        .map(|c| c.to_string());
    (out, next)
}

/// Turn an MCP registry entry (`registry:<name>`) back into the full name.
pub fn mcp_registry_name(entry_id: &str) -> Option<&str> {
    entry_id.strip_prefix("registry:").filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// Pure parsers: skills.sh
// ---------------------------------------------------------------------------

/// Parse a skills.sh search response.
pub fn parse_skills_sh_search(body: &Value) -> Vec<CatalogEntry> {
    let mut out = Vec::new();
    let Some(skills) = body.get("skills").and_then(Value::as_array) else {
        return out;
    };
    for skill in skills {
        let Some(source) = skill
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(skill_id) = skill
            .get("skillId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        // Only GitHub `owner/repo` sources can be fetched as raw files, and the
        // skill id must be a single safe path segment (no traversal / nesting).
        let repo_parts: Vec<&str> = source.split('/').collect();
        if repo_parts.len() != 2 || !repo_parts.iter().all(|p| valid_skill_path_part(p)) {
            continue;
        }
        if !valid_skill_path_part(skill_id) {
            continue;
        }
        let id = skill
            .get("id")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{source}/{skill_id}"));
        let name = skill
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(skill_id)
            .to_string();
        let installs = skill.get("installs").and_then(Value::as_u64);
        out.push(CatalogEntry {
            id,
            kind: CatalogKind::Skill,
            name,
            description: String::new(),
            version: None,
            source: PROVIDER_SKILLS_SH.to_string(),
            source_label: Some(source.to_string()),
            homepage: Some(format!("https://github.com/{source}")),
            install_spec: json!({
                "source": source,
                "skillId": skill_id,
                "ref": "main",
            }),
            installable: true,
            incompatible_reason: None,
            popularity: installs,
            required_env: Vec::new(),
            tags: Vec::new(),
        });
    }
    out
}

/// Parsed `SKILL.md` frontmatter + body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillMarkdown {
    /// `name` from frontmatter (falls back to the skill id).
    pub name: Option<String>,
    /// `description` from frontmatter.
    pub description: Option<String>,
    /// `license` from frontmatter.
    pub license: Option<String>,
    /// Remaining frontmatter fields as strings (e.g. `when_to_use`).
    pub extra: Vec<(String, String)>,
    /// Markdown body without frontmatter.
    pub body: String,
}

/// Parse an Agent Skills `SKILL.md`: YAML-ish frontmatter delimited by `---`
/// lines (only simple `key: value`, quoted strings and folded `>` / `|`
/// blocks — enough for the common format, no YAML dependency).
pub fn parse_skill_markdown(raw: &str) -> SkillMarkdown {
    let text = raw.trim_start_matches('\u{feff}');
    let mut out = SkillMarkdown::default();
    let mut lines = text.lines().peekable();
    let first = lines.peek().map(|l| l.trim());
    if first != Some("---") {
        out.body = text.trim().to_string();
        return out;
    }
    lines.next();
    let mut fm_lines: Vec<String> = Vec::new();
    let mut closed = false;
    for line in lines.by_ref() {
        if line.trim() == "---" {
            closed = true;
            break;
        }
        fm_lines.push(line.to_string());
    }
    let body: String = lines.collect::<Vec<_>>().join("\n");
    out.body = body.trim().to_string();
    if !closed {
        // Unterminated frontmatter: treat the whole document as body.
        out.body = text.trim().to_string();
        return out;
    }

    let mut i = 0;
    while i < fm_lines.len() {
        let line = &fm_lines[i];
        if line.starts_with(' ') || line.starts_with('\t') || line.trim().is_empty() {
            i += 1;
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            i += 1;
            continue;
        };
        let key = key.trim().to_string();
        let value_raw = rest.trim();
        let mut value = value_raw.to_string();
        if value_raw == ">" || value_raw == "|" || value_raw == ">-" || value_raw == "|-" {
            let folded = value_raw.starts_with('>');
            let mut block: Vec<String> = Vec::new();
            i += 1;
            while i < fm_lines.len()
                && (fm_lines[i].starts_with(' ') || fm_lines[i].starts_with('\t'))
            {
                block.push(fm_lines[i].trim().to_string());
                i += 1;
            }
            value = if folded {
                block.join(" ")
            } else {
                block.join("\n")
            };
        } else {
            i += 1;
        }
        let value = unquote(&value);
        match key.as_str() {
            "name" => out.name = Some(value),
            "description" => out.description = Some(value),
            "license" => out.license = Some(value),
            _ => out.extra.push((key, value)),
        }
    }
    out
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        let inner = &s[1..s.len() - 1];
        return if s.starts_with('"') {
            inner
                .replace("\\\"", "\"")
                .replace("\\n", "\n")
                .replace("\\\\", "\\")
        } else {
            inner.replace("''", "'")
        };
    }
    s.to_string()
}

/// Canonical URL of `SKILL.md` for a skill source (`owner/repo`, `skillId`,
/// `ref`). `owner/repo` is the repository; the skill lives in the directory
/// `skills/<skill_id>` there. Other layouts are found via
/// [`CatalogHttp::locate_skill_md`].
pub fn skill_md_url(source: &str, skill_id: &str, git_ref: &str) -> String {
    format!("https://raw.githubusercontent.com/{source}/{git_ref}/skills/{skill_id}/SKILL.md")
}

// ---------------------------------------------------------------------------
// Pure parsers: npm plugins
// ---------------------------------------------------------------------------

/// Parse an npm search response (`keywords:opencode-plugin`).
pub fn parse_npm_search(body: &Value) -> Vec<CatalogEntry> {
    let mut out = Vec::new();
    let Some(objects) = body.get("objects").and_then(Value::as_array) else {
        return out;
    };
    for object in objects {
        let package = object.get("package").unwrap_or(object);
        let Some(name) = package
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let description = package
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let version = package
            .get("version")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        let homepage = package
            .get("links")
            .and_then(|l| l.get("homepage").or_else(|| l.get("repository")))
            .and_then(Value::as_str)
            .and_then(|u| validate_public_url(u, true));
        let keywords: Vec<String> = package
            .get("keywords")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();
        let score = object
            .get("score")
            .and_then(|s| s.get("final"))
            .and_then(Value::as_f64);
        out.push(CatalogEntry {
            id: format!("npm:{name}"),
            kind: CatalogKind::Plugin,
            name: name.to_string(),
            description,
            version,
            source: PROVIDER_NPM.to_string(),
            source_label: Some("npm".to_string()),
            homepage,
            install_spec: json!({
                "package": name,
                "installable": false,
                "reason": "opencode-plugin (JS/TS) несовместим с Rust-хостом routerai-plugin",
            }),
            installable: false,
            incompatible_reason: Some(
                "плагин для OpenCode (JS/TS) — несовместим с routerai-plugin (Rust)".to_string(),
            ),
            popularity: score.map(|s| (s * 100_000.0).round() as u64),
            required_env: Vec::new(),
            tags: keywords
                .into_iter()
                .filter(|k| k != "opencode-plugin")
                .collect(),
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Built-in catalogs (plugins + LSP reference)
// ---------------------------------------------------------------------------

/// Built-in plugin catalog: plugins that are compiled into the server binary
/// and can only be enabled/disabled (not installed from the network).
pub fn builtin_plugin_entries() -> Vec<CatalogEntry> {
    vec![
        CatalogEntry {
            id: "builtin:it.tools".to_string(),
            kind: CatalogKind::Plugin,
            name: "Integration tools".to_string(),
            description: "Встроенный плагин инструментов интеграции (it.tools): демонстрирует контракт routerai-plugin и доступен только для включения/выключения.".to_string(),
            version: Some("1.0.0".to_string()),
            source: PROVIDER_BUILTIN.to_string(),
            source_label: Some("встроенный".to_string()),
            homepage: None,
            install_spec: json!({ "installable": false, "reason": "встроенный плагин: включите его во вкладке «Установленные»", "pluginId": "it.tools" }),
            installable: false,
            incompatible_reason: Some("встроенный плагин: установка не требуется — включите его в списке установленных".to_string()),
            popularity: None,
            required_env: Vec::new(),
            tags: vec!["builtin".to_string()],
        },
    ]
}

/// LSP reference catalog: known language servers and their launch commands.
/// None of them are installable from the client — the binary must exist in
/// the server environment.
pub fn builtin_lsp_entries() -> Vec<CatalogEntry> {
    let items = [
        (
            "rust-analyzer",
            "rust-analyzer",
            "Rust language server",
            vec!["rs"],
            "rust",
        ),
        (
            "typescript-language-server",
            "typescript-language-server --stdio",
            "TypeScript / JavaScript language server",
            vec!["ts", "tsx", "js", "jsx"],
            "typescript",
        ),
        (
            "pyright",
            "pyright-langserver --stdio",
            "Python language server (Pyright)",
            vec!["py"],
            "python",
        ),
        ("gopls", "gopls", "Go language server", vec!["go"], "go"),
        (
            "clangd",
            "clangd",
            "C / C++ language server",
            vec!["c", "cc", "cpp", "h", "hpp"],
            "cpp",
        ),
    ];
    items
        .into_iter()
        .map(|(id, command, description, extensions, language)| CatalogEntry {
            id: format!("builtin:{id}"),
            kind: CatalogKind::Lsp,
            name: id.to_string(),
            description: description.to_string(),
            version: None,
            source: PROVIDER_BUILTIN.to_string(),
            source_label: Some("справочник".to_string()),
            homepage: None,
            install_spec: json!({
                "command": command,
                "languageId": language,
                "extensions": extensions,
                "installable": false,
            }),
            installable: false,
            incompatible_reason: Some("LSP-серверы задаются через ROUTERAI_LSP_SERVERS; бинарник должен быть установлен в окружении сервера".to_string()),
            popularity: None,
            required_env: Vec::new(),
            tags: extensions.iter().map(|e| e.to_string()).collect(),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Catalog state (providers + cache)
// ---------------------------------------------------------------------------

/// Shared catalog state held by `IdeState`.
#[derive(Clone)]
pub struct ExtensionsCatalog {
    http: CatalogHttp,
    cache: Arc<CatalogCache>,
}

impl Default for ExtensionsCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtensionsCatalog {
    /// Production catalog (real registries, 10 min cache).
    pub fn new() -> Self {
        Self {
            http: CatalogHttp::new(),
            cache: Arc::new(CatalogCache::new(CACHE_TTL)),
        }
    }

    /// Catalog with a custom HTTP client (tests: base overrides).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_http(http: CatalogHttp) -> Self {
        Self {
            http,
            cache: Arc::new(CatalogCache::new(CACHE_TTL)),
        }
    }

    /// Shared HTTP client.
    pub fn http(&self) -> &CatalogHttp {
        &self.http
    }

    /// Shared cache.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn cache(&self) -> &Arc<CatalogCache> {
        &self.cache
    }

    /// Search the catalog. `kind = None` searches every kind.
    pub async fn search(
        &self,
        kind: Option<CatalogKind>,
        query: &str,
        cursor: Option<&str>,
        limit: Option<usize>,
    ) -> Result<CatalogPage, CatalogError> {
        let query = query.trim();
        if query.chars().count() > 200 {
            return Err(CatalogError::bad_request(
                "поисковый запрос слишком длинный (макс. 200 символов)",
            ));
        }
        let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let cache_key = format!(
            "{}|{}|{}|{}",
            kind.map(|k| k.as_str()).unwrap_or("all"),
            query.to_lowercase(),
            cursor.unwrap_or(""),
            limit
        );
        if let Some(cached) = self.cache.get(&cache_key).await {
            if let Ok(page) = serde_json::from_value::<CatalogPage>(cached) {
                return Ok(page);
            }
        }
        let page = self.search_uncached(kind, query, cursor, limit).await?;
        // Only cache pages without provider errors so a transient outage is
        // retried on the next request.
        if page.providers.iter().all(|p| p.error.is_none()) {
            if let Ok(value) = serde_json::to_value(&page) {
                self.cache.put(cache_key, value).await;
            }
        }
        Ok(page)
    }

    async fn search_uncached(
        &self,
        kind: Option<CatalogKind>,
        query: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<CatalogPage, CatalogError> {
        let kinds: Vec<CatalogKind> = match kind {
            Some(k) => vec![k],
            None => CatalogKind::all().to_vec(),
        };
        let mut entries = Vec::new();
        let mut providers = Vec::new();
        let mut next_cursor = None;
        for k in &kinds {
            match k {
                CatalogKind::Mcp => {
                    let (mut list, next, error) = self.search_mcp(query, cursor, limit).await;
                    // next cursor is only meaningful when MCP is the only kind
                    if kind.is_some() && error.is_none() {
                        next_cursor = next;
                    }
                    let report = ProviderReport {
                        id: PROVIDER_MCP_REGISTRY.to_string(),
                        count: list.len(),
                        error,
                    };
                    entries.append(&mut list);
                    providers.push(report);
                }
                CatalogKind::Skill => {
                    let (mut list, error) = self.search_skills(query, limit).await;
                    let report = ProviderReport {
                        id: PROVIDER_SKILLS_SH.to_string(),
                        count: list.len(),
                        error,
                    };
                    entries.append(&mut list);
                    providers.push(report);
                }
                CatalogKind::Plugin => {
                    let mut builtin = filter_entries(builtin_plugin_entries(), query);
                    let builtin_count = builtin.len();
                    let (mut npm, error) = self.search_npm(query, limit).await;
                    let npm_count = npm.len();
                    builtin.append(&mut npm);
                    providers.push(ProviderReport {
                        id: PROVIDER_BUILTIN.to_string(),
                        count: builtin_count,
                        error: None,
                    });
                    providers.push(ProviderReport {
                        id: PROVIDER_NPM.to_string(),
                        count: npm_count,
                        error,
                    });
                    entries.append(&mut builtin);
                }
                CatalogKind::Lsp => {
                    let mut list = filter_entries(builtin_lsp_entries(), query);
                    providers.push(ProviderReport {
                        id: PROVIDER_BUILTIN.to_string(),
                        count: list.len(),
                        error: None,
                    });
                    entries.append(&mut list);
                }
            }
        }
        // When several kinds are requested the caller receives a mixed list:
        // order by popularity (entries without a score keep provider order).
        if kinds.len() > 1 {
            entries.sort_by(|a, b| b.popularity.unwrap_or(0).cmp(&a.popularity.unwrap_or(0)));
        }
        let kind = kind.unwrap_or(CatalogKind::Plugin);
        Ok(CatalogPage {
            kind,
            query: query.to_string(),
            entries,
            next_cursor,
            providers,
        })
    }

    async fn search_mcp(
        &self,
        query: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> (Vec<CatalogEntry>, Option<String>, Option<String>) {
        let mut url = format!(
            "https://registry.modelcontextprotocol.io/v0/servers?search={}&limit={}",
            urlencode(query),
            limit
        );
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            url.push_str("&cursor=");
            url.push_str(&urlencode(c));
        }
        match self.http.get_json(&url).await {
            Ok(body) => {
                let (entries, next) = parse_mcp_registry_search(&body);
                (entries, next, None)
            }
            Err(err) => {
                tracing::warn!(error = %err.message, "MCP registry search failed");
                (Vec::new(), None, Some(err.short()))
            }
        }
    }

    async fn search_skills(
        &self,
        query: &str,
        limit: usize,
    ) -> (Vec<CatalogEntry>, Option<String>) {
        let url = format!("https://skills.sh/api/search?q={}", urlencode(query));
        match self.http.get_json(&url).await {
            Ok(body) => {
                let mut entries = parse_skills_sh_search(&body);
                entries.truncate(limit);
                (entries, None)
            }
            Err(err) => {
                tracing::warn!(error = %err.message, "skills.sh search failed");
                (Vec::new(), Some(err.short()))
            }
        }
    }

    async fn search_npm(&self, query: &str, limit: usize) -> (Vec<CatalogEntry>, Option<String>) {
        let text = if query.is_empty() {
            "keywords:opencode-plugin".to_string()
        } else {
            format!("keywords:opencode-plugin {query}")
        };
        let url = format!(
            "https://registry.npmjs.org/-/v1/search?text={}&size={}",
            urlencode(&text),
            limit.min(20)
        );
        match self.http.get_json(&url).await {
            Ok(body) => (parse_npm_search(&body), None),
            Err(err) => {
                tracing::warn!(error = %err.message, "npm search failed");
                (Vec::new(), Some(err.short()))
            }
        }
    }

    /// Fetch details of one entry.
    pub async fn details(
        &self,
        kind: CatalogKind,
        id: &str,
    ) -> Result<CatalogEntryDetail, CatalogError> {
        match kind {
            CatalogKind::Mcp => self.mcp_details(id).await,
            CatalogKind::Skill => self.skill_details(id).await,
            CatalogKind::Plugin => {
                let all = builtin_plugin_entries();
                let found = all.into_iter().find(|e| e.id == id);
                if let Some(entry) = found {
                    return Ok(CatalogEntryDetail {
                        entry,
                        remotes: Vec::new(),
                        packages: Vec::new(),
                        skill: None,
                        notes: vec!["Встроенные плагины компилируются в сервер; из каталога их можно только включать/выключать.".to_string()],
                    });
                }
                if let Some(pkg) = id.strip_prefix("npm:") {
                    if !valid_npm_package(pkg) {
                        return Err(CatalogError::bad_request("некорректное имя npm-пакета"));
                    }
                    let url = format!("https://registry.npmjs.org/{}", urlencode(pkg));
                    let body = self.http.get_json(&url).await.map_err(http_to_catalog)?;
                    let entry = npm_package_entry(&body);
                    return Ok(CatalogEntryDetail {
                        entry,
                        remotes: Vec::new(),
                        packages: Vec::new(),
                        skill: None,
                        notes: vec!["Плагины OpenCode (JS/TS) несовместимы с Rust-хостом routerai-plugin и не могут быть установлены.".to_string()],
                    });
                }
                Err(CatalogError::not_found("плагин не найден в каталоге"))
            }
            CatalogKind::Lsp => {
                let all = builtin_lsp_entries();
                let entry = all
                    .into_iter()
                    .find(|e| e.id == id)
                    .ok_or_else(|| CatalogError::not_found("LSP-сервер не найден в справочнике"))?;
                Ok(CatalogEntryDetail {
                    entry,
                    remotes: Vec::new(),
                    packages: Vec::new(),
                    skill: None,
                    notes: vec!["Чтобы подключить LSP-сервер, добавьте его в ROUTERAI_LSP_SERVERS (команда должна существовать в окружении сервера).".to_string()],
                })
            }
        }
    }

    async fn mcp_details(&self, id: &str) -> Result<CatalogEntryDetail, CatalogError> {
        let name = mcp_registry_name(id).ok_or_else(|| {
            CatalogError::bad_request("id MCP-записи должен иметь вид registry:<name>")
        })?;
        let url = format!(
            "https://registry.modelcontextprotocol.io/v0/servers?search={}&limit=50",
            urlencode(name)
        );
        let body = self.http.get_json(&url).await.map_err(http_to_catalog)?;
        let (entries, _) = parse_mcp_registry_search(&body);
        let entry = entries
            .into_iter()
            .find(|e| e.source_label.as_deref() == Some(name) || e.id == id)
            .ok_or_else(|| CatalogError::not_found("MCP-сервер не найден в реестре"))?;
        let remotes: Vec<McpRemote> = entry
            .install_spec
            .get("remotes")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let packages: Vec<McpPackage> = entry
            .install_spec
            .get("packages")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut notes = Vec::new();
        if !packages.is_empty() {
            notes.push("Пакетные (stdio) дистрибутивы требуют запуска локальной команды и пока не поддерживаются — можно установить только remote Streamable HTTP.".to_string());
        }
        Ok(CatalogEntryDetail {
            entry,
            remotes,
            packages,
            skill: None,
            notes,
        })
    }

    async fn skill_details(&self, id: &str) -> Result<CatalogEntryDetail, CatalogError> {
        let (source, skill_id) = split_skill_source(id).ok_or_else(|| {
            CatalogError::bad_request("ожидается источник навыка вида owner/repo/skill")
        })?;
        let url = skill_md_url(&source, &skill_id, "main");
        let raw = match self
            .http
            .get_raw_skill_file(&url, MAX_SKILL_FILE_BYTES)
            .await
        {
            Ok(raw) => raw,
            Err(err) if err.is_not_found() => {
                let located = self
                    .http
                    .locate_skill_md(&source, &skill_id, "main")
                    .await
                    .ok_or_else(|| http_to_catalog(err))?;
                self.http
                    .get_raw_skill_file(&located, MAX_SKILL_FILE_BYTES)
                    .await
                    .map_err(http_to_catalog)?
            }
            Err(err) => return Err(http_to_catalog(err)),
        };
        let parsed = parse_skill_markdown(&raw);
        let description = parsed.description.clone().unwrap_or_default();
        let entry = CatalogEntry {
            id: format!("{source}/{skill_id}"),
            kind: CatalogKind::Skill,
            name: parsed.name.clone().unwrap_or_else(|| skill_id.clone()),
            description: description.clone(),
            version: None,
            source: PROVIDER_SKILLS_SH.to_string(),
            source_label: Some(source.clone()),
            homepage: Some(format!("https://github.com/{source}")),
            install_spec: json!({ "source": source, "skillId": skill_id, "ref": "main" }),
            installable: true,
            incompatible_reason: None,
            popularity: None,
            required_env: Vec::new(),
            tags: Vec::new(),
        };
        let preview: String = parsed.body.chars().take(1200).collect();
        Ok(CatalogEntryDetail {
            entry,
            remotes: Vec::new(),
            packages: Vec::new(),
            skill: Some(SkillDetail {
                source,
                skill_id,
                git_ref: "main".to_string(),
                license: parsed.license,
                instructions_preview: if preview.is_empty() {
                    None
                } else {
                    Some(preview)
                },
            }),
            notes: vec![
                "Навык будет скачан с GitHub и сконвертирован в skill.toml + instructions.md."
                    .to_string(),
            ],
        })
    }
}

/// Maximum size of a downloaded skill file (`SKILL.md` / resource).
pub const MAX_SKILL_FILE_BYTES: usize = 512 * 1024;

fn http_to_catalog(err: HttpError) -> CatalogError {
    if err.is_not_found() {
        CatalogError::not_found("запись не найдена в источнике")
    } else {
        CatalogError::upstream(err.message)
    }
}

/// npm package names are lowercase, may be scoped (`@scope/name`), and contain
/// only `[a-z0-9._~-]` (plus one leading `@` and `/` for scopes).
fn valid_npm_package(name: &str) -> bool {
    if name.is_empty() || name.len() > 214 {
        return false;
    }
    let (scope, rest) = match name.strip_prefix('@') {
        Some(after) => match after.split_once('/') {
            Some((scope, rest)) => (Some(scope), rest),
            None => return false,
        },
        None => (None, name),
    };
    let ok_seg = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-' | '~')
            })
    };
    rest.contains('/') == false && ok_seg(rest) && scope.map(ok_seg).unwrap_or(true)
}

fn filter_entries(entries: Vec<CatalogEntry>, query: &str) -> Vec<CatalogEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|e| {
            e.name.to_lowercase().contains(&q)
                || e.description.to_lowercase().contains(&q)
                || e.tags.iter().any(|t| t.to_lowercase().contains(&q))
        })
        .collect()
}

fn npm_package_entry(body: &Value) -> CatalogEntry {
    let name = body
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let description = body
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let version = body
        .get("dist-tags")
        .and_then(|t| t.get("latest"))
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let homepage = body
        .get("homepage")
        .and_then(Value::as_str)
        .and_then(|u| validate_public_url(u, true));
    CatalogEntry {
        id: format!("npm:{name}"),
        kind: CatalogKind::Plugin,
        name,
        description,
        version,
        source: PROVIDER_NPM.to_string(),
        source_label: Some("npm".to_string()),
        homepage,
        install_spec: json!({
            "installable": false,
            "reason": "opencode-plugin (JS/TS) несовместим с Rust-хостом routerai-plugin",
        }),
        installable: false,
        incompatible_reason: Some(
            "плагин для OpenCode (JS/TS) — несовместим с routerai-plugin (Rust)".to_string(),
        ),
        popularity: None,
        required_env: Vec::new(),
        tags: Vec::new(),
    }
}

/// A single safe path segment in a skill source (`owner`, `repo`, `skillId`).
pub fn valid_skill_path_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Split a skill id (`owner/repo/skillId`) into `(owner/repo, skillId)`.
/// Both parts are validated against a strict charset (no `..`, no slashes).
pub fn split_skill_source(id: &str) -> Option<(String, String)> {
    let mut parts = id.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let skill = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if valid_skill_path_part(owner) && valid_skill_path_part(repo) && valid_skill_path_part(skill) {
        Some((format!("{owner}/{repo}"), skill.to_string()))
    } else {
        None
    }
}

/// Percent-encode a query-string component.
pub fn urlencode(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mcp_registry_search_with_remote_and_package() {
        let body: Value = serde_json::from_str(
            r#"{
              "servers": [
                {
                  "server": {
                    "name": "io.github.acme/crm",
                    "description": "CRM tools",
                    "version": "1.2.0",
                    "websiteUrl": "https://acme.example.com",
                    "remotes": [
                      { "type": "streamable-http", "url": "https://mcp.acme.example.com/mcp",
                        "headers": [{ "name": "Authorization", "isSecret": true, "isRequired": true }] }
                    ],
                    "packages": [
                      { "registryType": "npm", "identifier": "@acme/crm-mcp", "version": "1.2.0",
                        "runtimeHint": "npx", "transport": { "type": "stdio" },
                        "environmentVariables": [{ "name": "ACME_API_KEY", "isSecret": true, "isRequired": true }] }
                    ]
                  },
                  "_meta": {}
                },
                {
                  "server": {
                    "name": "io.github.acme/local-only",
                    "description": "stdio only",
                    "packages": [{ "registryType": "pypi", "identifier": "local-mcp", "transport": { "type": "stdio" } }]
                  }
                },
                { "server": { "name": "io.github.bad/remote", "remotes": [{ "type": "streamable-http", "url": "http://127.0.0.1:9/mcp" }] } }
              ],
              "metadata": { "nextCursor": "abc", "count": 3 }
            }"#,
        )
        .unwrap();
        let (entries, next) = parse_mcp_registry_search(&body);
        assert_eq!(next.as_deref(), Some("abc"));
        assert_eq!(entries.len(), 3);
        let crm = &entries[0];
        assert_eq!(crm.id, "registry:io.github.acme/crm");
        assert_eq!(crm.name, "crm");
        assert_eq!(crm.version.as_deref(), Some("1.2.0"));
        assert!(crm.installable);
        assert!(crm.incompatible_reason.is_none());
        assert_eq!(crm.install_spec["transport"], "streamable-http");
        assert_eq!(crm.required_env.len(), 1);
        assert_eq!(crm.required_env[0].name, "Authorization");
        assert!(crm.required_env[0].is_secret);

        let local = &entries[1];
        assert!(!local.installable);
        assert!(local
            .incompatible_reason
            .as_deref()
            .unwrap()
            .contains("stdio"));

        // Loopback remote URL is dropped by the public-URL validator.
        let bad = &entries[2];
        assert!(!bad.installable);
        assert_eq!(bad.install_spec["remotes"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn parses_skills_sh_search_and_skill_markdown() {
        let body: Value = serde_json::from_str(
            r#"{"query":"pdf","skills":[
              {"id":"anthropics/skills/pdf","source":"anthropics/skills","skillId":"pdf","name":"pdf","installs":255387},
              {"id":"spam.surge.sh/x","source":"spam.surge.sh","skillId":"x","name":"x","installs":5},
              {"id":"../evil/skill","source":"../evil","skillId":"skill","name":"evil","installs":1}
            ]}"#,
        )
        .unwrap();
        let entries = parse_skills_sh_search(&body);
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.id, "anthropics/skills/pdf");
        assert_eq!(e.kind, CatalogKind::Skill);
        assert_eq!(e.popularity, Some(255387));
        assert!(e.installable);
        assert_eq!(e.install_spec["source"], "anthropics/skills");
        assert_eq!(e.install_spec["skillId"], "pdf");

        let md = "---\nname: pdf\ndescription: >\n  Work with PDF files.\n  Always.\nlicense: MIT\n---\n\n# Guide\n\nBody\n";
        let parsed = parse_skill_markdown(md);
        assert_eq!(parsed.name.as_deref(), Some("pdf"));
        assert_eq!(
            parsed.description.as_deref(),
            Some("Work with PDF files. Always.")
        );
        assert_eq!(parsed.license.as_deref(), Some("MIT"));
        assert_eq!(parsed.body, "# Guide\n\nBody");

        let plain = parse_skill_markdown("no frontmatter");
        assert_eq!(plain.body, "no frontmatter");
        assert!(plain.name.is_none());

        assert_eq!(
            split_skill_source("anthropics/skills/pdf"),
            Some(("anthropics/skills".into(), "pdf".into()))
        );
        assert!(split_skill_source("anthropics/skills").is_none());
        assert!(split_skill_source("a/b/../c").is_none());
        assert!(split_skill_source("a/b/c/d").is_none());
    }

    #[test]
    fn parses_npm_search_as_incompatible() {
        let body: Value = serde_json::from_str(
            r#"{"objects":[
              {"package":{"name":"opencode-foo","version":"0.1.0","description":"Foo","keywords":["opencode-plugin","foo"],
               "links":{"homepage":"https://example.com/foo"}},"score":{"final":0.42}}
            ]}"#,
        )
        .unwrap();
        let entries = parse_npm_search(&body);
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.id, "npm:opencode-foo");
        assert_eq!(e.kind, CatalogKind::Plugin);
        assert!(!e.installable);
        assert!(e
            .incompatible_reason
            .as_deref()
            .unwrap()
            .contains("несовместим"));
        assert_eq!(e.tags, vec!["foo".to_string()]);
        assert_eq!(e.popularity, Some(42000));
    }

    #[test]
    fn rejects_non_public_and_non_https_urls() {
        assert!(validate_public_url("https://mcp.example.com/mcp", false).is_some());
        assert!(validate_public_url("http://mcp.example.com/mcp", false).is_none());
        assert!(validate_public_url("http://mcp.example.com/mcp", true).is_some());
        assert!(validate_public_url("http://127.0.0.1:8080/mcp", true).is_none());
        assert!(validate_public_url("http://169.254.169.254/latest", true).is_none());
        assert!(validate_public_url("https://user:pass@example.com/x", false).is_none());
    }

    #[test]
    fn builtin_catalogs_filter_by_query() {
        let plugins = builtin_plugin_entries();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].kind, CatalogKind::Plugin);
        assert!(!plugins[0].installable);
        let lsp = builtin_lsp_entries();
        assert!(lsp.iter().any(|e| e.id == "builtin:rust-analyzer"));
        let filtered = filter_entries(lsp, "python");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "builtin:pyright");
    }

    #[tokio::test]
    async fn cache_respects_ttl() {
        let cache = CatalogCache::new(Duration::from_millis(20));
        cache.put("k".into(), json!({"a": 1})).await;
        assert_eq!(cache.len().await, 1);
        assert!(cache.get("k").await.is_some());
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(cache.get("k").await.is_none());
    }

    #[test]
    fn urlencode_escapes_reserved_chars() {
        assert_eq!(urlencode("github mcp"), "github%20mcp");
        assert_eq!(urlencode("a/b?c=1&d"), "a%2Fb%3Fc%3D1%26d");
    }

    #[tokio::test]
    async fn locate_skill_md_finds_unique_skill_directory() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/obra/superpowers/git/trees/main"))
            .and(query_param("recursive", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "truncated": false,
                "tree": [
                    {"path": "README.md", "type": "blob"},
                    {"path": "skills/requesting-code-review/SKILL.md", "type": "blob"},
                    {"path": "skills/receiving-code-review/SKILL.md", "type": "blob"},
                    {"path": "skills/requesting-code-review", "type": "tree"},
                ],
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/nested/git/trees/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "truncated": false,
                "tree": [
                    {"path": "skills/engineering/code-review/SKILL.md", "type": "blob"},
                    {"path": "skills/engineering/code-review/agents/reviewer.md", "type": "blob"},
                ],
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/dupes/git/trees/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "truncated": false,
                "tree": [
                    {"path": "a/review/SKILL.md", "type": "blob"},
                    {"path": "b/review/SKILL.md", "type": "blob"},
                ],
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/acme/truncated/git/trees/main"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "truncated": true,
                "tree": [{"path": "skills/review/SKILL.md", "type": "blob"}],
            })))
            .mount(&server)
            .await;

        let http = CatalogHttp::new().with_base_override("api.github.com", server.uri());

        // Unique match under `skills/<name>/SKILL.md`.
        let located = http
            .locate_skill_md("obra/superpowers", "requesting-code-review", "main")
            .await;
        assert_eq!(
            located.as_deref(),
            Some("https://raw.githubusercontent.com/obra/superpowers/main/skills/requesting-code-review/SKILL.md")
        );
        // Nested layout (`skills/engineering/<name>/SKILL.md`) is found too.
        let nested = http
            .locate_skill_md("acme/nested", "code-review", "main")
            .await;
        assert_eq!(
            nested.as_deref(),
            Some("https://raw.githubusercontent.com/acme/nested/main/skills/engineering/code-review/SKILL.md")
        );
        // Ambiguous matches and truncated trees are not guessed.
        assert_eq!(
            http.locate_skill_md("acme/dupes", "review", "main").await,
            None
        );
        assert_eq!(
            http.locate_skill_md("acme/truncated", "review", "main")
                .await,
            None
        );
        // Unknown repository (404) → None.
        assert_eq!(
            http.locate_skill_md("acme/missing", "review", "main").await,
            None
        );
    }
}
