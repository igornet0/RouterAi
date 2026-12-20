//! Thin GitHub REST API client: HTTP, auth headers, errors, rate limits,
//! pagination, timeout and JSON.
//!
//! This module knows nothing about Issues — it exposes generic `get_json`,
//! `post_json`, `patch_json` and `get_paginated` primitives used by the
//! service layer.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, LINK};
use reqwest::{redirect, Client, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use zeroize::Zeroizing;

use super::config::GitHubConfig;
use super::error::{GitHubError, RateLimit};

/// Versioned User-Agent derived from the crate version (`rtools/<version>`)
/// instead of a hardcoded stale string (audit TD-03).
pub const USER_AGENT_VALUE: &str = concat!("rtools/", env!("CARGO_PKG_VERSION"));
const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Overall timeout of a streaming transfer (asset upload/download): an idle
/// or stalled connection must not hang a command forever. Large files are
/// streamed, so the limit is generous.
pub const STREAMING_TIMEOUT_SECS: u64 = 30 * 60;

/// Maximum items per page accepted by GitHub.
pub const MAX_PER_PAGE: u32 = 100;

/// Retry policy for idempotent (GET) requests: total attempts including the
/// first one, the longest delay we are willing to sleep for a single retry,
/// and the base exponential backoff.
const RETRY_MAX_ATTEMPTS: u32 = 3;
const RETRY_MAX_WAIT: Duration = Duration::from_secs(10);
const RETRY_BASE_DELAY_MS: u64 = 500;

/// One page of a paginated API response.
#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub has_next: bool,
    pub next_page: Option<u32>,
}

/// HTTP client for the GitHub REST API.
///
/// Cloning the client is cheap: the regular and streaming `reqwest::Client`s
/// (and their connection pools) are shared through `Arc`.
#[derive(Clone)]
pub struct GitHubClient {
    http: Client,
    /// Streaming client without an overall request timeout. Built once and
    /// shared by every `for_streaming()` clone, so asset uploads/downloads
    /// reuse the same connection pool.
    streaming: Arc<Client>,
    api_base: String,
    /// SEC-08: the token is held in a zeroizing buffer, so it is wiped on
    /// drop instead of lingering in freed memory (and is never printed).
    token: Option<Zeroizing<String>>,
    timeout: Duration,
}

impl fmt::Debug for GitHubClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubClient")
            .field("api_base", &self.api_base)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

fn api_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        "X-GitHub-Api-Version",
        HeaderValue::from_static("2022-11-28"),
    );
    headers
}

/// Whether `url` may receive the configured credentials: the configured API
/// host (same scheme, any port) or `https://uploads.github.com` without an
/// explicit port.
fn url_is_trusted(api_base: &str, url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Ok(base) = reqwest::Url::parse(api_base) {
        // The host *and* the port must match: two services on `127.0.0.1`
        // with different ports are different origins.
        if base.host_str() == Some(host)
            && base.scheme() == url.scheme()
            && base.port_or_known_default() == url.port_or_known_default()
        {
            return true;
        }
    }
    host.eq_ignore_ascii_case("uploads.github.com")
        && url.scheme() == "https"
        && url.port().is_none()
}

/// Redirect policy shared by every client: a redirect is followed only to a
/// trusted host (see [`url_is_trusted`]); anything else is refused instead of
/// silently sending the request (and its `Authorization` header) elsewhere.
/// At most 10 hops are followed, like the reqwest default.
fn trusted_redirect_policy(api_base: &str) -> redirect::Policy {
    let api_base = api_base.to_string();
    redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        if url_is_trusted(&api_base, attempt.url()) {
            attempt.follow()
        } else {
            let target = attempt.url().to_string();
            attempt.error(format!(
                "refusing to follow redirect to untrusted host {target}"
            ))
        }
    })
}

fn build_streaming_client(
    api_base: &str,
    connect_timeout: Duration,
) -> Result<Client, GitHubError> {
    Client::builder()
        .user_agent(USER_AGENT_VALUE)
        .default_headers(api_headers())
        .connect_timeout(connect_timeout)
        .timeout(Duration::from_secs(STREAMING_TIMEOUT_SECS))
        .redirect(trusted_redirect_policy(api_base))
        .build()
        .map_err(GitHubError::from)
}

impl GitHubClient {
    /// Build a client from resolved configuration.
    pub fn from_config(config: &GitHubConfig) -> Result<Self, GitHubError> {
        Self::build(
            config.api_base(),
            config.token().map(super::config::token_zeroizing),
            Duration::from_secs(DEFAULT_TIMEOUT_SECS),
        )
    }

