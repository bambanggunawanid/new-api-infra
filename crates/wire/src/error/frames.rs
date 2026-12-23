use blance_money::Usage;
use bytes::Bytes;
use serde_json::{Value, json};

use super::ApiError;
use crate::Dialect;
use crate::usage::responses_usage;

/// What is known about a `/v1/responses` answer when it breaks. The tap collects it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastResponse {
    /// The id of the response.
    pub id: String,
    /// The provider's name of the model.
    pub model: String,
    /// Seconds since 1970.
    pub created_at: u64,
    /// The number of the last event that was passed on.
    pub sequence: u64,
    /// The numbers so far.
    pub usage: Usage,
}

/// Keeps a silent stream alive. It may stand only between two complete events.
pub const fn ping_frame(dialect: Dialect) -> &'static [u8] {
    match dialect {
        Dialect::Messages => b"event: ping\ndata: {\"type\": \"ping\"}\n\n",
        Dialect::Chat | Dialect::Responses => b": ping\n\n",
    }
}

/// The last frames of a stream that broke. No normal end marker may follow, or clients take the answer for complete.
///
/// They begin with a blank line, because a provider can stop in the middle of a line and the client has that half
/// already. So they may be written anywhere. Between two events a blank line means nothing.
pub fn error_frames(dialect: Dialect, error: &ApiError, request_id: &str, last: &LastResponse) -> Bytes {
    let body = error.body(dialect, request_id);
    let text = match dialect {
        Dialect::Messages => format!("\n\nevent: error\ndata: {body}\n\n"),
        Dialect::Chat => format!("\n\ndata: {body}\n\n"),
        // Codex shows only the first of the two, openai-python raises only on the second.
        Dialect::Responses => {
            let failed = json!({
                "type": "response.failed",
                "sequence_number": last.sequence.saturating_add(1),
                "response": failed_response(error, last),
            });
            format!("\n\nevent: response.failed\ndata: {failed}\n\ndata: {body}\n\n")
        }
    };
    Bytes::from(text)
}

/// A complete response object. `usage` is filled, because openai-node reads its total without a check.
fn failed_response(error: &ApiError, last: &LastResponse) -> Value {
    json!({
        "id": last.id,
        "object": "response",
        "created_at": last.created_at,
        "status": "failed",
        "background": false,
        "error": {"code": error.code.as_str(), "message": error.message},
        "incomplete_details": null,
        "instructions": null,
        "max_output_tokens": null,
        "model": last.model,
        "output": [],
        "parallel_tool_calls": true,
        "previous_response_id": null,
        "reasoning": {"effort": null, "summary": null},
        "store": false,
        "temperature": 1.0,
        "text": {"format": {"type": "text"}},
        "tool_choice": "auto",
        "tools": [],
        "top_p": 1.0,
        "truncation": "disabled",
        "usage": responses_usage(&last.usage),
        "user": null,
        "metadata": {},
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Code;
    use crate::sse::Reader;

    fn frames(dialect: Dialect) -> Vec<(String, Value)> {
        let error = ApiError::new(Code::ProviderBusy, "Try again.");
        let last = LastResponse { id: "resp_1".into(), sequence: 8, ..LastResponse::default() };
        let mut reader = Reader::new(1 << 16);
        reader.push(&error_frames(dialect, &error, "req_1", &last));
        std::iter::from_fn(|| reader.next()).map(|e| (e.name, serde_json::from_str(&e.data).unwrap())).collect()
    }

    #[test]
    fn each_dialect_breaks_in_its_own_way() {
        let messages = frames(Dialect::Messages);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].0, "error");
        assert_eq!(messages[0].1["error"]["type"], "overloaded_error");

        let chat = frames(Dialect::Chat);
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0].0, "");
        assert_eq!(chat[0].1["error"]["code"], "provider_busy");

        let responses = frames(Dialect::Responses);
        assert_eq!(responses.len(), 2);
        assert_eq!(responses[0].0, "response.failed");
        let failed = &responses[0].1;
        assert_eq!(failed["sequence_number"], 9);
        assert_eq!(failed["response"]["status"], "failed");
        assert_eq!(failed["response"]["error"]["message"], "Try again.");
        assert_eq!(failed["response"]["usage"]["total_tokens"], 0);
        assert_eq!(responses[1].1, chat[0].1);
    }

    #[test]
    fn pings_are_events_or_comments() {
        let mut reader = Reader::new(1000);
        reader.push(ping_frame(Dialect::Chat));
        assert_eq!(reader.next(), None);
        reader.push(ping_frame(Dialect::Messages));
        assert_eq!(reader.next().unwrap().name, "ping");
    }
}
