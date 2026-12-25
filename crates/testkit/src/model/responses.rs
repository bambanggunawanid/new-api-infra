//! Answers in the format of OpenAI's responses.

use blance_money::Usage;
use serde_json::{Value, json};

use super::answer::{Block, Message, Missing, Said, Spoken, Stop, ThinkingBlock};
use super::play::Events;
use super::{ApiError, Ask, CREATED};

const SEALED: &str = "reasoning.encrypted_content";

fn usage(usage: &Usage) -> Value {
    let input = usage.total_input();
    json!({
        "input_tokens": input,
        "input_tokens_details": {
            "cached_tokens": usage.read,
            "cache_write_tokens": usage.write_5m + usage.write_1h,
            "cache_write_tokens_details": {"ttl_30m_tokens": usage.write_5m, "ttl_12h_tokens": usage.write_1h},
        },
        "output_tokens": usage.output,
        "output_tokens_details": {"reasoning_tokens": usage.thinking},
        "total_tokens": input + usage.output,
    })
}

/// The `response` object. It repeats the instructions and tools of the request, as the real one does.
fn shell(message: &Message, ask: &Ask, id: &str) -> Value {
    let asked = |name: &str, otherwise: Value| match ask.body.get(name) {
        Some(value) if !value.is_null() => value.clone(),
        _ => otherwise,
    };
    json!({
        "id": format!("resp_{id}"), "object": "response", "created_at": CREATED, "status": "in_progress",
        "background": false, "error": null, "incomplete_details": null,
        "instructions": asked("instructions", Value::Null),
        "max_output_tokens": asked("max_output_tokens", Value::Null),
        "model": message.model.as_deref().unwrap_or(&ask.model), "output": [],
        "parallel_tool_calls": asked("parallel_tool_calls", json!(true)), "previous_response_id": null,
        "reasoning": asked("reasoning", json!({"effort": "medium", "summary": null})),
        "service_tier": "default", "store": asked("store", json!(true)),
        "text": asked("text", json!({"format": {"type": "text"}})),
        "tool_choice": asked("tool_choice", json!("auto")), "tools": asked("tools", json!([])),
        "truncation": asked("truncation", json!("disabled")), "usage": null,
        "user": asked("user", Value::Null), "metadata": asked("metadata", json!({})),
    })
}

fn seal(thinking: &ThinkingBlock) -> String {
    "gAAAAABmock".chars().cycle().take(thinking.sealed_bytes).collect()
}

fn text_part(text: &str) -> Value {
    json!({"type": "output_text", "text": text, "annotations": [], "logprobs": []})
}

/// How a request has offered a tool. A model answers with the same kind of call.
#[derive(Clone, Default)]
struct Offer {
    /// `custom`: the input is free text and not JSON.
    is_custom: bool,
    namespace: Option<String>,
}

/// Looks for the tool in `tools`, in the namespaces there, and in the items that bring more tools.
fn offer(ask: &Ask, name: &str) -> Offer {
    let lists = ask.body["input"].as_array().into_iter().flatten().map(|item| &item["tools"]);
    std::iter::once(&ask.body["tools"]).chain(lists).find_map(|tools| find(tools, name, None)).unwrap_or_default()
}

fn find(tools: &Value, name: &str, namespace: Option<&str>) -> Option<Offer> {
    tools.as_array()?.iter().find_map(|tool| match tool["type"].as_str() {
        Some("namespace") => find(&tool["tools"], name, tool["name"].as_str()),
        kind => (tool["name"] == name)
            .then(|| Offer { is_custom: kind == Some("custom"), namespace: namespace.map(str::to_owned) }),
    })
}

/// An output item as it stands at its beginning or at its end.
fn item(spoken: &Spoken, ask: &Ask, at: usize, sealed: bool, done: bool) -> Value {
    let status = if done { "completed" } else { "in_progress" };
    match &spoken.block {
        Block::Text { .. } => {
            let content = if done { vec![text_part(&spoken.whole())] } else { Vec::new() };
            json!({"type": "message", "id": item_id(spoken, ask, at), "status": status, "role": "assistant", "content": content})
        }
        Block::Thinking(thinking) => {
            let mut item = json!({"type": "reasoning", "id": item_id(spoken, ask, at), "summary": []});
            if sealed && done {
                item["encrypted_content"] = seal(thinking).into();
            }
            item
        }
        Block::Tool { id, name, .. } => {
            let words = if done { spoken.whole() } else { String::new() };
            let offer = offer(ask, name);
            let (kind, field) =
                if offer.is_custom { ("custom_tool_call", "input") } else { ("function_call", "arguments") };
            let mut item = json!({
                "type": kind, "id": item_id(spoken, ask, at), "status": status, "call_id": id, "name": name,
                field: words,
            });
            if let Some(namespace) = offer.namespace {
                item["namespace"] = namespace.into();
            }
            item
        }
    }
}

fn item_id(spoken: &Spoken, ask: &Ask, at: usize) -> String {
    let kind = match &spoken.block {
        Block::Text { .. } => "msg",
        Block::Thinking(_) => "rs",
        Block::Tool { name, .. } if offer(ask, name).is_custom => "ctc",
        Block::Tool { .. } => "fc",
    };
    format!("{kind}_mock{at:020}")
}

