//! Answers in the format of OpenAI's chat completions.

use blance_money::Usage;
use serde_json::{Value, json};

use super::answer::{Block, Message, Missing, Said, Stop};
use super::play::Events;
use super::{Ask, CREATED, Flavour};

fn usage(usage: &Usage) -> Value {
    let input = usage.total_input();
    json!({
        "prompt_tokens": input,
        "completion_tokens": usage.output,
        "total_tokens": input + usage.output,
        "prompt_tokens_details": {
            "cached_tokens": usage.read,
            "cache_write_tokens": usage.write_5m + usage.write_1h,
            "cache_write_tokens_details": {"ttl_30m_tokens": usage.write_5m, "ttl_12h_tokens": usage.write_1h},
            "audio_tokens": 0,
        },
        "completion_tokens_details": {
            "reasoning_tokens": usage.thinking, "audio_tokens": 0,
            "accepted_prediction_tokens": 0, "rejected_prediction_tokens": 0,
        },
    })
}

fn reason(said: &Said) -> &'static str {
    match said.stop {
        Stop::Done if said.blocks.iter().any(|s| matches!(s.block, Block::Tool { .. })) => "tool_calls",
        Stop::Done | Stop::Sequence(_) => "stop",
        Stop::Limit | Stop::ContextFull => "length",
        Stop::Refused(_) => "content_filter",
    }
}

fn call_id(id: &str, at: usize) -> String {
    if id.is_empty() { format!("call_Mock{at:020}") } else { id.to_owned() }
}

/// The answer as one JSON object.
pub(super) fn whole(message: &Message, ask: &Ask, flavour: Flavour, id: &str) -> Value {
    let said = message.within(ask.limit());
    let mut text = String::new();
    let mut thoughts = String::new();
    let mut calls = Vec::new();
    for (at, spoken) in said.blocks.iter().enumerate() {
        match &spoken.block {
            Block::Text { .. } => text.push_str(&spoken.whole()),
            Block::Thinking(thinking) => thoughts.push_str(&thinking.text),
            Block::Tool { id, name, .. } => calls.push(json!({
                "id": call_id(id, at), "type": "function", "function": {"name": name, "arguments": spoken.whole()},
            })),
        }
    }
    let content = if text.is_empty() && !calls.is_empty() { Value::Null } else { text.into() };
    let mut own = json!({"role": "assistant", "content": content, "refusal": null, "annotations": []});
    if !calls.is_empty() {
        own["tool_calls"] = calls.into();
    }
    if flavour == Flavour::OtherMaker && !thoughts.is_empty() {
        own["reasoning_content"] = thoughts.into();
    }
    let mut out = json!({
        "id": format!("chatcmpl-{id}"), "object": "chat.completion", "created": CREATED,
        "model": message.model.as_deref().unwrap_or(&ask.model),
        "choices": [{"index": 0, "message": own, "logprobs": null, "finish_reason": reason(&said)}],
    });
    if message.missing == Missing::Nothing {
        out["usage"] = usage(&said.usage);
    }
    if message.final_padding > 0 {
        out["padding"] = "x".repeat(message.final_padding).into();
    }
    out["service_tier"] = "default".into();
    out["system_fingerprint"] = Value::Null;
    out
}

/// The answer as a stream. The numbers come only when `stream_options.include_usage` asks for them.
pub(super) fn events(message: &Message, ask: &Ask, flavour: Flavour, id: &str) -> Events {
    let said = message.within(ask.limit());
    let wants_usage = ask.stream_option("include_usage") == Some(true);
    // OpenAI fills every chunk up to hide the length of the words, unless this is switched off.
    let hides_length = flavour == Flavour::OpenAi && ask.stream_option("include_obfuscation") != Some(false);
    let frame = {
        let (id, model) = (format!("chatcmpl-{id}"), message.model.clone().unwrap_or_else(|| ask.model.clone()));
        move |choices: Value, usage: Option<Value>| {
            let mut chunk = json!({
                "id": id, "object": "chat.completion.chunk", "created": CREATED, "model": model,
                "service_tier": "default", "system_fingerprint": null, "choices": choices,
            });
            if wants_usage {
                chunk["usage"] = usage.unwrap_or(Value::Null);
            }
            if hides_length {
                chunk["obfuscation"] = "aB3dE5fG".into();
            }
            chunk
        }
    };
    let delta = {
        let frame = frame.clone();
        move |delta: Value| {
            let choice = json!([{"index": 0, "delta": delta, "logprobs": null, "finish_reason": null}]);
            format!("data: {}\n\n", frame(choice, None))
        }
    };
    let first = delta(json!({"role": "assistant", "content": "", "refusal": null}));

    let end = frame(json!([{"index": 0, "delta": {}, "logprobs": null, "finish_reason": reason(&said)}]), None);
    let mut last = vec![format!("data: {end}\n\n")];
    if wants_usage && message.missing == Missing::Nothing {
        let mut chunk = frame(json!([]), Some(usage(&said.usage)));
        if message.final_padding > 0 {
            chunk["padding"] = "x".repeat(message.final_padding).into();
        }
        last.push(format!("data: {chunk}\n\n"));
    }
    last.push("data: [DONE]\n\n".to_owned());

    let mut tools = 0_usize;
    let blocks = said.blocks.into_iter().enumerate().flat_map(move |(at, spoken)| -> Events {
        let delta = delta.clone();
        match &spoken.block {
            Block::Text { .. } => Box::new(spoken.pieces().map(move |text| delta(json!({"content": text})))),
            Block::Thinking(thinking) => {
                let shown = flavour == Flavour::OtherMaker && !thinking.text.is_empty();
                Box::new(shown.then(|| delta(json!({"reasoning_content": thinking.text}))).into_iter())
            }
            Block::Tool { id, name, .. } => {
                let index = tools;
                tools += 1;
                let open = delta(json!({"tool_calls": [{
                    "index": index, "id": call_id(id, at), "type": "function",
                    "function": {"name": name, "arguments": ""},
                }]}));
                Box::new(std::iter::once(open).chain(spoken.pieces().map(move |piece| {
                    delta(json!({"tool_calls": [{"index": index, "function": {"arguments": piece}}]}))
                })))
            }
        }
    });
    Box::new(std::iter::once(first).chain(blocks).chain(last))
}
