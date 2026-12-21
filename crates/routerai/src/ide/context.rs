//! Context engine for IDE chat runs.
//!
//! Builds the model input from the system prompt, persisted session history
//! and the current user message (including attachment text extracted from
//! metadata only) and trims it to a token budget derived from the model's
//! `context_window`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use universal_ai::{AiClient, Message as AiMessage, ModelInfo};

use crate::ide::{ContextLevel, Message, MessageRole, MessageStatus};

/// Default assistant system prompt when a session has no configured agent.
pub const DEFAULT_SYSTEM_PROMPT: &str = "You are an AI coding assistant inside the RouterAi IDE. \
Answer clearly and concisely, use the provided tools when they help, and never invent file \
contents or command output you did not observe.";

/// Per-message overhead in tokens (role/framing) used by the estimator.
pub const MESSAGE_TOKEN_OVERHEAD: usize = 4;

/// Maximum characters of a successful tool output sent back to the model.
pub const MAX_TOOL_OUTPUT_CHARS: usize = 16_000;

/// Default context window when the model metadata does not declare one.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 32_768;

/// Default output token reserve when the request does not set `max_tokens`.
pub const DEFAULT_OUTPUT_RESERVE: u64 = 4096;

const TRUNCATION_MARKER: &str = "\n… [truncated]";

/// Conservative token estimate from character count (4 chars per token, rounded up).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Estimate tokens for one canonical chat message, including tool-call payloads.
pub fn estimate_message_tokens(message: &AiMessage) -> usize {
    let text = message.content.to_plain_text();
    let mut tokens = estimate_tokens(&text).saturating_add(MESSAGE_TOKEN_OVERHEAD);
    if !message.tool_calls.is_empty() {
        if let Ok(encoded) = serde_json::to_string(&message.tool_calls) {
            tokens = tokens.saturating_add(estimate_tokens(&encoded));
        }
    }
    tokens
}

/// Extract inline attachment text from metadata (`text` or `content` string
/// fields only; files on disk are never read).
pub fn attachment_text(attachment: &Value) -> Option<&str> {
    attachment
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| attachment.get("content").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
}

fn attachment_name(attachment: &Value) -> &str {
    attachment
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("attachment")
}