    /// Build a client with an explicit base URL, token and timeout.
    ///
    /// The token is moved into a zeroizing buffer (SEC-08).
    pub fn build(
        api_base: &str,
        token: Option<Zeroizing<String>>,
        timeout: Duration,
    ) -> Result<Self, GitHubError> {
        let http = Client::builder()
            .user_agent(USER_AGENT_VALUE)
            .default_headers(api_headers())
            .timeout(timeout)
            .redirect(trusted_redirect_policy(api_base))
            .build()
            .map_err(GitHubError::from)?;
        let streaming = Arc::new(build_streaming_client(api_base, timeout)?);
        Ok(Self {
            http,
            streaming,
            api_base: api_base.trim_end_matches('/').to_string(),
            token,
            timeout,
        })
    }

    /// Like [`build`](Self::build) but without the default request timeout —
    /// intended for streaming release asset transfers, where a large file may
    /// legitimately take longer than the JSON API timeout. Transport errors
    /// still map to [`GitHubError::Timeout`] when the connect phase times out.
    pub fn build_streaming(
        api_base: &str,
        token: Option<Zeroizing<String>>,
        connect_timeout: Duration,
    ) -> Result<Self, GitHubError> {
        let http = build_streaming_client(api_base, connect_timeout)?;
        Ok(Self {
            streaming: Arc::new(build_streaming_client(api_base, connect_timeout)?),
            http,
            api_base: api_base.trim_end_matches('/').to_string(),
            token,
            timeout: connect_timeout,
        })
    }

    /// A clone of this client that shares the same endpoint, token and
    /// streaming connection pool, but has no overall request timeout
    /// (streaming transfers).
    pub fn for_streaming(&self) -> Result<Self, GitHubError> {
        Ok(Self {
            http: self.streaming.as_ref().clone(),
            streaming: Arc::clone(&self.streaming),
            api_base: self.api_base.clone(),
            token: self.token.clone(),
            timeout: self.timeout,
        })
    }

    /// Build a client against a mock server (`wiremock`) with a token.
    pub fn with_base_and_token(api_base: &str, token: &str) -> Result<Self, GitHubError> {
        Self::build(
            api_base,
            Some(Zeroizing::new(token.to_string())),
            Duration::from_secs(DEFAULT_TIMEOUT_SECS),
        )
    }

    /// Configured API base URL.
    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    /// Configured timeout.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// Whether a token was configured. Never exposes the token itself.
    pub fn has_token(&self) -> bool {
        self.token.is_some()
    }

    fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else if path.starts_with('/') {
            format!("{}{}", self.api_base, path)
        } else {
            format!("{}/{}", self.api_base, path)
        }
    }

    /// Whether an absolute URL may be sent with the configured credentials.
    ///
    /// API paths (relative) always target `api_base`. Absolute URLs are only
    /// accepted for hosts that legitimately receive the token:
    ///   * the host of `api_base` itself (mock servers, GitHub Enterprise);
    ///   * `uploads.github.com` (the release asset upload host returned by
    ///     `upload_url`).
    ///
    /// Anything else (including a redirect or a tampered `upload_url` pointing
    /// at another host) is refused so `Authorization` never leaks off-host.
    pub fn is_trusted_url(&self, url: &str) -> bool {
        let Ok(target) = reqwest::Url::parse(url) else {
            return false;
        };
        url_is_trusted(&self.api_base, &target)
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.token {
            Some(token) => req.bearer_auth(token.as_str()),
            None => req,
        }
    }

    /// Send a request, retrying transient failures for idempotent GET
    /// requests only. Non-GET methods are never retried: a POST/PATCH/PUT/
    /// DELETE may already have been applied even when the response was lost.
    async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(String, String)],
        body: Option<Value>,
    ) -> Result<reqwest::Response, GitHubError> {
        let retryable = method == Method::GET;
        let max_attempts = if retryable { RETRY_MAX_ATTEMPTS } else { 1 };
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            match self.send_once(&method, path, query, body.as_ref()).await {
                Ok(Ok(resp)) => return Ok(resp),
                Ok(Err((err, wait_hint))) => {
                    let wait = wait_hint.unwrap_or_else(|| retry_backoff(attempt));
                    // Stop when the request is not retryable, the attempt
                    // budget is exhausted, or the server asks us to wait
                    // longer than we are willing to block.
                    if !retryable || attempt >= max_attempts || wait > RETRY_MAX_WAIT {
                        return Err(err);
                    }
                    tokio::time::sleep(wait).await;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// One HTTP attempt. `Ok(Ok(resp))` is a success response;
    /// `Ok(Err((err, wait)))` is a retryable failure; `Err(err)` is a
    /// failure that must not be retried.
    #[allow(clippy::type_complexity)]
    async fn send_once(
        &self,
        method: &Method,
        path: &str,
        query: &[(String, String)],
        body: Option<&Value>,
    ) -> Result<Result<reqwest::Response, (GitHubError, Option<Duration>)>, GitHubError> {
        let mut req = self
            .http
            .request(method.clone(), self.url(path))
            .query(query);
        req = self.apply_auth(req);
        if let Some(body) = body {
            req = req.json(body);
        }
        let resp = match req.send().await {
            Ok(resp) => resp,
            Err(e) => {
                let retryable = e.is_timeout() || e.is_connect();
                let err = self.map_transport(e);
                return if retryable {
                    Ok(Err((err, None)))
                } else {
                    Err(err)
                };
            }
        };
        let status = resp.status();
        if status.is_success() {
            return Ok(Ok(resp));
        }
        let code = status.as_u16();
        let retryable = matches!(code, 429 | 502 | 503 | 504)
            || (code == 403 && is_rate_limited_response(403, resp.headers(), None));
        let (err, wait) = self.map_error_response_with_hint(resp).await;
        if retryable {
            Ok(Err((err, wait)))
        } else {
            Err(err)
        }
    }

    fn map_transport(&self, e: reqwest::Error) -> GitHubError {
        if e.is_timeout() {
            GitHubError::Timeout {
                seconds: self.timeout.as_secs(),
            }
        } else {
            // `e.to_string()` only reports the URL; walk the source chain so
            // the concrete reason (e.g. a refused redirect) is preserved.
            let mut msg = e.to_string();
            let mut source = std::error::Error::source(&e);
            while let Some(cause) = source {
                let text = cause.to_string();
                if !msg.contains(&text) {
                    msg.push_str(": ");
                    msg.push_str(&text);
                }
                source = cause.source();
            }
            GitHubError::Network(msg)
        }
    }

    async fn map_error_response_with_hint(
        &self,
        resp: reqwest::Response,
    ) -> (GitHubError, Option<Duration>) {
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let reason = resp
            .status()
            .canonical_reason()
            .unwrap_or("error")
            .to_string();
        let text = resp.text().await.unwrap_or_default();
        let message = parse_error_message(&text).unwrap_or(reason);
        let rate = rate_limit_from_response(status, &headers, &message);
        let wait = retry_wait_hint(status, &headers, &message, rate.as_ref());
        (GitHubError::from_status(status, message, rate), wait)
    }

    /// GET a single JSON resource.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<T, GitHubError> {
        let resp = self.send(Method::GET, path, query, None).await?;
        decode_json(resp).await
    }

    /// POST a JSON body and decode the JSON response.
    pub async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, GitHubError> {
        let value = serde_json::to_value(body)
            .map_err(|e| GitHubError::Decode(format!("serialize request: {e}")))?;
        let resp = self.send(Method::POST, path, &[], Some(value)).await?;
        decode_json(resp).await
    }

    /// PATCH a JSON body and decode the JSON response.
    pub async fn patch_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, GitHubError> {
        let value = serde_json::to_value(body)
            .map_err(|e| GitHubError::Decode(format!("serialize request: {e}")))?;
        let resp = self.send(Method::PATCH, path, &[], Some(value)).await?;
        decode_json(resp).await
    }

    /// PUT a JSON body and decode the JSON response.
    pub async fn put_json<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, GitHubError> {
        let value = serde_json::to_value(body)
            .map_err(|e| GitHubError::Decode(format!("serialize request: {e}")))?;
        let resp = self.send(Method::PUT, path, &[], Some(value)).await?;
        decode_json(resp).await
    }

    /// POST a GraphQL query to the GitHub GraphQL endpoint derived from
    /// `api_base` (`https://api.github.com` → `https://api.github.com/graphql`,
    /// `https://ghe.example/api/v3` → `https://ghe.example/api/graphql`).
    ///
    /// Returns the raw JSON envelope (`{ "data": ..., "errors": [...] }`);
    /// callers inspect `errors`.
    pub async fn graphql<B: Serialize>(&self, body: &B) -> Result<Value, GitHubError> {
        let value = serde_json::to_value(body)
            .map_err(|e| GitHubError::Decode(format!("serialize request: {e}")))?;
        let mut req = self
            .http
            .post(self.graphql_url())
            .header(ACCEPT, HeaderValue::from_static("application/json"))
            .json(&value);
        req = self.apply_auth(req);
        let resp = req.send().await.map_err(|e| self.map_transport(e))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(self.map_error_response_with_hint(resp).await.0);
        }
        decode_json(resp).await
    }

    /// GraphQL endpoint derived from the configured REST API base.
    pub fn graphql_url(&self) -> String {
        let base = self.api_base.trim_end_matches('/');
        if let Some(root) = base.strip_suffix("/api/v3") {
            format!("{root}/api/graphql")
        } else {
            format!("{base}/graphql")
        }
    }

    /// DELETE with no request body and no response body (204/200/202).
    pub async fn send_no_content(&self, method: Method, path: &str) -> Result<(), GitHubError> {
        let resp = self.send(method, path, &[], None).await?;
        // Drain the body so the connection can be reused.
        let _ = resp.bytes().await;
        Ok(())
    }

    /// DELETE with a JSON request body, discarding the response body.
    pub async fn delete_with_body<B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<(), GitHubError> {
        let value = serde_json::to_value(body)
            .map_err(|e| GitHubError::Decode(format!("serialize request: {e}")))?;
        let resp = self.send(Method::DELETE, path, &[], Some(value)).await?;
        let _ = resp.bytes().await;
        Ok(())
    }

    /// Send a JSON request body with no response body (204/201/202).
    pub async fn send_with_body<B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: &B,
    ) -> Result<(), GitHubError> {
        let value = serde_json::to_value(body)
            .map_err(|e| GitHubError::Decode(format!("serialize request: {e}")))?;
        let resp = self.send(method, path, &[], Some(value)).await?;
        let _ = resp.bytes().await;
        Ok(())
    }

    /// Like [`send_json_or_empty`](Self::send_json_or_empty), but decodes the
    /// response into `T` when the body is present, returning `None` only for
    /// an empty body (`204`/`200` with no content). A non-empty body that is
    /// not valid JSON or does not match `T` is a [`GitHubError::Decode`].
    pub async fn send_json_opt<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
    ) -> Result<Option<T>, GitHubError> {
        let value = self.send_json_or_empty(method, path).await?;
        if value.is_null() {
            return Ok(None);
        }
        serde_json::from_value(value)
            .map(Some)
            .map_err(|e| GitHubError::Decode(format!("invalid JSON from GitHub API: {e}")))
    }

    /// Send a request with no body and decode a JSON response body when
    /// present. Returns `Value::Null` for an empty body (`204`); a non-empty
    /// body that is not valid JSON is a [`GitHubError::Decode`] error. Non-2xx
    /// responses are mapped through the standard error mapping.
    pub async fn send_json_or_empty(
        &self,
        method: Method,
        path: &str,
    ) -> Result<Value, GitHubError> {
        let resp = self.send(method, path, &[], None).await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| GitHubError::Network(e.to_string()))?;
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes)
            .map_err(|e| GitHubError::Decode(format!("invalid JSON from GitHub API: {e}")))
    }

    /// Raw GET returning the response bytes (used for log archives and
    /// non-JSON bodies). Non-2xx responses are mapped through the standard
    /// error mapping.
    pub async fn get_bytes(&self, path: &str) -> Result<Vec<u8>, GitHubError> {
        let resp = self.send(Method::GET, path, &[], None).await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| GitHubError::Network(e.to_string()))?;
        Ok(bytes.to_vec())
    }

    /// Start a raw GET and return the streaming response (used for release
    /// asset downloads: the body is streamed to disk instead of buffered in
    /// memory). Non-2xx responses are mapped through the standard error
    /// mapping.
    pub async fn get_stream(
        &self,
        path: &str,
        accept: Option<&str>,
    ) -> Result<reqwest::Response, GitHubError> {
        let mut req = self.http.request(Method::GET, self.url(path));
        if let Some(accept) = accept {
            if let Ok(value) = HeaderValue::from_str(accept) {
                req = req.header(ACCEPT, value);
            }
        }
        req = self.apply_auth(req);
        let resp = req.send().await.map_err(|e| self.map_transport(e))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        Err(self.map_error_response_with_hint(resp).await.0)
    }

    /// POST a raw body stream (no JSON encoding) with an explicit
    /// `Content-Type` and decode the JSON response. `body` yields chunks as
    /// they become available, so large files are streamed rather than loaded
    /// into memory. Non-2xx responses are mapped through the standard error
    /// mapping.
    ///
    /// `path` is normally an API path relative to `api_base`. An absolute URL
    /// is accepted only when [`is_trusted_url`](Self::is_trusted_url) approves
    /// its host (the configured API host or `uploads.github.com`); otherwise
    /// the request is rejected with [`GitHubError::Validation`] before any
    /// credentials are attached.
    pub async fn post_stream<S, T>(
        &self,
        path: &str,
        content_type: &str,
        body: S,
        content_length: Option<u64>,
    ) -> Result<T, GitHubError>
    where
        S: futures::Stream<Item = Result<Vec<u8>, std::io::Error>> + Send + 'static,
        T: DeserializeOwned,
    {
        if (path.starts_with("http://") || path.starts_with("https://"))
            && !self.is_trusted_url(path)
        {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "refusing to send upload credentials to untrusted host in {path:?}"
                ),
            });
        }
        let body = futures::StreamExt::map(body, |r| r.map(bytes::Bytes::from));
        let mut req = self
            .http
            .request(Method::POST, self.url(path))
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(reqwest::Body::wrap_stream(body));
        if let Some(len) = content_length {
            req = req.header(reqwest::header::CONTENT_LENGTH, len);
        }
        req = self.apply_auth(req);
        let resp = req.send().await.map_err(|e| self.map_transport(e))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(self.map_error_response_with_hint(resp).await.0);
        }
        decode_json(resp).await
    }

    /// GET a single page of a list endpoint, following `Link: rel="next"`.
    pub async fn get_page<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<Page<T>, GitHubError> {
        let resp = self.send(Method::GET, path, query, None).await?;
        let link_header = resp
            .headers()
            .get(LINK)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let next_url = link_header
            .as_deref()
            .and_then(parse_next_link)
            .filter(|url| self.is_trusted_url(url));
        let items: Vec<T> = decode_json(resp).await?;
        // Only a well-formed `rel="next"` link on a trusted host drives
        // pagination. A malformed or unrelated `Link` header (no next,
        // invalid URL, foreign host) means "no next".
        let next_page = next_url.as_deref().and_then(|url| {
            extract_page_param(url).or_else(|| {
                // Link header present but without `page=` — assume next.
                query
                    .iter()
                    .find(|(k, _)| k == "page")
                    .and_then(|(_, v)| v.parse::<u32>().ok())
                    .map(|p| p + 1)
            })
        });
        let has_next = next_page.is_some();
        Ok(Page {
            items,
            has_next,
            next_page,
        })
    }

    /// GET exactly one page of an envelope endpoint and return the decoded
    /// object. Reads only the first page: a `Link: rel="next"` header is
    /// ignored, which is what callers want when they ask for `per_page=1`
    /// (looking up a single item and stopping rather than walking history).
    pub async fn get_first_page<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<T, GitHubError> {
        let resp = self.send(Method::GET, path, query, None).await?;
        decode_json(resp).await
    }

    /// Follow pagination and collect up to `max_items` items.
    ///
    /// Pagination is driven by the `Link: rel="next"` header, with a
    /// `page=` fallback if the header is present without a page parameter.
    /// Stops early once `max_items` items have been collected.
    pub async fn get_paginated<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
        max_items: Option<usize>,
    ) -> Result<Vec<T>, GitHubError> {
        self.get_paginated_with(path, query, max_items, decode_json::<Vec<T>>)
            .await
    }

    /// Like [`get_paginated`](Self::get_paginated), but for envelope responses
    /// (`{ "total_count": N, "items": [...] }`) whose pages are objects: each
    /// response is decoded as `P`, converted into a list of items by
    /// `extract`, and the combined items are returned.
    pub async fn get_paginated_objects<P: DeserializeOwned, T>(
        &self,
        path: &str,
        query: &[(String, String)],
        max_items: Option<usize>,
        extract: impl Fn(P) -> Vec<T>,
    ) -> Result<Vec<T>, GitHubError> {
        self.get_paginated_objects_page::<P, T>(path, query, max_items, extract)
            .await
            .map(|(items, _)| items)
    }

    /// Like [`get_paginated_objects`](Self::get_paginated_objects), but also
    /// returns the `page=` number the server reported in its `Link` header
    /// for the next page (if any). This lets a caller ask for a specific
    /// page and learn how pagination would continue.
    pub async fn get_paginated_objects_page<P: DeserializeOwned, T>(
        &self,
        path: &str,
        query: &[(String, String)],
        max_items: Option<usize>,
        extract: impl Fn(P) -> Vec<T>,
    ) -> Result<(Vec<T>, Option<u32>), GitHubError> {
        let mut out: Vec<T> = Vec::new();
        let mut page_query = query.to_vec();
        if !page_query.iter().any(|(k, _)| k == "page") {
            page_query.push(("page".into(), "1".into()));
        }
        if !page_query.iter().any(|(k, _)| k == "per_page") {
            page_query.push(("per_page".into(), MAX_PER_PAGE.to_string()));
        }
        let mut next_page: Option<u32> = Some(
            page_query
                .iter()
                .find(|(k, _)| k == "page")
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(1),
        );
        const MAX_PAGES: u32 = 1000;
        let mut pages = 0u32;
        while let Some(page) = next_page {
            if pages >= MAX_PAGES {
                break;
            }
            pages += 1;
            for (k, v) in page_query.iter_mut() {
                if k == "page" {
                    *v = page.to_string();
                }
            }
            let resp = self.send(Method::GET, path, &page_query, None).await?;
            let next_url = resp
                .headers()
                .get(LINK)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_next_link)
                .filter(|url| self.is_trusted_url(url));
            let body: P = decode_page_envelope(resp).await?;
            let items = extract(body);
            let empty = items.is_empty();
            out.extend(items);
            next_page = match next_url {
                Some(url) => {
                    extract_page_param(&url).or_else(|| if empty { None } else { Some(page + 1) })
                }
                None => None,
            };
            if let Some(max) = max_items {
                if out.len() >= max {
                    out.truncate(max);
                    break;
                }
            }
        }
        Ok((out, next_page))
    }

    async fn get_paginated_with<F, Fut, T>(
        &self,
        path: &str,
        query: &[(String, String)],
        max_items: Option<usize>,
        decode_page: F,
    ) -> Result<Vec<T>, GitHubError>
    where
        F: Fn(reqwest::Response) -> Fut,
        Fut: std::future::Future<Output = Result<Vec<T>, GitHubError>>,
    {
        let mut out: Vec<T> = Vec::new();
        let mut page_query = query.to_vec();
        if !page_query.iter().any(|(k, _)| k == "page") {
            page_query.push(("page".into(), "1".into()));
        }
        if !page_query.iter().any(|(k, _)| k == "per_page") {
            page_query.push(("per_page".into(), MAX_PER_PAGE.to_string()));
        }
        let mut next_page: Option<u32> = Some(
            page_query
                .iter()
                .find(|(k, _)| k == "page")
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(1),
        );
        // Guard against a misbehaving server that never ends pagination.
        const MAX_PAGES: u32 = 1000;
        let mut pages = 0u32;
        while let Some(page) = next_page {
            if pages >= MAX_PAGES {
                break;
            }
            pages += 1;
            for (k, v) in page_query.iter_mut() {
                if k == "page" {
                    *v = page.to_string();
                }
            }
            let resp = self.send(Method::GET, path, &page_query, None).await?;
            let next_url = resp
                .headers()
                .get(LINK)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_next_link)
                .filter(|url| self.is_trusted_url(url));
            let items = decode_page(resp).await?;
            let empty = items.is_empty();
            out.extend(items);
            if let Some(max) = max_items {
                if out.len() >= max {
                    out.truncate(max);
                    break;
                }
            }
            next_page = match next_url {
                Some(url) => {
                    extract_page_param(&url).or_else(|| if empty { None } else { Some(page + 1) })
                }
                None => None,
            };
        }
        Ok(out)
    }
}

