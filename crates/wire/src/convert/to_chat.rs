use blance_money::Usage;
use serde_json::{Value, json};

use super::step::{Step, Stop, Writer};
use crate::usage::chat_usage;

/// What every chunk and the whole answer repeat.
#[derive(Clone, Debug, Default)]
pub(super) struct Head {
    pub id: String,
    pub model: String,
    pub created: u64,
}

const DECLINED: &str = "The model declined this request.";

const fn finish_reason(stop: Stop) -> &'static str {
    match stop {
        Stop::Done => "stop",
        Stop::Tool => "tool_calls",
        Stop::Limit => "length",
        Stop::Refusal => "content_filter",
    }
}

/// Writes the frames of a Chat stream. It holds no text.
pub(super) struct Frames {
    pub out: Vec<u8>,
    head: Head,
    include_usage: bool,
    tools: u64,
    /// The open block is a tool, and whether any of its input came.
    tool: Option<bool>,
}

impl Frames {
    pub const fn new(head: Head, include_usage: bool) -> Self {
        Self { out: Vec::new(), head, include_usage, tools: 0, tool: None }
    }

    fn write(&mut self, choices: &Value, usage: Option<Value>) {
        let mut chunk = json!({
            "id": self.head.id,
            "object": "chat.completion.chunk",
            "created": self.head.created,
            "model": self.head.model,
            "service_tier": "default",
            "system_fingerprint": null,
            "choices": choices,
        });
        if self.include_usage {
            chunk["usage"] = usage.unwrap_or_default();
        }
        self.out.extend_from_slice(format!("data: {chunk}\n\n").as_bytes());
    }

    fn delta(&mut self, delta: &Value, finish: Option<&str>) {
        self.write(&json!([{"index": 0, "delta": delta, "logprobs": null, "finish_reason": finish}]), None);
    }

    fn arguments(&mut self, piece: &str) {
        let index = self.tools.saturating_sub(1);
        self.delta(&json!({"tool_calls": [{"index": index, "function": {"arguments": piece}}]}), None);
    }
}

impl Writer for Frames {
    fn step(&mut self, step: Step<'_>, usage: &Usage) {
        match step {
            Step::Start { id } => {
                self.head.id = format!("chatcmpl-{id}");
                self.delta(&json!({"role": "assistant", "content": "", "refusal": null}), None);
            }
            Step::Text(text) if !text.is_empty() => self.delta(&json!({"content": text}), None),
            Step::Refusal(text) if !text.is_empty() => self.delta(&json!({"refusal": text}), None),
            // Chat has no field for thinking. A comment keeps the connection awake.
            Step::Thinking(_) | Step::Alive => self.out.extend_from_slice(b": thinking\n\n"),
            Step::ToolStart { id, name } => {
                let index = self.tools;
                self.tools += 1;
                self.tool = Some(false);
                let call =
                    json!({"index": index, "id": id, "type": "function", "function": {"name": name, "arguments": ""}});
                self.delta(&json!({"tool_calls": [call]}), None);
            }
            Step::Arguments(piece) if self.tool.is_some() && !piece.is_empty() => {
                self.tool = Some(true);
                self.arguments(piece);
            }
            Step::BlockEnd => {
                // A call without input sends nothing at all, but clients read the text as JSON.
                if self.tool.take() == Some(false) {
                    self.arguments("{}");
                }
            }
            Step::Stop { stop, explanation } => {
                if stop == Stop::Refusal {
                    self.delta(&json!({"refusal": explanation.unwrap_or(DECLINED)}), None);
                }
                self.delta(&json!({}), Some(finish_reason(stop)));
            }
            Step::End => {
                if self.include_usage {
                    self.write(&json!([]), Some(chat_usage(usage)));
                }
                self.out.extend_from_slice(b"data: [DONE]\n\n");
            }
            _ => {}
        }
    }
}

/// Collects a whole Chat answer.
pub(super) struct Whole {
    head: Head,
    text: String,
    refusal: Option<String>,
    calls: Vec<Value>,
    call: Option<(String, String, String)>,
    stop: Stop,
    /// Bytes collected so far.
    pub size: usize,
    pub body: Option<String>,
}

impl Whole {
    pub fn new(head: Head) -> Self {
        Self {
            head,
            text: String::new(),
            refusal: None,
            calls: Vec::new(),
            call: None,
            stop: Stop::Done,
            size: 0,
            body: None,
        }
    }

    fn finish(&mut self, usage: &Usage) {
        let mut message = json!({"role": "assistant", "content": null, "refusal": self.refusal, "annotations": []});
        if !self.text.is_empty() {
            message["content"] = Value::from(std::mem::take(&mut self.text));
        }
        if !self.calls.is_empty() {
            message["tool_calls"] = Value::from(std::mem::take(&mut self.calls));
        }
        let choice =
            json!({"index": 0, "message": message, "logprobs": null, "finish_reason": finish_reason(self.stop)});
        let body = json!({
            "id": self.head.id,
            "object": "chat.completion",
            "created": self.head.created,
            "model": self.head.model,
            "choices": [choice],
            "usage": chat_usage(usage),
            "service_tier": "default",
            "system_fingerprint": null,
        });
        self.body = Some(body.to_string());
    }
}

impl Writer for Whole {
    fn step(&mut self, step: Step<'_>, usage: &Usage) {
        match step {
            Step::Start { id } => self.head.id = format!("chatcmpl-{id}"),
            Step::Text(text) => {
                self.size += text.len();
                self.text.push_str(text);
            }
            Step::Refusal(text) => {
                self.size += text.len();
                self.refusal.get_or_insert_default().push_str(text);
            }
            Step::ToolStart { id, name } => self.call = Some((id.to_owned(), name.to_owned(), String::new())),
            Step::Arguments(piece) => {
                if let Some((_, _, arguments)) = &mut self.call {
                    self.size += piece.len();
                    arguments.push_str(piece);
                }
            }
            Step::BlockEnd => {
                if let Some((id, name, mut arguments)) = self.call.take() {
                    self.size += id.len() + name.len() + 100;
                    if arguments.is_empty() {
                        arguments.push_str("{}");
                    }
                    let function = json!({"name": name, "arguments": arguments});
                    self.calls.push(json!({"id": id, "type": "function", "function": function}));
                }
            }
            Step::Stop { stop, explanation } => {
                self.stop = stop;
                if stop == Stop::Refusal && self.refusal.is_none() {
                    self.refusal = Some(explanation.unwrap_or(DECLINED).to_owned());
                }
            }
            Step::End => self.finish(usage),
            Step::TextStart | Step::ThinkingStart | Step::Thinking(_) | Step::Signature(_) | Step::Alive => {}
        }
    }
}