/// Format a user message together with inline attachment sections.
pub fn format_user_content(content: &str, attachments: &[Value]) -> String {
    let mut out = content.to_string();
    for attachment in attachments {
        let Some(text) = attachment_text(attachment) else {
            continue;
        };
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("--- Attachment: ");
        out.push_str(attachment_name(attachment));
        out.push_str(" ---\n");
        out.push_str(text);
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

/// Truncate a tool output to at most `max_chars` characters (char-safe),
/// appending a marker when truncated.
pub fn truncate_tool_output(output: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if output.chars().count() <= max_chars {
        return output.to_string();
    }
    let marker_len = TRUNCATION_MARKER.chars().count();
    if max_chars <= marker_len {
        return truncate_chars(output, max_chars);
    }
    let mut out = truncate_chars(output, max_chars - marker_len);
    out.push_str(TRUNCATION_MARKER);
    out
}

/// Token budget for one model request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudget {
    /// Model context window in tokens.
    pub context_window: u64,
    /// Tokens reserved for the model response.
    pub output_reserve: u64,
    /// Tokens available for the input prompt (`context_window - output_reserve`).
    pub input_budget: u64,
}

impl ContextBudget {
    /// Resolve the budget from registered model metadata, falling back to
    /// [`DEFAULT_CONTEXT_WINDOW`] / [`DEFAULT_OUTPUT_RESERVE`].
    ///
    /// A non-default [`ContextLevel`] overrides the context window with the
    /// level's token count (the output reserve is still capped by the model's
    /// `max_output_tokens` when declared).
    pub async fn resolve(
        ai: Option<&AiClient>,
        provider: &str,
        model: &str,
        max_tokens: Option<u32>,
        level: ContextLevel,
    ) -> Self {
        let (mut context_window, model_output) = Self::model_limits(ai, provider, model).await;
        if level != ContextLevel::Default {
            context_window = level.tokens();
        }
        let requested = u64::from(max_tokens.unwrap_or(DEFAULT_OUTPUT_RESERVE as u32));
        let output_reserve = match model_output {
            Some(limit) => requested.min(limit),
            None => requested,
        };
        let input_budget = context_window.saturating_sub(output_reserve).max(1);
        Self {
            context_window,
            output_reserve,
            input_budget,
        }
    }

    /// Resolve the context window for a model + level without an output
    /// reserve (used by the session usage endpoint: the reported context
    /// limit is the window itself, `context_window`).
    pub async fn context_window(
        ai: Option<&AiClient>,
        provider: &str,
        model: &str,
        level: ContextLevel,
    ) -> u64 {
        if level != ContextLevel::Default {
            return level.tokens();
        }
        Self::model_limits(ai, provider, model).await.0
    }

    /// `(context_window, max_output_tokens)` from the model registry, falling
    /// back to [`DEFAULT_CONTEXT_WINDOW`] / `None`.
    async fn model_limits(ai: Option<&AiClient>, provider: &str, model: &str) -> (u64, Option<u64>) {
        let mut context_window = DEFAULT_CONTEXT_WINDOW;
        let mut model_output: Option<u64> = None;
        if let Some(ai) = ai {
            let info = ai.models().list().await.ok().and_then(|models| {
                models
                    .into_iter()
                    .find(|entry| entry.provider.as_str() == provider && entry.id.as_str() == model)
            });
            if let Some(ModelInfo {
                context_window: cw,
                max_output_tokens,
                ..
            }) = info
            {
                if let Some(cw) = cw.filter(|v| *v > 0) {
                    context_window = cw;
                }
                model_output = max_output_tokens.filter(|v| *v > 0);
            }
        }
        (context_window, model_output)
    }
}

fn truncate_to_token_budget(text: &str, token_budget: usize) -> String {
    let usable = token_budget.saturating_sub(MESSAGE_TOKEN_OVERHEAD);
    let max_chars = usable.saturating_mul(4);
    truncate_chars(text, max_chars)
}

/// Build the canonical model messages for a run.
///
/// History includes non-empty system messages, user messages before the
/// current one, and completed non-empty assistant messages before the current
/// one; tool messages are skipped. The base system prompt comes first and the
/// formatted current user message last. Oldest history is dropped first to fit
/// [`ContextBudget::input_budget`]; if system + current still exceed it, the
/// system prompt is shortened to half the budget and the current user message
/// to the remainder.
pub fn build_context(
    system_prompt: &str,
    messages: &[Message],
    current_user: &Message,
    budget: &ContextBudget,
) -> Vec<AiMessage> {
    let input_budget = budget.input_budget.max(1) as usize;
    let mut history: Vec<&Message> = messages
        .iter()
        .filter(|message| message.id != current_user.id)
        .filter(|message| match message.role {
            MessageRole::System => !message.content.trim().is_empty(),
            MessageRole::User => {
                message.seq < current_user.seq && !message.content.trim().is_empty()
            }
            MessageRole::Assistant => {
                message.seq < current_user.seq
                    && message.status == MessageStatus::Done
                    && !message.content.trim().is_empty()
            }
            MessageRole::Tool => false,
        })
        .collect();
    history.sort_by_key(|message| message.seq);

    let mut history_messages: Vec<AiMessage> = history
        .into_iter()
        .map(|message| match message.role {
            MessageRole::System => AiMessage::system(message.content.clone()),
            MessageRole::User => AiMessage::user(message.content.clone()),
            MessageRole::Assistant => AiMessage::assistant(message.content.clone()),
            MessageRole::Tool => unreachable!("tool messages are filtered out"),
        })
        .collect();

    let mut system = AiMessage::system(system_prompt.to_string());
    let current_text = format_user_content(&current_user.content, &current_user.attachments);
    let mut current = AiMessage::user(current_text);

    let history_tokens: usize = history_messages.iter().map(estimate_message_tokens).sum();
    let mut total = estimate_message_tokens(&system)
        .saturating_add(history_tokens)
        .saturating_add(estimate_message_tokens(&current));

    while total > input_budget && !history_messages.is_empty() {
        let removed = history_messages.remove(0);
        total = total.saturating_sub(estimate_message_tokens(&removed));
    }

    if total > input_budget {
        let half = input_budget / 2;
        if estimate_message_tokens(&system) > half {
            let text = system.content.to_plain_text();
            system = AiMessage::system(truncate_to_token_budget(&text, half));
        }
        let sys_tokens = estimate_message_tokens(&system);
        let current_tokens = estimate_message_tokens(&current);
        if sys_tokens.saturating_add(current_tokens) > input_budget {
            let allowed = input_budget.saturating_sub(sys_tokens);
            let text = current.content.to_plain_text();
            current = AiMessage::user(truncate_to_token_budget(&text, allowed));
        }
    }

    let mut out = Vec::with_capacity(history_messages.len() + 2);
    out.push(system);
    out.append(&mut history_messages);
    out.push(current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::SessionId;
    use serde_json::json;
    use universal_ai::{ModelCapabilities, ModelId, ProviderId};

    fn stored_message(
        session_id: &SessionId,
        role: MessageRole,
        content: &str,
        status: MessageStatus,
        seq: i64,
    ) -> Message {
        let mut message = Message::new(session_id.clone(), role, content, status);
        message.seq = seq;
        message
    }

    #[test]
    fn token_estimation_rounds_up_and_counts_tool_calls() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        let plain = AiMessage::assistant("abcd");
        assert_eq!(estimate_message_tokens(&plain), 1 + MESSAGE_TOKEN_OVERHEAD);
        let call = universal_ai::ToolCall::function("c1", "fs_read", &json!({"path":"a"}));
        let with_call = AiMessage::assistant_tool_calls("", vec![call]);
        assert!(estimate_message_tokens(&with_call) > MESSAGE_TOKEN_OVERHEAD);
    }

    #[test]
    fn attachments_use_inline_text_only_and_fallback_name() {
        let attachment = json!({"name": "notes.txt", "text": "hello", "path": "/etc/passwd"});
        assert_eq!(attachment_text(&attachment), Some("hello"));
        let content = json!({"content": "body"});
        assert_eq!(attachment_text(&content), Some("body"));
        assert_eq!(attachment_text(&json!({"path": "/etc/passwd"})), None);
        assert_eq!(attachment_text(&json!({"text": ""})), None);

        let formatted = format_user_content("question", &[attachment, content, json!({"id": "x"})]);
        assert_eq!(
            formatted,
            "question\n\n--- Attachment: notes.txt ---\nhello\n\n--- Attachment: attachment ---\nbody"
        );
        assert_eq!(format_user_content("only", &[]), "only");
    }

    #[test]
    fn tool_output_truncation_is_char_safe() {
        assert_eq!(truncate_tool_output("short", 10), "short");
        assert_eq!(truncate_tool_output("abcdef", 0), "");
        let long = "ё".repeat(100);
        let truncated = truncate_tool_output(&long, 30);
        assert!(truncated.chars().count() <= 30);
        assert!(truncated.ends_with("[truncated]"));
        assert!(truncated.starts_with('ё'));
        let tiny = truncate_tool_output("abcdef", 5);
        assert_eq!(tiny.chars().count(), 5);
        let default = truncate_tool_output(
            &"x".repeat(MAX_TOOL_OUTPUT_CHARS + 10),
            MAX_TOOL_OUTPUT_CHARS,
        );
        assert_eq!(default.chars().count(), MAX_TOOL_OUTPUT_CHARS);
        assert!(default.ends_with("[truncated]"));
    }

    #[tokio::test]
    async fn budget_resolves_model_metadata_and_falls_back() {
        let fallback = ContextBudget::resolve(
            None,
            "deepseek",
            "deepseek-chat",
            None,
            ContextLevel::Default,
        )
        .await;
        assert_eq!(fallback.context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(fallback.output_reserve, DEFAULT_OUTPUT_RESERVE);
        assert_eq!(
            fallback.input_budget,
            DEFAULT_CONTEXT_WINDOW - DEFAULT_OUTPUT_RESERVE
        );

        let ai = AiClient::builder().allow_empty_providers().build().unwrap();
        ai.models().register(ModelInfo {
            id: ModelId::new("small"),
            provider: ProviderId::new("deepseek"),
            name: None,
            context_window: Some(1000),
            max_output_tokens: Some(100),
            capabilities: ModelCapabilities::chat_default(),
            pricing: None,
        });
        let resolved = ContextBudget::resolve(
            Some(&ai),
            "deepseek",
            "small",
            Some(250),
            ContextLevel::Default,
        )
        .await;
        assert_eq!(resolved.context_window, 1000);
        assert_eq!(resolved.output_reserve, 100);
        assert_eq!(resolved.input_budget, 900);
        let requested = ContextBudget::resolve(
            Some(&ai),
            "deepseek",
            "small",
            Some(40),
            ContextLevel::Default,
        )
        .await;
        assert_eq!(requested.output_reserve, 40);
        assert_eq!(requested.input_budget, 960);
        let unknown = ContextBudget::resolve(
            Some(&ai),
            "deepseek",
            "other",
            Some(128),
            ContextLevel::Default,
        )
        .await;
        assert_eq!(unknown.context_window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(unknown.output_reserve, 128);
    }

    #[tokio::test]
    async fn context_level_overrides_model_context_window() {
        let ai = AiClient::builder().allow_empty_providers().build().unwrap();
        ai.models().register(ModelInfo {
            id: ModelId::new("small"),
            provider: ProviderId::new("deepseek"),
            name: None,
            context_window: Some(1000),
            max_output_tokens: Some(100),
            capabilities: ModelCapabilities::chat_default(),
            pricing: None,
        });
        // Default level keeps the model metadata (and the fallback).
        let default = ContextBudget::resolve(
            Some(&ai),
            "deepseek",
            "small",
            None,
            ContextLevel::Default,
        )
        .await;
        assert_eq!(default.context_window, 1000);
        // Explicit levels override the model metadata, even when it is tiny.
        for (level, window) in [
            (ContextLevel::Low, 100_000),
            (ContextLevel::Medium, 200_000),
            (ContextLevel::High, 500_000),
        ] {
            let budget =
                ContextBudget::resolve(Some(&ai), "deepseek", "small", None, level).await;
            assert_eq!(budget.context_window, window, "{level:?}");
            assert_eq!(budget.output_reserve, 100, "{level:?}");
            assert_eq!(budget.input_budget, window - 100, "{level:?}");
        }
        // Without model metadata the level still wins over the fallback.
        let no_ai = ContextBudget::resolve(
            None,
            "deepseek",
            "missing",
            None,
            ContextLevel::Medium,
        )
        .await;
        assert_eq!(no_ai.context_window, 200_000);
        assert_eq!(no_ai.output_reserve, DEFAULT_OUTPUT_RESERVE);
        let default_no_ai =
            ContextBudget::resolve(None, "deepseek", "missing", None, ContextLevel::Default)
                .await;
        assert_eq!(default_no_ai.context_window, DEFAULT_CONTEXT_WINDOW);
    }

    #[test]
    fn build_context_filters_history_and_preserves_order() {
        let session = SessionId::new();
        let history = vec![
            stored_message(
                &session,
                MessageRole::System,
                "old system",
                MessageStatus::Done,
                1,
            ),
            stored_message(&session, MessageRole::User, "first", MessageStatus::Done, 2),
            stored_message(
                &session,
                MessageRole::Assistant,
                "answer",
                MessageStatus::Done,
                3,
            ),
            stored_message(
                &session,
                MessageRole::Assistant,
                "partial",
                MessageStatus::Error,
                4,
            ),
            stored_message(
                &session,
                MessageRole::Tool,
                "tool out",
                MessageStatus::Done,
                5,
            ),
            stored_message(&session, MessageRole::User, "  ", MessageStatus::Done, 6),
        ];
        let mut current = stored_message(
            &session,
            MessageRole::User,
            "latest",
            MessageStatus::Done,
            7,
        );
        current.attachments = vec![json!({"name": "a.txt", "text": "attached"})];
        let budget = ContextBudget {
            context_window: 10_000,
            output_reserve: 100,
            input_budget: 9_900,
        };
        let built = build_context("base", &history, &current, &budget);
        assert_eq!(built.len(), 5);
        assert_eq!(built[0].content.to_plain_text(), "base");
        assert_eq!(built[1].content.to_plain_text(), "old system");
        assert_eq!(built[2].content.to_plain_text(), "first");
        assert_eq!(built[3].content.to_plain_text(), "answer");
        assert_eq!(
            built[4].content.to_plain_text(),
            "latest\n\n--- Attachment: a.txt ---\nattached"
        );
    }

    #[test]
    fn build_context_trims_history_then_system_and_current() {
        let session = SessionId::new();
        let history = vec![
            stored_message(
                &session,
                MessageRole::User,
                &"o".repeat(400),
                MessageStatus::Done,
                1,
            ),
            stored_message(
                &session,
                MessageRole::User,
                "recent",
                MessageStatus::Done,
                2,
            ),
        ];
        let current = stored_message(&session, MessageRole::User, "now", MessageStatus::Done, 3);

        let medium = ContextBudget {
            context_window: 1000,
            output_reserve: 100,
            input_budget: 100,
        };
        let built = build_context("sys", &history, &current, &medium);
        assert!(built
            .iter()
            .all(|m| m.content.to_plain_text() != "o".repeat(400)));
        assert!(built.iter().any(|m| m.content.to_plain_text() == "recent"));
        assert_eq!(built.last().unwrap().content.to_plain_text(), "now");

        let tiny = ContextBudget {
            context_window: 40,
            output_reserve: 10,
            input_budget: 20,
        };
        let built = build_context(&"s".repeat(400), &history, &current, &tiny);
        assert_eq!(
            built.len(),
            2,
            "all history removed before truncating system/current"
        );
        let total: usize = built.iter().map(estimate_message_tokens).sum();
        assert!(total <= 20, "total {total}");
        assert!(built[0].content.to_plain_text().chars().count() <= 40);
        assert!(built[1].content.to_plain_text().chars().count() <= 40);
    }
}