/// Decode one page of an envelope endpoint (`{ "total_count": N, ... }`).
async fn decode_page_envelope<T: DeserializeOwned>(
    resp: reqwest::Response,
) -> Result<T, GitHubError> {
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| GitHubError::Network(e.to_string()))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| GitHubError::Decode(format!("invalid JSON from GitHub API: {e}")))
}

async fn decode_json<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T, GitHubError> {
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| GitHubError::Network(e.to_string()))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| GitHubError::Decode(format!("invalid JSON from GitHub API: {e}")))
}

/// Extract `message` from a GitHub error payload (`{"message": "..."}`).
pub fn parse_error_message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let msg = v.get("message")?.as_str()?.trim();
    if msg.is_empty() {
        return None;
    }
    let mut out = msg.to_string();
    if let Some(errors) = v.get("errors").and_then(|e| e.as_array()) {
        let details: Vec<String> = errors
            .iter()
            .filter_map(|e| {
                e.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| e.get("message").and_then(|m| m.as_str()).map(String::from))
            })
            .collect();
        if !details.is_empty() {
            out.push_str(": ");
            out.push_str(&details.join("; "));
        }
    }
    Some(out)
}

/// Headers/body text used to classify a `403` response as a rate limit.
fn is_rate_limited_response(status: u16, headers: &HeaderMap, message: Option<&str>) -> bool {
    if status == 429 {
        return true;
    }
    if status != 403 {
        return false;
    }
    let remaining = headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let has_retry_after = headers.contains_key("retry-after");
    let text_says_rate_limit = message.map(str::to_ascii_lowercase).is_some_and(|m| {
        m.contains("api rate limit exceeded")
            || m.contains("secondary rate limit")
            || m.contains("abuse detection")
    });
    remaining == Some(0) || has_retry_after || text_says_rate_limit
}

