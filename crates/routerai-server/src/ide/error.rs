//! Unified JSON error envelope + middleware for IDE routes.
//!
//! Every non-2xx response produced under `/api/v1/*` by the IDE layer uses
//! [`ErrorResponse`] (`{ "error": ErrorEnvelope }`). Legacy RouterAi console
//! handlers serialize the same envelope through [`error_envelope_middleware`].

use axum::extract::{FromRequest, Request};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use routerai::UnifiedError;
use routerai_errors::{ErrorCode, ErrorEnvelope, ErrorResponse};

/// JSON error envelope wrapper with HTTP status mapping.
#[derive(Debug)]
pub struct ApiError {
    pub error: UnifiedError,
    pub status: StatusCode,
}

impl ApiError {
    /// Wrap an error with an explicit status.
    pub fn with_status(error: UnifiedError, status: StatusCode) -> Self {
        Self { error, status }
    }

    /// 404.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::with_status(UnifiedError::not_found(message), StatusCode::NOT_FOUND)
    }

    /// 400.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::with_status(UnifiedError::invalid(message), StatusCode::BAD_REQUEST)
    }

    /// 401.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::with_status(UnifiedError::forbidden(message), StatusCode::UNAUTHORIZED)
    }

    /// 403.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::with_status(UnifiedError::forbidden(message), StatusCode::FORBIDDEN)
    }

    /// 409.
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::with_status(UnifiedError::conflict(message), StatusCode::CONFLICT)
    }

    /// 429 with a retry policy.
    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self::with_status(
            UnifiedError::rate_limited(message),
            StatusCode::TOO_MANY_REQUESTS,
        )
    }

    /// 503 with a retry policy (draining, dependency unavailable).
    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self::with_status(
            UnifiedError::service_unavailable(message),
            StatusCode::SERVICE_UNAVAILABLE,
        )
    }

    /// 500.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::with_status(
            UnifiedError::internal(message),
            StatusCode::INTERNAL_SERVER_ERROR,
        )
    }

    /// Convert a RouterAi error using the shared code → status mapping.
    pub fn from_unified(error: UnifiedError) -> Self {
        let status = status_for_code(error.code);
        Self { error, status }
    }
}

/// Map an [`ErrorCode`] to an HTTP status (shared by IDE and console routes).
pub fn status_for_code(code: ErrorCode) -> StatusCode {
    use ErrorCode::*;
    match code {
        NotFound | FsNotFound | ToolNotFound | PluginNotFound | SkillNotFound => {
            StatusCode::NOT_FOUND
        }
        AccessDenied
        | FsPermissionDenied
        | ToolPermissionDenied
        | PluginPermissionDenied
        | SkillPermissionDenied
        | SecurityViolation => StatusCode::FORBIDDEN,
        ConfigurationInvalid
        | PluginInvalidManifest
        | SkillInvalidManifest
        | ToolInvalidInput
        | ToolOutputInvalid => StatusCode::BAD_REQUEST,
        BudgetExceeded => StatusCode::PAYMENT_REQUIRED,
        ProviderRateLimited => StatusCode::TOO_MANY_REQUESTS,
        Conflict | RuntimeCancelled | GitConflict => StatusCode::CONFLICT,
        RuntimeTimeout | NetworkTimeout | CommandTimeout => StatusCode::GATEWAY_TIMEOUT,
        ProviderUnavailable | StorageUnavailable | NetworkUnavailable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        StorageCorrupted => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

impl From<UnifiedError> for ApiError {
    fn from(error: UnifiedError) -> Self {
        Self::from_unified(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let envelope = ErrorEnvelope::from(&self.error);
        let body = ErrorResponse::from(envelope);
        (self.status, Json(body)).into_response()
    }
}

/// JSON extractor whose rejections use the unified envelope instead of axum's
/// plain-text default.
pub struct ApiJson<T>(pub T);

impl<S, T> FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned,
{
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(value)) => Ok(ApiJson(value)),
            Err(rejection) => Err(ApiError::with_status(
                UnifiedError::invalid(format!("invalid JSON body: {}", rejection.body_text())),
                rejection.status(),
            )),
        }
    }
}

/// Turn any non-JSON error response into the unified JSON envelope: 404 / 405 /
/// 400 produced by the router itself (unknown path, wrong method, malformed
/// query string), body-limit 413s, and legacy console handlers that still
/// return plain-text bodies. Responses that already carry a JSON
/// `Content-Type` (handlers, [`ApiError`]) pass through untouched.
pub async fn error_envelope_middleware(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let response = next.run(req).await;
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if is_json {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let text = axum::body::to_bytes(body, 64 * 1024)
        .await
        .ok()
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .unwrap_or_default();
    let message = if text.is_empty() {
        format!("{} {} failed", method, path)
    } else {
        text
    };
    let error = match status {
        StatusCode::NOT_FOUND => UnifiedError::not_found(message),
        StatusCode::METHOD_NOT_ALLOWED => UnifiedError::new(
            ErrorCode::ConfigurationInvalid,
            routerai_errors::ErrorCategory::Configuration,
            routerai_errors::ErrorSeverity::Warning,
            message,
        ),
        StatusCode::BAD_REQUEST => UnifiedError::invalid(message),
        StatusCode::UNAUTHORIZED => UnifiedError::new(
            ErrorCode::AccessDenied,
            routerai_errors::ErrorCategory::Security,
            routerai_errors::ErrorSeverity::Warning,
            message,
        ),
        StatusCode::FORBIDDEN => UnifiedError::forbidden(message),
        StatusCode::CONFLICT => UnifiedError::conflict(message),
        StatusCode::PAYLOAD_TOO_LARGE => UnifiedError::invalid(message),
        StatusCode::TOO_MANY_REQUESTS => UnifiedError::rate_limited(message),
        StatusCode::SERVICE_UNAVAILABLE => UnifiedError::service_unavailable(message),
        _ if status.is_server_error() => UnifiedError::internal(message),
        _ => UnifiedError::new(
            ErrorCode::ConfigurationInvalid,
            routerai_errors::ErrorCategory::Runtime,
            routerai_errors::ErrorSeverity::Warning,
            message,
        ),
    };
    let body = ErrorResponse::from(ErrorEnvelope::from(&error));
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| {
        br#"{"error":{"code":"INTERNAL_ERROR","message":"serialization failed"}}"#.to_vec()
    });
    Response::from_parts(parts, axum::body::Body::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping_covers_new_codes() {
        assert_eq!(status_for_code(ErrorCode::Conflict), StatusCode::CONFLICT);
        assert_eq!(
            status_for_code(ErrorCode::GitNotRepository),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(status_for_code(ErrorCode::NotFound), StatusCode::NOT_FOUND);
        assert_eq!(
            status_for_code(ErrorCode::AccessDenied),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status_for_code(ErrorCode::ConfigurationInvalid),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn api_error_serializes_envelope_shape() {
        let err = ApiError::not_found("session ses_x not found");
        assert_eq!(err.status, StatusCode::NOT_FOUND);
        let envelope = ErrorEnvelope::from(&err.error);
        let value = serde_json::to_value(ErrorResponse::from(envelope)).unwrap();
        let obj = value.get("error").expect("error key");
        assert_eq!(obj["code"], "NOT_FOUND");
        assert_eq!(obj["message"], "session ses_x not found");
        assert!(obj.get("id").is_some());
        assert!(obj.get("timestamp").is_some());
    }
}
