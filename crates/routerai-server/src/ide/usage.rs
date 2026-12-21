//! Session usage endpoint: `GET /api/v1/sessions/{id}/usage`.
//!
//! Aggregates token/cost/message counters of one session for the context
//! usage ring and its popover:
//!
//! * tokens come from persisted runs (`AgentRun::usage`, summed across all
//!   runs of the session; cache/reasoning splits included);
//! * cost is the sum of persisted run costs, with a per-model price-sheet
//!   estimate for the portion not covered by runs (if any);
//! * message counters come from persisted messages (user / assistant);
//! * the context limit is the session model's context window at the session
//!   context level (`ContextBudget::context_window`).
//!
//! No secrets are returned: only counts, model ids and timestamps.

use axum::extract::{Path as AxumPath, State};
use axum::Json;
use chrono::{DateTime, Utc};
use routerai::ide::{ContextBudget, Session};
use routerai::{AgentRun, SessionId};
use rust_decimal::Decimal;
use serde_json::{json, Value};
use universal_ai::{CostManager, ModelId, ProviderId, PricingRegistry, Usage};

use crate::ide::error::ApiError;
use crate::ide::routes::IdeState;

/// Wire shape of `GET /api/v1/sessions/{id}/usage`.
pub async fn session_usage(
    State(state): State<IdeState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, ApiError> {
    let session = state
        .runtime
        .store()
        .get_session(&SessionId::from_string(id.clone()))
        .await
        .map_err(ApiError::from)?
        .ok_or_else(|| ApiError::not_found(format!("session {id} not found")))?;
    let usage = compute_session_usage(&state, &session).await?;
    Ok(Json(usage))
}

/// Build the usage payload for `session`.
pub async fn compute_session_usage(state: &IdeState, session: &Session) -> Result<Value, ApiError> {
    let store = state.runtime.store();
    let runs = store
        .list_runs_for_session(&session.id)
        .await
        .map_err(ApiError::from)?;
    let messages = store
        .list_messages(&session.id, 0, i64::MAX as usize)
        .await
        .map_err(ApiError::from)?;

    let mut totals = UsageTotals::default();
    let mut last_activity: Option<DateTime<Utc>> = Some(session.updated_at);
    for run in &runs {
        totals.add_run(run);
        if let Some(finished) = run.finished_at {
            last_activity = Some(last_activity.map_or(finished, |cur| cur.max(finished)));
        }
        if let Some(last) = run.steps.last() {
            last_activity = Some(last_activity.map_or(last.at, |cur| cur.max(last.at)));
        }
    }
    let mut user_messages = 0u64;
    let mut assistant_messages = 0u64;
    for message in &messages {
        match message.role {
            routerai::ide::MessageRole::User => user_messages += 1,
            routerai::ide::MessageRole::Assistant => assistant_messages += 1,
            _ => {}
        }
    }

    let ai = state.runtime.ai();
    let provider = &session.model.provider;
    let model = &session.model.model;
    let context_window =
        ContextBudget::context_window(ai, provider, model, session.model.context_level).await;
    let context_used = totals.total_tokens();
    let context_percent = percent(context_used, context_window);

    // Cost: sum of persisted run costs (the exact charged accounting). The
    // price-sheet estimate is only a fallback when a run consumed tokens but
    // recorded no cost at all (e.g. accounting was unavailable).
    let run_cost = runs
        .iter()
        .fold(Decimal::ZERO, |acc, run| acc + run.cost);
    let missing_cost = runs.iter().any(|run| {
        run.cost == Decimal::ZERO && (run.usage.total_tokens > 0 || run.usage.prompt_tokens > 0)
    });
    let mut cost = if run_cost == Decimal::ZERO && missing_cost {
        estimate_cost(state, provider, model, &totals.usage).unwrap_or(Decimal::ZERO)
    } else {
        run_cost
    };
    cost = cost.round_dp(6);
    let cost_estimated = missing_cost && run_cost == Decimal::ZERO && cost > Decimal::ZERO;

    let model_entries: Vec<Value> = totals
        .by_model
        .iter()
        .map(|(key, entry)| {
            json!({
                "model": key,
                "runs": entry.runs,
                "prompt_tokens": entry.usage.prompt_tokens,
                "completion_tokens": entry.usage.completion_tokens,
                "total_tokens": entry.usage.total_tokens,
                "cost": entry.cost.to_string(),
            })
        })
        .collect();

    let model_name = model_details(ai, provider, model).await;
    let provider_name = provider_display_name(state, provider).await;

    Ok(json!({
        "session_id": session.id,
        "provider": provider,
        "provider_name": provider_name,
        "model": model,
        "model_name": model_name,
        "context_level": session.model.context_level,
        "context_window": context_window,
        "context_used": context_used,
        "context_percent": context_percent,
        "usage": {
            "prompt_tokens": totals.usage.prompt_tokens,
            "completion_tokens": totals.usage.completion_tokens,
            "total_tokens": totals.usage.total_tokens,
            "cached_tokens": totals.usage.cached_tokens,
            "cache_creation_tokens": totals.usage.cache_creation_tokens,
            "reasoning_tokens": totals.usage.reasoning_tokens,
        },
        "cost": cost.to_string(),
        "cost_estimated": cost_estimated,
        "runs": totals.runs,
        "messages": {
            "user": user_messages,
            "assistant": assistant_messages,
            "total": user_messages + assistant_messages,
        },
        "by_model": model_entries,
        "created_at": session.created_at.to_rfc3339(),
        "updated_at": session.updated_at.to_rfc3339(),
        "last_activity_at": last_activity.map(|ts| ts.to_rfc3339()),
        "createdAt": session.created_at_ms(),
        "updatedAt": session.updated_at_ms(),
    }))
}

fn percent(used: u64, limit: u64) -> f64 {
    if limit == 0 {
        return 0.0;
    }
    ((used as f64 / limit as f64) * 100.0 * 10.0).round() / 10.0
}

#[derive(Default)]
struct ModelTotals {
    runs: u64,
    usage: Usage,
    cost: Decimal,
}

#[derive(Default)]
struct UsageTotals {
    runs: u64,
    usage: Usage,
    by_model: Vec<(String, ModelTotals)>,
}

impl UsageTotals {
    fn total_tokens(&self) -> u64 {
        if self.usage.total_tokens > 0 {
            self.usage.total_tokens
        } else {
            self.usage
                .prompt_tokens
                .saturating_add(self.usage.completion_tokens)
        }
    }

    fn add_run(&mut self, run: &AgentRun) {
        // Only runs that consumed tokens/cost count towards the totals; the
        // run count includes every run of the session.
        self.runs += 1;
        let u = &run.usage;
        self.usage.prompt_tokens = self.usage.prompt_tokens.saturating_add(u.prompt_tokens);
        self.usage.completion_tokens = self
            .usage
            .completion_tokens
            .saturating_add(u.completion_tokens);
        self.usage.total_tokens = self.usage.total_tokens.saturating_add(u.total_tokens);
        self.usage.cached_tokens = Some(
            self.usage.cached_tokens.unwrap_or(0) + u.cached_tokens,
        );
        self.usage.cache_creation_tokens = Some(
            self.usage.cache_creation_tokens.unwrap_or(0) + u.cache_creation_tokens,
        );
        self.usage.reasoning_tokens = Some(
            self.usage.reasoning_tokens.unwrap_or(0) + u.reasoning_tokens,
        );

        let key = run
            .steps
            .iter()
            .rev()
            .filter(|step| step.kind == routerai::RunStepKind::Llm)
            .find_map(|step| {
                step.detail
                    .as_ref()
                    .and_then(|detail| detail.get("model"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .or_else(|| {
                run.input
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "unknown".to_string());
        let idx = match self.by_model.iter().position(|(k, _)| *k == key) {
            Some(idx) => idx,
            None => {
                self.by_model.push((key, ModelTotals::default()));
                self.by_model.len() - 1
            }
        };
        let entry = &mut self.by_model[idx].1;
        entry.runs += 1;
        entry.usage.prompt_tokens = entry.usage.prompt_tokens.saturating_add(u.prompt_tokens);
        entry.usage.completion_tokens = entry
            .usage
            .completion_tokens
            .saturating_add(u.completion_tokens);
        entry.usage.total_tokens = entry.usage.total_tokens.saturating_add(u.total_tokens);
        entry.cost += run.cost;
    }
}

async fn model_details(
    ai: Option<&universal_ai::AiClient>,
    provider: &str,
    model: &str,
) -> Option<String> {
    let ai = ai?;
    ai.models().list().await.ok().and_then(|models| {
        models
            .into_iter()
            .find(|entry| entry.provider.as_str() == provider && entry.id.as_str() == model)
            .and_then(|entry| entry.name)
    })
}

async fn provider_display_name(state: &IdeState, provider: &str) -> String {
    let config = state.providers.current().await;
    if let Some(entry) = config.providers.get(provider) {
        if let Some(name) = entry.name.as_ref().filter(|name| !name.trim().is_empty()) {
            return name.clone();
        }
    }
    universal_ai::provider_catalog()
        .into_iter()
        .find(|descriptor| descriptor.id == provider)
        .map(|descriptor| descriptor.name)
        .unwrap_or_else(|| provider.to_string())
}

/// Estimate the cost of a usage snapshot from the price sheet, returning
/// `None` when the model has no price or the usage cannot be priced.
pub fn estimate_cost(state: &IdeState, provider: &str, model: &str, usage: &Usage) -> Option<Decimal> {
    let entry = state
        .prices
        .prices
        .iter()
        .find(|entry| entry.provider == provider && entry.model == model)?;
    let pricing = entry.to_model_pricing();
    let registry = PricingRegistry::new();
    registry.upsert(pricing.clone());
    let manager = CostManager::new(registry);
    manager
        .calculate(
            &ProviderId::new(provider.to_string()),
            &ModelId::new(model.to_string()),
            usage,
        )
        .ok()
        .flatten()
        .map(|cost| cost.amount)
}