/// Detect a rate-limit response from status + headers only (no body text).
///
/// For `403`, `X-RateLimit-Reset` alone is *not* enough: GitHub sends
/// `X-RateLimit-*` headers on every response, including plain permission
/// errors. A `403` is a rate limit only when `X-RateLimit-Remaining` is `0`
/// or a `Retry-After` header is present. Use [`rate_limit_from_response`] to
/// also take the API error message into account.
pub fn rate_limit_from_headers(status: u16, headers: &HeaderMap) -> Option<RateLimit> {
    rate_limit_from_response(status, headers, "")
}

/// Detect a rate-limit response from status, headers and the API error
/// message (`message` field of the JSON body, if any).
pub fn rate_limit_from_response(
    status: u16,
    headers: &HeaderMap,
    message: &str,
) -> Option<RateLimit> {
    let remaining = headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let retry_after = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let reset_epoch = headers
        .get("x-ratelimit-reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let reset_retry = reset_epoch.map(|epoch| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        epoch.saturating_sub(now)
    });
    if !is_rate_limited_response(status, headers, Some(message)) {
        return None;
    }
    Some(RateLimit {
        status,
        retry_after_seconds: retry_after.or(reset_retry),
        remaining,
    })
}

/// How long the server asked us to wait before retrying, if it said so.
/// Only meaningful for responses that are retryable at all.
fn retry_wait_hint(
    status: u16,
    headers: &HeaderMap,
    message: &str,
    rate: Option<&RateLimit>,
) -> Option<Duration> {
    if let Some(rate) = rate {
        if let Some(secs) = rate.retry_after_seconds {
            return Some(Duration::from_secs(secs));
        }
    }
    // Secondary rate limits are sometimes sent as 403 with `Retry-After`
    // even when `rate_limit_from_response` did not classify them.
    if status == 403 || status == 429 {
        if let Some(secs) = headers
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
        {
            return Some(Duration::from_secs(secs));
        }
        let _ = message;
    }
    None
}

