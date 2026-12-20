//! Operator permission endpoints (Phase 4).
//!
//! - `GET    /api/v1/permissions/requests?status=pending&session_id=&limit=`
//! - `POST   /api/v1/permissions/{id}/approve` body `{ "mode": "allow_once" }`
//! - `POST   /api/v1/permissions/{id}/deny` body `{ "reason": "…" }`
//! - `GET    /api/v1/permissions/grants`
//! - `DELETE /api/v1/permissions/grants/{id}`
//!
//! Requests are created by the run loop ([`routerai::ide::PermissionManager`]);
//! these handlers let the operator inspect the inbox, approve (once, for the
//! session, for the project or always) or deny, and review/revoke persisted
//! grants.

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::Json;
use routerai::ide::PermissionManager;
use routerai::SessionId;
use routerai_security::{
    ApprovalMode, PermissionGrant, PermissionRequest, PermissionRequestStatus,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::ide::error::ApiError;
use crate::ide::routes::IdeState;

/// Default number of requests returned by the inbox endpoint.
const DEFAULT_REQUEST_LIMIT: usize = 100;
/// Upper bound for the inbox `limit` query parameter.
const MAX_REQUEST_LIMIT: usize = 500;

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RequestsQuery {
    /// Optional status filter (`pending`, `approved`, `denied`, `cancelled`, `expired`).
    pub(crate) status: Option<String>,
    /// Optional session id filter.
    pub(crate) session_id: Option<String>,
    /// Maximum number of requests (default 100, clamped to 500).
    pub(crate) limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct ApproveBody {
    mode: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct DenyBody {
    reason: Option<String>,
}

fn manager(state: &IdeState) -> &PermissionManager {
    state.runtime.permission_manager()
}

/// `GET /api/v1/permissions/requests`
pub(crate) async fn list_requests(
    State(state): State<IdeState>,
    Query(q): Query<RequestsQuery>,
) -> Result<Json<Value>, ApiError> {
    let status = match q.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            PermissionRequestStatus::parse(raw)
                .ok_or_else(|| ApiError::bad_request(format!("unknown request status '{raw}'")))?,
        ),
        None => None,
    };
    let session_id = q
        .session_id
        .map(|raw| raw.trim().to_string())
        .filter(|raw| !raw.is_empty())
        .map(SessionId::from_string);
    let limit = q
        .limit
        .unwrap_or(DEFAULT_REQUEST_LIMIT)
        .clamp(1, MAX_REQUEST_LIMIT);
    let requests = manager(&state)
        .list_requests(status, session_id.as_ref(), limit)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "requests": requests })))
}

/// `POST /api/v1/permissions/{id}/approve`
///
/// An empty body is accepted and defaults to `allow_once`.
pub(crate) async fn approve_request(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let parsed: ApproveBody = parse_optional_body(&body)?;
    let mode = match parsed
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => ApprovalMode::parse(raw)
            .ok_or_else(|| ApiError::bad_request(format!("unknown approval mode '{raw}'")))?,
        None => ApprovalMode::AllowOnce,
    };
    if matches!(mode, ApprovalMode::Ask) {
        return Err(ApiError::bad_request(
            "approval mode must be allow_once, allow_session, allow_project or always",
        ));
    }
    let (request, grant) = manager(&state)
        .approve(&id, mode)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({
        "request": request_json(&request),
        "grant": grant.as_ref().map(grant_json),
    })))
}

/// `POST /api/v1/permissions/{id}/deny`
///
/// An empty body is accepted (no reason).
pub(crate) async fn deny_request(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let parsed: DenyBody = parse_optional_body(&body)?;
    let reason = parsed
        .reason
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty());
    let request = manager(&state)
        .deny(&id, reason)
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({ "request": request_json(&request) })))
}

