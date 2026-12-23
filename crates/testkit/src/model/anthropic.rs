//! Answers in Anthropic's Messages format.

use serde_json::{Value, json};

use super::answer::{Block, Message, Missing, Said, Spoken, Stop, ThinkingBlock, anthropic_usage};
use super::play::Events;
use super::{ApiError, Ask};

/// With this value in `anthropic-beta`, hidden thinking reports `estimated_tokens`.
const ESTIMATES_BETA: &str = "thinking-token-count-2026-05-13";

fn event(data: &Value) -> String {
    format!("event: {}\ndata: {data}\n\n", data["type"].as_str().unwrap_or_default())
}

pub(super) fn error_event(error: &ApiError, request_id: &str) -> String {
    event(&error.body(true, request_id))
}

fn reason(said: &Said) -> &'static str {
    match said.stop {
        Stop::Done if said.blocks.iter().any(|s| matches!(s.block, Block::Tool { .. })) => "tool_use",
        Stop::Done => "end_turn",
        Stop::Limit => "max_tokens",
        Stop::ContextFull => "model_context_window_exceeded",
        Stop::Sequence(_) => "stop_sequence",
        Stop::Refused(_) => "refusal",
    }
}

fn sequence(stop: &Stop) -> Option<&str> {
    if let Stop::Sequence(text) = stop { Some(text) } else { None }
}

fn details(stop: &Stop) -> Value {
    match stop {
        Stop::Refused(category) => {
            json!({"type": "refusal", "category": category, "explanation": "This request was declined."})
        }
        _ => Value::Null,
    }
}

fn shows_thinking(ask: &Ask) -> bool {
    matches!(ask.body["thinking"]["display"].as_str(), Some("summarized" | "full"))
}

/// The opaque value that proves where a thinking block came from.
fn seal(thinking: &ThinkingBlock) -> String {
    "EqQBCkYIBxgCKkA".chars().cycle().take(thinking.sealed_bytes).collect()
}

fn final_usage(message: &Message, said: &Said) -> Value {
    let mut usage = anthropic_usage(&said.usage);
    if let Some(steps) = &message.iterations {
        usage["iterations"] = steps
            .iter()
            .map(|step| {
                let mut entry = json!({
                    "type": step.kind,
                    "input_tokens": step.usage.input,
                    "output_tokens": step.usage.output,
                    "cache_read_input_tokens": step.usage.read,
                    "cache_creation_input_tokens": step.usage.write_5m + step.usage.write_1h,
                    "cache_creation": {
                        "ephemeral_5m_input_tokens": step.usage.write_5m,
                        "ephemeral_1h_input_tokens": step.usage.write_1h,
                    },
                });
                if let Some(model) = &step.model {
                    entry["model"] = json!(model);
                }
                entry
            })
            .collect();
    }
    usage
}

fn head(id: &str, model: &str) -> Value {
    json!({
        "id": id, "type": "message", "role": "assistant", "model": model, "content": [],
        "stop_reason": null, "stop_sequence": null, "stop_details": null,
    })
}

fn whole_block(spoken: &Spoken, at: usize, ask: &Ask) -> Value {
    match &spoken.block {
        Block::Text { .. } => json!({"type": "text", "text": spoken.whole(), "citations": null}),
        Block::Thinking(thinking) => {
            let text = if shows_thinking(ask) { thinking.text.as_str() } else { "" };
            json!({"type": "thinking", "thinking": text, "signature": seal(thinking)})
        }
        Block::Tool { id, name, .. } => {
            let input: Value = serde_json::from_str(&spoken.whole()).unwrap_or_else(|_| json!({}));
            json!({"type": "tool_use", "id": tool_id(id, at), "name": name, "input": input})
        }
    }
}

fn tool_id(id: &str, at: usize) -> String {
    if id.is_empty() { format!("toolu_01Mock{at:020}") } else { id.to_owned() }
}