/// Exponential backoff for the `attempt`-th retry (1-based), with a small
/// deterministic jitter derived from the current time so parallel clients do
/// not retry in lockstep.
fn retry_backoff(attempt: u32) -> Duration {
    let exp = RETRY_BASE_DELAY_MS.saturating_mul(1u64 << attempt.min(6).saturating_sub(1));
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_millis() as u64 % 250)
        .unwrap_or(0);
    Duration::from_millis(exp.min(RETRY_MAX_WAIT.as_millis() as u64) + jitter)
}

/// Parse the `rel="next"` URL out of a `Link` header value. Malformed parts
/// are skipped; a header with no valid `rel="next"` yields `None`.
pub fn parse_next_link(header: &str) -> Option<String> {
    for part in header.split(',') {
        let part = part.trim();
        let Some((url_part, params)) = part.split_once(';') else {
            continue;
        };
        let url_part = url_part.trim();
        if !(url_part.starts_with('<') && url_part.ends_with('>')) {
            continue;
        }
        let url = url_part[1..url_part.len() - 1].trim();
        // Only absolute http(s) URLs are followed; anything else (relative,
        // garbage, javascript:) is treated as a malformed link.
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        let is_next = params
            .split(';')
            .any(|p| p.trim().replace(' ', "") == "rel=\"next\"");
        if is_next {
            return Some(url.to_string());
        }
    }
    None
}

