//! Model catalog endpoints (Phase 2): `GET /api/v1/models` and
//! `POST /api/v1/models/refresh`.
//!
//! The catalog is a read-only projection over `universal-ai` (provider catalog,
//! configured provider summaries, model registry and pricing registry) merged
//! with the active local price sheet. No model metadata is duplicated here.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use routerai::{ErrorCategory, ErrorSeverity, UnifiedError};
use routerai_errors::ErrorCode;
use serde_json::{json, Value};
use universal_ai::{
    provider_catalog, AiError, ErrorKind, ModelCapabilities, ModelId, ModelInfo, ProviderId,
};

use crate::ide::error::ApiError;
use crate::ide::routes::IdeState;

/// Upper bound for one provider model discovery round-trip.
const REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

fn configured_provider_ids(state: &IdeState) -> BTreeSet<String> {
    state
        .runtime
        .ai()
        .map(|ai| {
            ai.provider_summaries()
                .into_iter()
                .map(|p| p.id.to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Build the model entries: union of the local price sheet and the
/// `universal-ai` model registry, de-duplicated by `(provider, model)` and
/// sorted deterministically.
fn model_entries(
    state: &IdeState,
    configured: &BTreeSet<String>,
    registry_models: &[ModelInfo],
) -> Vec<Value> {
    let ai = state.runtime.ai();
    let mut rows: BTreeMap<(String, String), (Option<ModelInfo>, bool)> = BTreeMap::new();

    for price in &state.prices.prices {
        rows.entry((price.provider.clone(), price.model.clone()))
            .or_insert((None, true));
    }
    for info in registry_models {
        let provider = info.provider.to_string();
        let model = info.id.to_string();
        let key = (provider, model);
        let ai_priced = match ai {
            Some(client) => client
                .pricing()
                .get_price_sync(&info.provider, &info.id)
                .is_some(),
            None => false,
        };
        rows.entry(key)
            .and_modify(|(slot, priced)| {
                *slot = Some(info.clone());
                *priced = *priced || ai_priced;
            })
            .or_insert((Some(info.clone()), ai_priced));
    }
    // Price-sheet-only rows may still have a price registered directly on the
    // registry (for example when the sheet was applied without being listed).
    if let Some(client) = ai {
        for ((provider, model), (_, priced)) in rows.iter_mut() {
            if !*priced
                && client
                    .pricing()
                    .get_price_sync(
                        &ProviderId::new(provider.clone()),
                        &ModelId::new(model.clone()),
                    )
                    .is_some()
            {
                *priced = true;
            }
        }
    }

    rows.into_iter()
        .map(|((provider, model), (info, priced))| {
            let (name, context_window, max_output_tokens, capabilities) = match info {
                Some(info) => {
                    let name = info.name.unwrap_or_else(|| model.clone());
                    let capabilities =
                        serde_json::to_value(&info.capabilities).unwrap_or_else(|_| json!({}));
                    (
                        name,
                        info.context_window,
                        info.max_output_tokens,
                        capabilities,
                    )
                }
                None => (
                    model.clone(),
                    None,
                    None,
                    serde_json::to_value(ModelCapabilities::default())
                        .unwrap_or_else(|_| json!({})),
                ),
            };
            let available = configured.contains(&provider);
            json!({
                "id": model,
                "provider": provider,
                "name": name,
                "context_window": context_window,
                "max_output_tokens": max_output_tokens,
                "capabilities": capabilities,
                "priced": priced,
                "available": available,
            })
        })
        .collect()
}

/// Provider catalog plus any extra configured providers not in the catalog.
fn provider_entries(configured: &BTreeSet<String>) -> Vec<Value> {
    let mut known: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    for descriptor in provider_catalog() {
        let is_configured = configured.contains(&descriptor.id);
        known.insert(descriptor.id.clone());
        out.push(json!({
            "id": descriptor.id,
            "name": descriptor.name,
            "configured": is_configured,
            "requires_base_url": descriptor.requires_base_url,
        }));
    }
    for id in configured {
        if known.contains(id) {
            continue;
        }
        out.push(json!({
            "id": id,
            "name": id,
            "configured": true,
            "requires_base_url": false,
        }));
    }
    out
}

/// Map a discovery failure to an explicit HTTP error: timeouts are `504`
/// `NETWORK_TIMEOUT`, everything else is `502` `PROVIDER_UNAVAILABLE`.
fn map_refresh_error(err: AiError) -> ApiError {
    match err.kind() {
        ErrorKind::Timeout => ApiError::with_status(
            UnifiedError::new(
                ErrorCode::NetworkTimeout,
                ErrorCategory::Network,
                ErrorSeverity::Error,
                format!("model discovery timed out: {err}"),
            ),
            StatusCode::GATEWAY_TIMEOUT,
        ),
        _ => ApiError::with_status(
            UnifiedError::model_failed(format!("model discovery failed: {err}")),
            StatusCode::BAD_GATEWAY,
        ),
    }
}

/// `GET /api/v1/models` — merged model catalog + provider list.
pub(crate) async fn list_models(State(state): State<IdeState>) -> Json<Value> {
    let configured = configured_provider_ids(&state);
    let registry_models = match state.runtime.ai() {
        Some(ai) => ai.models().list().await.unwrap_or_default(),
        None => Vec::new(),
    };
    Json(json!({
        "models": model_entries(&state, &configured, &registry_models),
        "providers": provider_entries(&configured),
    }))
}

/// `POST /api/v1/models/refresh` — provider model discovery (bounded timeout).
pub(crate) async fn refresh_models(State(state): State<IdeState>) -> Result<Json<Value>, ApiError> {
    let Some(ai) = state.runtime.ai() else {
        return Err(ApiError::with_status(
            UnifiedError::model_failed("no AI provider is configured"),
            StatusCode::SERVICE_UNAVAILABLE,
        ));
    };
    let configured = configured_provider_ids(&state);
    if configured.is_empty() {
        return Err(ApiError::with_status(
            UnifiedError::model_failed("no AI provider is configured"),
            StatusCode::SERVICE_UNAVAILABLE,
        ));
    }
    let outcome = match tokio::time::timeout(REFRESH_TIMEOUT, ai.discover_models_detailed()).await {
        Err(_elapsed) => {
            return Err(ApiError::with_status(
                UnifiedError::new(
                    ErrorCode::NetworkTimeout,
                    ErrorCategory::Network,
                    ErrorSeverity::Error,
                    "model discovery timed out",
                ),
                StatusCode::GATEWAY_TIMEOUT,
            ));
        }
        Ok(Err(err)) => return Err(map_refresh_error(err)),
        Ok(Ok(outcome)) => outcome,
    };
    // Per-provider failures are reported instead of silently swallowed: if no
    // provider succeeded and at least one failed, the refresh is a 502 with the
    // provider messages. Partial results stay 200 and carry `failed`/`skipped`.
    if outcome.all_failed() {
        let summary = outcome
            .failure_summary()
            .unwrap_or_else(|| "model discovery failed".into());
        return Err(ApiError::with_status(
            UnifiedError::model_failed(summary),
            StatusCode::BAD_GATEWAY,
        ));
    }
    let registry_models = ai.models().list().await.unwrap_or_default();
    let entries = model_entries(&state, &configured, &registry_models);
    Ok(Json(json!({
        "discovered": outcome.models.len(),
        "models": entries,
        "failed": outcome.failed,
        "skipped": outcome.skipped,
        "succeeded": outcome.succeeded,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_error_mapping_is_explicit() {
        let timeout = map_refresh_error(AiError::Timeout);
        assert_eq!(timeout.status, StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(timeout.error.code, ErrorCode::NetworkTimeout);
        assert_eq!(timeout.error.code.as_str(), "NETWORK_TIMEOUT");

        let network = map_refresh_error(AiError::Network {
            message: "connection refused".into(),
            retryable: true,
        });
        assert_eq!(network.status, StatusCode::BAD_GATEWAY);
        assert_eq!(network.error.code, ErrorCode::ProviderUnavailable);
        assert_eq!(network.error.code.as_str(), "PROVIDER_UNAVAILABLE");

        let auth = map_refresh_error(AiError::Authentication {
            provider: None,
            message: "bad key".into(),
        });
        assert_eq!(auth.status, StatusCode::BAD_GATEWAY);
        assert_eq!(auth.error.code, ErrorCode::ProviderUnavailable);
    }
}
