//! Optional local bearer-token authentication for `/api/v1/*`.
//!
//! The local client runs without token login: `main.rs` builds
//! `AuthState::new(None)` and `auth_middleware` is a pass-through. The token
//! machinery below is kept for tests and embedders that explicitly enable auth:
//! a random 256-bit token can be written to `<data dir>/auth.token` (0600 on
//! Unix) and every request under `/api/v1/` must then present
//! `Authorization: Bearer <token>` (or the `routerai_session` cookie).
//! Comparison is constant-time to avoid timing leaks.

use std::path::Path;
use std::sync::{Arc, RwLock};

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use routerai_errors::UnifiedError;

use crate::ide::error::ApiError;

/// Length of the generated token (32 random bytes, hex encoded).
const TOKEN_BYTES: usize = 32;

/// Name of the HttpOnly session cookie set after a successful bearer login.
pub const SESSION_COOKIE: &str = "routerai_session";

/// Load the bearer token from `path`, creating it (0600) when missing or empty.
#[allow(dead_code)]
pub async fn load_or_create_token(path: &Path) -> Result<String, String> {
    if let Ok(existing) = tokio::fs::read_to_string(path).await {
        let token = first_line(&existing);
        if token.len() >= 32 {
            ensure_owner_only(path).await;
            return Ok(token);
        }
    }
    let token = generate_token()?;
    write_token_file(path, &token)
        .await
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(token)
}

/// Generate a fresh 256-bit token (32 random bytes, lowercase hex).
///
/// Uses the OS CSPRNG through the `getrandom` crate on every supported
/// platform (Unix, macOS, Windows).
pub fn generate_token() -> Result<String, String> {
    let mut raw = [0u8; TOKEN_BYTES];
    getrandom::getrandom(&mut raw)
        .map_err(|e| format!("cannot read random bytes from the OS: {e}"))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// Persist `token` to `path` with owner-only permissions.
///
/// Writes a sibling temporary file, syncs it and renames it over `path`. On
/// Unix the file is created with mode 0600 before any bytes are written and
/// the final path is re-chmod'ed, so the token is never world-readable. An
/// existing file is replaced atomically (token rotation).
pub async fn write_token_file(path: &Path, token: &str) -> Result<(), String> {
    let contents = format!("{token}\n");
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("cannot create data dir {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("token.{}.tmp", uuid::Uuid::new_v4()));
    write_owner_only(&tmp, contents.as_bytes())
        .await
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    if let Err(err) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("cannot replace {}: {err}", path.display()));
    }
    ensure_owner_only(path).await;
    Ok(())
}

/// First non-empty line of the token file.
#[allow(dead_code)]
pub fn first_line(contents: &str) -> String {
    contents
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

async fn write_owner_only(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        let mut perms = file.metadata()?.permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o600);
        std::fs::set_permissions(path, perms)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        tokio::fs::write(path, bytes).await
    }
}

async fn ensure_owner_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mode = meta.permissions().mode() & 0o777;
            if mode != 0o600 {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Constant-time byte comparison (length is not secret; contents are).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Shared, rotatable bearer-token state.
///
/// `None` means authentication is disabled (the default local-client mode).
/// Clones share the same lock, so rotating the token through
/// `POST /api/v1/auth/rotate` takes effect for every in-flight middleware
/// instance at once.
#[derive(Clone, Default)]
pub struct AuthState {
    token: Arc<RwLock<Option<String>>>,
}

impl AuthState {
    /// Create state from an optional token (`None` = disabled).
    pub fn new(token: Option<String>) -> Self {
        Self {
            token: Arc::new(RwLock::new(token)),
        }
    }

    /// Current token, if authentication is enabled.
    pub fn current_token(&self) -> Option<String> {
        self.token
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Whether authentication is enabled.
    pub fn is_enabled(&self) -> bool {
        self.token
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    /// Replace the accepted token (rotation). Returns the previous token.
    pub fn replace_token(&self, token: Option<String>) -> Option<String> {
        let mut guard = self
            .token
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::replace(&mut *guard, token)
    }
}

impl std::fmt::Debug for AuthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the token value.
        f.debug_struct("AuthState")
            .field("enabled", &self.is_enabled())
            .finish()
    }
}

fn presented_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        Some(token.trim())
    } else {
        None
    }
}