/// Extract the `page` query parameter from a URL.
pub fn extract_page_param(url: &str) -> Option<u32> {
    let (_, query) = url.split_once('?')?;
    for pair in query.split('&') {
        if let Some(rest) = pair.strip_prefix("page=") {
            return rest.parse::<u32>().ok();
        }
    }
    None
}

impl From<StatusCode> for GitHubError {
    fn from(status: StatusCode) -> Self {
        GitHubError::from_status(status.as_u16(), status.to_string(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_next_link_finds_next_only() {
        let h = "<https://api.github.com/items?page=2>; rel=\"next\", <https://api.github.com/items?page=5>; rel=\"last\"";
        assert_eq!(
            parse_next_link(h).as_deref(),
            Some("https://api.github.com/items?page=2")
        );
        let h = "<https://api.github.com/items?page=5>; rel=\"last\"";
        assert_eq!(parse_next_link(h), None);
    }

    #[test]
    fn extract_page_param_works() {
        assert_eq!(
            extract_page_param("https://x/y?page=3&per_page=100"),
            Some(3)
        );
        assert_eq!(extract_page_param("https://x/y"), None);
    }

    #[test]
    fn error_message_parsed_from_json() {
        assert_eq!(
            parse_error_message(r#"{"message":"Bad credentials"}"#),
            Some("Bad credentials".into())
        );
        assert_eq!(parse_error_message("not json"), None);
        assert_eq!(
            parse_error_message(
                r#"{"message":"Validation Failed","errors":[{"message":"is invalid"}]}"#
            )
            .as_deref(),
            Some("Validation Failed: is invalid")
        );
    }

    #[test]
    fn rate_limit_detected_from_403_headers() {
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        h.insert("x-ratelimit-reset", HeaderValue::from_static("9999999999"));
        let rl = rate_limit_from_headers(403, &h).expect("rate limit");
        assert_eq!(rl.status, 403);
        assert!(rl.retry_after_seconds.is_some());
    }

    #[test]
    fn rate_limit_detected_from_429() {
        let mut h = HeaderMap::new();
        h.insert("retry-after", HeaderValue::from_static("30"));
        let rl = rate_limit_from_headers(429, &h).expect("rate limit");
        assert_eq!(rl.retry_after_seconds, Some(30));
    }

    #[test]
    fn plain_403_is_not_rate_limit() {
        let h = HeaderMap::new();
        assert!(rate_limit_from_headers(403, &h).is_none());
    }

    #[test]
    fn forbidden_403_with_reset_header_is_not_rate_limit() {
        // GitHub sends X-RateLimit-* on every response, including permission
        // errors: a non-zero remaining + reset header must stay Unauthorized.
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("4999"));
        h.insert("x-ratelimit-reset", HeaderValue::from_static("9999999999"));
        assert!(rate_limit_from_headers(403, &h).is_none());
        let err =
            GitHubError::from_status(403, "Resource not accessible by integration".into(), None);
        assert!(matches!(err, GitHubError::Unauthorized { status: 403, .. }));

        // Even with remaining=0, without the API saying it is a rate limit
        // and without Retry-After... remaining=0 IS a rate-limit signal.
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        assert!(rate_limit_from_headers(403, &h).is_some());
    }

    #[test]
    fn forbidden_403_rate_limit_requires_retry_after_or_message() {
        let mut h = HeaderMap::new();
        h.insert("x-ratelimit-remaining", HeaderValue::from_static("10"));
        // Message says rate limit -> rate limit even with remaining > 0.
        let rl = rate_limit_from_response(403, &h, "API rate limit exceeded for user").unwrap();
        assert_eq!(rl.status, 403);
        let rl =
            rate_limit_from_response(403, &h, "You have exceeded a secondary rate limit").unwrap();
        assert_eq!(rl.status, 403);
        // Plain forbidden message -> not a rate limit.
        assert!(rate_limit_from_response(403, &h, "Forbidden").is_none());
        // Retry-After header -> rate limit.
        h.insert("retry-after", HeaderValue::from_static("12"));
        let rl = rate_limit_from_response(403, &h, "Forbidden").unwrap();
        assert_eq!(rl.retry_after_seconds, Some(12));
    }

    #[test]
    fn malformed_link_header_has_no_next() {
        assert_eq!(parse_next_link("garbage"), None);
        assert_eq!(parse_next_link("<>; rel=\"next\""), None);
        assert_eq!(parse_next_link("<not-a-url>; rel=\"next\""), None);
        assert_eq!(
            parse_next_link("bad, <https://api.github.com/x?page=3>; rel=\"next\""),
            Some("https://api.github.com/x?page=3".into())
        );
    }

    #[test]
    fn retry_backoff_is_bounded() {
        for attempt in 1..10 {
            let d = retry_backoff(attempt);
            assert!(d <= RETRY_MAX_WAIT + Duration::from_millis(250), "{d:?}");
        }
    }

    #[test]
    fn is_trusted_url_allows_api_host_and_uploads_host_only() {
        let client = GitHubClient::build(
            "https://api.github.com",
            Some(Zeroizing::new("t".into())),
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(client.is_trusted_url("https://api.github.com/repos/a/b"));
        assert!(
            client.is_trusted_url("https://uploads.github.com/repos/a/b/releases/1/assets?name=x")
        );
        // Different host, wrong scheme, look-alike host or non-URL are refused.
        assert!(!client.is_trusted_url("https://evil.example/repos/a/b"));
        assert!(!client.is_trusted_url("http://api.github.com/repos/a/b"));
        assert!(!client.is_trusted_url("https://uploads.github.com.evil.example/x"));
        assert!(!client.is_trusted_url("not a url"));

        // SEC-03: the port is part of the origin — another service on the
        // same host (e.g. a mock or proxy on a different port) is untrusted.
        let local = GitHubClient::build(
            "http://127.0.0.1:18089",
            Some(Zeroizing::new("t".into())),
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(local.is_trusted_url("http://127.0.0.1:18089/repos/a/b"));
        assert!(!local.is_trusted_url("http://127.0.0.1:18090/repos/a/b"));
        assert!(!local.is_trusted_url("https://127.0.0.1:18089/repos/a/b"));
    }

    #[test]
    fn retry_wait_hint_respects_retry_after_and_rate_limit() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "5".parse().unwrap());
        assert_eq!(
            retry_wait_hint(429, &headers, "", None),
            Some(Duration::from_secs(5))
        );
        let rate = RateLimit {
            status: 403,
            retry_after_seconds: Some(12),
            remaining: Some(0),
        };
        assert_eq!(
            retry_wait_hint(403, &HeaderMap::new(), "", Some(&rate)),
            Some(Duration::from_secs(12))
        );
        // A plain 403 without rate-limit evidence has no retry hint.
        assert_eq!(
            retry_wait_hint(403, &HeaderMap::new(), "Forbidden", None),
            None
        );
    }
}
