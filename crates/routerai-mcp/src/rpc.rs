//! JSON-RPC 2.0 message builders and response extraction.

use serde_json::{json, Value};

use crate::error::McpError;

/// MCP protocol version this client speaks.
pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
/// Header carrying the negotiated protocol version on subsequent requests.
pub const MCP_VERSION_HEADER: &str = "MCP-Protocol-Version";
/// Header carrying the session id assigned by the server.
pub const MCP_SESSION_HEADER: &str = "Mcp-Session-Id";

/// Build a JSON-RPC 2.0 request.
pub(crate) fn request(id: u64, method: &str, params: Option<Value>) -> Value {
    let mut message = json!({ "jsonrpc": "2.0", "id": id, "method": method });
    if let Some(params) = params {
        message["params"] = params;
    }
    message
}

/// Build a JSON-RPC 2.0 notification (no `id`, no response expected).
pub(crate) fn notification(method: &str, params: Option<Value>) -> Value {
    let mut message = json!({ "jsonrpc": "2.0", "method": method });
    if let Some(params) = params {
        message["params"] = params;
    }
    message
}

/// Extract the result of request `id` from a JSON response or an SSE body.
///
/// Servers may answer with `Content-Type: application/json` (one object, or a
/// batch array) or `text/event-stream` (a stream of `data:` frames, one JSON
/// message per frame). Server-initiated notifications/requests interleaved in
/// the stream are ignored.
pub(crate) fn extract_response(body: &str, content_type: &str, id: u64) -> Result<Value, McpError> {
    let messages = parse_messages(body, content_type)?;
    let mut found_error: Option<McpError> = None;
    for message in messages {
        if message.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
            let text = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown MCP error")
                .to_string();
            found_error = Some(McpError::Rpc {
                code,
                message: text,
            });
            continue;
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
    }
    if let Some(error) = found_error {
        return Err(error);
    }
    Err(McpError::protocol(format!(
        "response to request {id} is missing from the MCP server reply"
    )))
}

fn parse_messages(body: &str, content_type: &str) -> Result<Vec<Value>, McpError> {
    let is_sse = content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
        || body.trim_start().starts_with("event:")
        || body.trim_start().starts_with("data:");
    if is_sse {
        let mut messages = Vec::new();
        for line in body.lines() {
            let line = line.trim_end_matches('\r');
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(data)
                .map_err(|e| McpError::protocol(format!("invalid SSE JSON frame: {e}")))?;
            push_value(value, &mut messages);
        }
        if messages.is_empty() {
            return Err(McpError::protocol("empty MCP event stream"));
        }
        return Ok(messages);
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|e| McpError::protocol(format!("invalid JSON-RPC response: {e}")))?;
    let mut messages = Vec::new();
    push_value(value, &mut messages);
    Ok(messages)
}

fn push_value(value: Value, out: &mut Vec<Value>) {
    match value {
        Value::Array(items) => out.extend(items),
        other => out.push(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_notification_shapes() {
        let req = request(1, "tools/list", None);
        assert_eq!(req["jsonrpc"], "2.0");
        assert_eq!(req["id"], 1);
        assert_eq!(req["method"], "tools/list");
        assert!(req.get("params").is_none());

        let note = notification("notifications/initialized", None);
        assert_eq!(note["jsonrpc"], "2.0");
        assert_eq!(note["method"], "notifications/initialized");
        assert!(note.get("id").is_none());
    }

    #[test]
    fn extracts_result_from_json_batch_and_sse() {
        let json_body = r#"{"jsonrpc":"2.0","id":7,"result":{"tools":[]}}"#;
        assert_eq!(
            extract_response(json_body, "application/json", 7).unwrap(),
            json!({"tools": []})
        );

        let batch = r#"[{"jsonrpc":"2.0","method":"notifications/progress","params":{}},
                       {"jsonrpc":"2.0","id":7,"result":{"ok":true}}]"#;
        assert_eq!(
            extract_response(batch, "application/json", 7).unwrap(),
            json!({"ok": true})
        );

        let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\",\"params\":{}}\n\nid: 2\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[]}}\n\n";
        assert_eq!(
            extract_response(sse, "text/event-stream", 2).unwrap(),
            json!({"content": []})
        );
    }

    #[test]
    fn surfaces_rpc_errors_and_missing_ids() {
        let err_body =
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32601,"message":"Method not found"}}"#;
        match extract_response(err_body, "application/json", 3) {
            Err(McpError::Rpc { code, message }) => {
                assert_eq!(code, -32601);
                assert_eq!(message, "Method not found");
            }
            other => panic!("expected Rpc error, got {other:?}"),
        }

        let wrong_id = r#"{"jsonrpc":"2.0","id":99,"result":{}}"#;
        assert!(matches!(
            extract_response(wrong_id, "application/json", 3),
            Err(McpError::Protocol(_))
        ));

        assert!(matches!(
            extract_response("not json", "application/json", 1),
            Err(McpError::Protocol(_))
        ));
        assert!(matches!(
            extract_response("event: ping\n\n", "text/event-stream", 1),
            Err(McpError::Protocol(_))
        ));
    }
}