/// The finished `response` object, and the name of the event that carries it.
fn finished(message: &Message, ask: &Ask, id: &str, said: &Said) -> (&'static str, Value) {
    let sealed = ask.includes(SEALED);
    let mut out = shell(message, ask, id);
    out["output"] = said.blocks.iter().enumerate().map(|(at, spoken)| item(spoken, ask, at, sealed, true)).collect();
    let cut = match said.stop {
        Stop::Done | Stop::Sequence(_) => None,
        Stop::Limit => Some("max_output_tokens"),
        Stop::ContextFull => Some("max_input_tokens"),
        Stop::Refused(_) => Some("content_filter"),
    };
    let event = if let Some(why) = cut {
        out["status"] = "incomplete".into();
        out["incomplete_details"] = json!({"reason": why});
        "response.incomplete"
    } else {
        out["status"] = "completed".into();
        "response.completed"
    };
    if message.missing == Missing::Nothing {
        out["usage"] = usage(&said.usage);
    }
    if message.final_padding > 0 {
        out["instructions"] = "x".repeat(message.final_padding).into();
    }
    (event, out)
}

/// The answer as one JSON object.
pub(super) fn whole(message: &Message, ask: &Ask, id: &str) -> Value {
    finished(message, ask, id, &message.within(ask.limit())).1
}

fn event(data: &Value, number: usize) -> String {
    let mut out = json!({"type": data["type"], "sequence_number": number});
    if let (Some(out), Some(data)) = (out.as_object_mut(), data.as_object()) {
        out.extend(data.iter().filter(|(key, _)| *key != "type").map(|(key, value)| (key.clone(), value.clone())));
    }
    format!("event: {}\ndata: {out}\n\n", data["type"].as_str().unwrap_or_default())
}

/// The event that ends a stream with an error.
pub(super) fn error_event(message: &Message, ask: &Ask, id: &str, error: &ApiError, number: usize) -> String {
    let code = error.code.as_deref().unwrap_or("server_error");
    if error.bare_event {
        let data = json!({"type": "error", "code": code, "message": error.message, "param": error.param});
        return event(&data, number);
    }
    let mut response = shell(message, ask, id);
    response["status"] = "failed".into();
    response["error"] = json!({"code": code, "message": error.message});
    event(&json!({"type": "response.failed", "response": response}), number)
}

/// The answer as a stream.
pub(super) fn events(message: &Message, ask: &Ask, id: &str) -> Events {
    let said = message.within(ask.limit());
    let sealed = ask.includes(SEALED);
    let hides_length = ask.stream_option("include_obfuscation") != Some(false);
    let open = shell(message, ask, id);
    let first = [
        json!({"type": "response.created", "response": open}),
        json!({"type": "response.in_progress", "response": open}),
    ];
    let (name, end) = finished(message, ask, id, &said);
    let last = json!({"type": name, "response": end});
    let asked = ask.clone();
    let items =
        said.blocks.into_iter().enumerate().flat_map(move |(at, spoken)| item_events(at, &spoken, &asked, sealed));
    let all = first.into_iter().chain(items).chain(std::iter::once(last));
    Box::new(all.enumerate().map(move |(number, mut data)| {
        if hides_length && data.get("delta").is_some() {
            data["obfuscation"] = "aB3dE5fG".into();
        }
        event(&data, number)
    }))
}

fn item_events(at: usize, spoken: &Spoken, ask: &Ask, sealed: bool) -> Box<dyn Iterator<Item = Value> + Send> {
    let id = item_id(spoken, ask, at);
    let open =
        json!({"type": "response.output_item.added", "output_index": at, "item": item(spoken, ask, at, sealed, false)});
    let done =
        json!({"type": "response.output_item.done", "output_index": at, "item": item(spoken, ask, at, sealed, true)});
    match &spoken.block {
        Block::Text { .. } => {
            let part = move |name: &str, more: &[(&str, Value)]| {
                let mut out = json!({"type": name, "item_id": id, "output_index": at, "content_index": 0});
                for (key, value) in more {
                    out[*key] = value.clone();
                }
                out
            };
            let text = spoken.whole();
            let none = json!([]);
            let before = part("response.content_part.added", &[("part", text_part(""))]);
            let after = [
                part("response.output_text.done", &[("text", json!(text)), ("logprobs", none.clone())]),
                part("response.content_part.done", &[("part", text_part(&text))]),
                done,
            ];
            let deltas = spoken.pieces().map(move |piece| {
                part("response.output_text.delta", &[("delta", json!(piece)), ("logprobs", none.clone())])
            });
            Box::new([open, before].into_iter().chain(deltas).chain(after))
        }
        Block::Thinking(_) => Box::new([open, done].into_iter()),
        Block::Tool { name, .. } => {
            let (name, field) = if offer(ask, name).is_custom {
                ("response.custom_tool_call_input", "input")
            } else {
                ("response.function_call_arguments", "arguments")
            };
            let whole = json!({
                "type": format!("{name}.done"), "item_id": id, "output_index": at, field: spoken.whole(),
            });
            let deltas = spoken.pieces().map(move |piece| {
                json!({"type": format!("{name}.delta"), "item_id": id, "output_index": at, "delta": piece})
            });
            Box::new(std::iter::once(open).chain(deltas).chain([whole, done]))
        }
    }
}