/// The answer as one JSON object.
pub(super) fn whole(message: &Message, ask: &Ask, id: &str) -> Value {
    let said = message.within(ask.limit());
    let mut out = head(id, message.model.as_deref().unwrap_or(&ask.model));
    out["content"] = said.blocks.iter().enumerate().map(|(at, block)| whole_block(block, at, ask)).collect();
    out["stop_reason"] = json!(reason(&said));
    out["stop_sequence"] = json!(sequence(&said.stop));
    out["stop_details"] = details(&said.stop);
    if message.missing == Missing::Nothing {
        out["usage"] = final_usage(message, &said);
    }
    if message.final_padding > 0 {
        out["padding"] = "x".repeat(message.final_padding).into();
    }
    out
}

/// The answer as a stream.
pub(super) fn events(message: &Message, ask: &Ask, id: &str) -> Events {
    let said = message.within(ask.limit());
    let mut start = head(id, message.model.as_deref().unwrap_or(&ask.model));
    if message.missing != Missing::Everything {
        // The numbers of the input are known at once; of the output there is one token.
        let mut early = message.early_usage.unwrap_or(said.usage);
        if message.early_usage.is_none() {
            (early.output, early.thinking) = (1, 0);
        }
        start["usage"] = anthropic_usage(&early);
    }
    let first = event(&json!({"type": "message_start", "message": start}));

    let mut delta = json!({
        "type": "message_delta",
        "delta": {
            "stop_reason": reason(&said), "stop_sequence": sequence(&said.stop), "stop_details": details(&said.stop),
        },
    });
    if message.missing == Missing::Nothing {
        delta["usage"] = final_usage(message, &said);
    }
    if message.final_padding > 0 {
        delta["padding"] = "x".repeat(message.final_padding).into();
    }
    let last = [event(&delta), event(&json!({"type": "message_stop"}))];

    let (shows, estimates, pings) = (shows_thinking(ask), ask.has_beta(ESTIMATES_BETA), message.pings);
    let blocks = said.blocks.into_iter().enumerate().flat_map(move |(at, spoken)| {
        let pings = if at == 0 { pings } else { 0 };
        block_events(at, &spoken, pings, shows, estimates)
    });
    Box::new(std::iter::once(first).chain(blocks).chain(last))
}

fn block_events(at: usize, spoken: &Spoken, pings: usize, shows: bool, estimates: bool) -> Events {
    let empty = match &spoken.block {
        Block::Text { .. } => json!({"type": "text", "text": ""}),
        Block::Thinking(_) => json!({"type": "thinking", "thinking": "", "signature": ""}),
        Block::Tool { id, name, .. } => {
            json!({"type": "tool_use", "id": tool_id(id, at), "name": name, "input": {}})
        }
    };
    let start = event(&json!({"type": "content_block_start", "index": at, "content_block": empty}));
    let pings = std::iter::repeat_n(event(&json!({"type": "ping"})), pings);
    let stop = event(&json!({"type": "content_block_stop", "index": at}));
    let delta = move |delta: Value| event(&json!({"type": "content_block_delta", "index": at, "delta": delta}));
    let deltas: Events = match &spoken.block {
        Block::Text { .. } => {
            Box::new(spoken.pieces().map(move |text| delta(json!({"type": "text_delta", "text": text}))))
        }
        Block::Tool { .. } => {
            Box::new(spoken.pieces().map(move |json| delta(json!({"type": "input_json_delta", "partial_json": json}))))
        }
        Block::Thinking(thinking) => {
            let signature = delta(json!({"type": "signature_delta", "signature": seal(thinking)}));
            let mut said = Vec::new();
            if shows {
                let mut open = json!({"type": "thinking_delta", "thinking": thinking.text});
                if estimates {
                    open["estimated_tokens"] = Value::Null;
                }
                said.push(delta(open));
            } else if estimates && thinking.estimates {
                let whole = thinking.tokens / 50;
                let rest = thinking.tokens % 50 / 10 * 10;
                let steps = (0..whole).map(|_| 50).chain((rest > 0).then_some(rest));
                return Box::new(
                    std::iter::once(start)
                        .chain(pings)
                        .chain(steps.map(move |tokens| {
                            delta(json!({"type": "thinking_delta", "thinking": "", "estimated_tokens": tokens}))
                        }))
                        .chain([signature, stop]),
                );
            }
            said.push(signature);
            Box::new(said.into_iter())
        }
    };
    Box::new(std::iter::once(start).chain(pings).chain(deltas).chain(std::iter::once(stop)))
}