/// `GET /api/v1/permissions/grants`
pub(crate) async fn list_grants(State(state): State<IdeState>) -> Result<Json<Value>, ApiError> {
    let grants = manager(&state)
        .list_grants()
        .await
        .map_err(ApiError::from)?;
    let grants: Vec<Value> = grants.iter().map(grant_json).collect();
    Ok(Json(json!({ "grants": grants })))
}

/// `DELETE /api/v1/permissions/grants/{id}`
pub(crate) async fn delete_grant(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = manager(&state)
        .delete_grant(&id)
        .await
        .map_err(ApiError::from)?;
    if !deleted {
        return Err(ApiError::not_found(format!("permission grant {id}")));
    }
    Ok(Json(json!({ "deleted": true })))
}

/// Parse an optional JSON body: empty (or whitespace) yields `Default`, any
/// other content must be valid JSON for `T` or the request fails with the
/// unified 400/422 envelope.
fn parse_optional_body<T: serde::de::DeserializeOwned + Default>(
    body: &Bytes,
) -> Result<T, ApiError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| ApiError::bad_request("request body is not valid UTF-8"))?
        .trim();
    if text.is_empty() {
        return Ok(T::default());
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|err| ApiError::bad_request(format!("invalid JSON body: {err}")))?;
    if value.is_null() {
        return Ok(T::default());
    }
    if !value.is_object() {
        return Err(ApiError::bad_request("request body must be a JSON object"));
    }
    serde_json::from_value(value)
        .map_err(|err| ApiError::bad_request(format!("invalid request body: {err}")))
}

fn request_json(request: &PermissionRequest) -> Value {
    let mut value = json!(request);
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "created_at".to_string(),
            Value::String(
                request
                    .created_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        );
        object.insert(
            "expires_at".to_string(),
            Value::String(
                request
                    .expires_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        );
        if let Some(resolved_at) = request.resolved_at {
            object.insert(
                "resolved_at".to_string(),
                Value::String(resolved_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            );
        }
    }
    value
}

fn grant_json(grant: &PermissionGrant) -> Value {
    let mut value = json!(grant);
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "created_at".to_string(),
            Value::String(
                grant
                    .created_at
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            ),
        );
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_body_defaults_and_rejects_garbage() {
        let empty = Bytes::from_static(b"   ");
        let parsed: ApproveBody = parse_optional_body(&empty).expect("empty body");
        assert!(parsed.mode.is_none());

        let null = Bytes::from_static(b"null");
        let parsed: DenyBody = parse_optional_body(&null).expect("null body");
        assert!(parsed.reason.is_none());

        let ok = Bytes::from_static(br#"{"mode":"allow_session"}"#);
        let parsed: ApproveBody = parse_optional_body(&ok).expect("mode body");
        assert_eq!(parsed.mode.as_deref(), Some("allow_session"));

        let bad = Bytes::from_static(b"{not json");
        assert!(parse_optional_body::<ApproveBody>(&bad).is_err());

        let array = Bytes::from_static(b"[1,2]");
        assert!(parse_optional_body::<ApproveBody>(&array).is_err());
    }

    #[test]
    fn request_json_uses_rfc3339_millis() {
        use chrono::{TimeZone, Utc};
        use routerai_security::{Permission, PermissionResource, PermissionRisk};
        let ts = Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
        let request = PermissionRequest {
            id: "perm_1".into(),
            session_id: "ses_1".into(),
            run_id: "run_1".into(),
            project_id: None,
            tool_call_id: "call_1".into(),
            tool_id: "fs.write".into(),
            permission: Permission::FsWrite,
            resource: PermissionResource::for_path("/tmp/x"),
            arguments_summary: "{}".into(),
            risk: PermissionRisk::Medium,
            status: PermissionRequestStatus::Pending,
            created_at: ts,
            expires_at: ts,
            reason: None,
            mode: None,
            resolved_at: None,
        };
        let value = request_json(&request);
        assert_eq!(value["created_at"], "2026-01-02T03:04:05.000Z");
        assert_eq!(value["status"], "pending");
        assert!(value.get("resolved_at").is_none());
    }
}