/// Value of the session cookie (`routerai_session=…`) when present.
pub fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value)
}

/// Whether `path` is public (no bearer token required).
///
/// `POST /api/v1/auth/login` must be reachable without a token — it exchanges
/// the bearer token for the HttpOnly session cookie and validates it itself.
/// `POST /api/v1/auth/logout` only clears that cookie.
pub fn is_public_path(path: &str) -> bool {
    path == "/health"
        || path == "/api/v1/auth/login"
        || path == "/api/v1/auth/logout"
        || path.starts_with("/assets/")
        || path == "/favicon.ico"
        || path == "/index.html"
}

/// Enforce bearer authentication for protected paths.
///
/// A request is accepted when it carries `Authorization: Bearer <token>` or,
/// for same-origin Console/XHR calls, the `routerai_session` cookie issued by
/// the login endpoint with the same constant-time comparison.
pub async fn auth_middleware(State(auth): State<AuthState>, req: Request, next: Next) -> Response {
    let expected = auth.current_token();
    let Some(expected) = expected.as_deref() else {
        return next.run(req).await;
    };
    let path = req.uri().path();
    if is_public_path(path) {
        return next.run(req).await;
    }
    let bearer = presented_token(req.headers());
    let cookie = session_cookie(req.headers());
    let authorized = bearer
        .map(|t| constant_time_eq(t.as_bytes(), expected.as_bytes()))
        .unwrap_or(false)
        || cookie
            .map(|c| constant_time_eq(c.as_bytes(), expected.as_bytes()))
            .unwrap_or(false);
    if authorized {
        return next.run(req).await;
    }
    let message = if bearer.is_some() || cookie.is_some() {
        "invalid bearer token"
    } else {
        "missing bearer token"
    };
    let mut response =
        ApiError::with_status(UnifiedError::forbidden(message), StatusCode::UNAUTHORIZED)
            .into_response();
    if bearer.is_none() && cookie.is_none() {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            header::HeaderValue::from_static("Bearer realm=\"routerai\""),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_compare() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeX"));
        assert!(!constant_time_eq(b"short", b"longer"));
    }

    #[test]
    fn public_paths() {
        assert!(is_public_path("/health"));
        assert!(is_public_path("/api/v1/auth/login"));
        assert!(is_public_path("/api/v1/auth/logout"));
        assert!(is_public_path("/assets/index-abc.js"));
        assert!(!is_public_path("/api/v1/projects"));
        assert!(!is_public_path("/api/v1/health"));
        assert!(!is_public_path("/"));
    }

    #[tokio::test]
    async fn token_file_is_created_owner_only_and_reused() {
        let dir = std::env::temp_dir().join(format!("routerai-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join("auth.token");
        let first = load_or_create_token(&path).await.unwrap();
        assert_eq!(first.len(), TOKEN_BYTES * 2);
        let second = load_or_create_token(&path).await.unwrap();
        assert_eq!(first, second, "existing token is reused");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generated_tokens_are_hex_and_unique() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), TOKEN_BYTES * 2);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn write_token_file_replaces_atomically_and_keeps_owner_only_mode() {
        let dir = std::env::temp_dir().join(format!("routerai-auth-{}", uuid::Uuid::new_v4()));
        let path = dir.join("auth.token");
        let first = load_or_create_token(&path).await.unwrap();
        assert_eq!(
            first_line(&tokio::fs::read_to_string(&path).await.unwrap()),
            first
        );
        let second = generate_token().unwrap();
        write_token_file(&path, &second).await.unwrap();
        assert_eq!(
            first_line(&tokio::fs::read_to_string(&path).await.unwrap()),
            second
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn auth_state_rotation_replaces_token_for_all_clones() {
        let state = AuthState::new(Some("old-token".into()));
        let clone = state.clone();
        assert_eq!(state.current_token().as_deref(), Some("old-token"));
        let previous = clone.replace_token(Some("new-token".to_string()));
        assert_eq!(previous.as_deref(), Some("old-token"));
        assert_eq!(state.current_token().as_deref(), Some("new-token"));
        assert!(state.is_enabled());
        assert!(!format!("{state:?}").contains("new-token"));
    }
}
