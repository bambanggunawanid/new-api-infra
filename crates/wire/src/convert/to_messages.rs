use blance_money::Usage;
use serde_json::{Value, json};

use super::step::{Step, Stop, Writer};
use crate::json::{Kind, Node, escape_into, push};
use crate::usage::messages_usage;

const fn stop_reason(stop: Stop) -> &'static str {
    match stop {
        Stop::Done => "end_turn",
        Stop::Tool => "tool_use",
        Stop::Limit => "max_tokens",
        Stop::Refusal => "refusal",
    }
}

fn stop_details(stop: Stop, explanation: Option<&str>) -> Value {
    if stop == Stop::Refusal {
        json!({"type": "refusal", "category": null, "explanation": explanation})
    } else {
        Value::Null
    }
}

/// The message of `message_start`, which is also a whole message without its content.
fn message(id: &str, model: &str, usage: &Usage) -> Value {
    json!({
        "id": format!("msg_{id}"),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": [],
        "stop_reason": null,
        "stop_sequence": null,
        "stop_details": null,
        "usage": messages_usage(usage),
    })
}

/// Writes the frames of a Messages stream. It holds no text.
pub(super) struct Frames {
    pub out: Vec<u8>,
    model: String,
    index: u64,
    open: bool,
}

impl Frames {
    pub const fn new(model: String) -> Self {
        Self { out: Vec::new(), model, index: 0, open: false }
    }

    /// Clients of this format ignore events without a name.
    fn event(&mut self, name: &str, event: &Value) {
        self.out.extend_from_slice(format!("event: {name}\ndata: {event}\n\n").as_bytes());
    }

    fn start(&mut self, block: &Value) {
        self.end();
        self.open = true;
        let event = json!({"type": "content_block_start", "index": self.index, "content_block": block});
        self.event("content_block_start", &event);
    }

    fn end(&mut self) {
        if std::mem::take(&mut self.open) {
            self.event("content_block_stop", &json!({"type": "content_block_stop", "index": self.index}));
            self.index += 1;
        }
    }

    fn delta(&mut self, delta: &Value) {
        if self.open {
            let event = json!({"type": "content_block_delta", "index": self.index, "delta": delta});
            self.event("content_block_delta", &event);
        }
    }
}

impl Writer for Frames {
    fn step(&mut self, step: Step<'_>, usage: &Usage) {
        match step {
            Step::Start { id } => {
                // OpenAI counts at the end, so the numbers follow in `message_delta`.
                let event = json!({"type": "message_start", "message": message(id, &self.model, &Usage::default())});
                self.event("message_start", &event);
            }
            Step::TextStart => self.start(&json!({"type": "text", "text": ""})),
            Step::ThinkingStart => self.start(&json!({"type": "thinking", "thinking": "", "signature": ""})),
            Step::ToolStart { id, name } => {
                self.start(&json!({"type": "tool_use", "id": id, "name": name, "input": {}}));
            }
            Step::Text(text) | Step::Refusal(text) if !text.is_empty() => {
                self.delta(&json!({"type": "text_delta", "text": text}));
            }
            Step::Thinking(text) if !text.is_empty() => {
                self.delta(&json!({"type": "thinking_delta", "thinking": text}));
            }
            Step::Signature(signature) if !signature.is_empty() => {
                self.delta(&json!({"type": "signature_delta", "signature": signature}));
            }
            Step::Arguments(piece) if !piece.is_empty() => {
                self.delta(&json!({"type": "input_json_delta", "partial_json": piece}));
            }
            Step::BlockEnd => self.end(),
            Step::Stop { stop, explanation } => {
                self.end();
                let delta = json!({
                    "stop_reason": stop_reason(stop),
                    "stop_sequence": null,
                    "stop_details": stop_details(stop, explanation),
                });
                let event = json!({"type": "message_delta", "delta": delta, "usage": messages_usage(usage)});
                self.event("message_delta", &event);
            }
            Step::End => self.event("message_stop", &json!({"type": "message_stop"})),
            _ => {}
        }
    }
}

/// Collects a whole message.
pub(super) struct Whole {
    model: String,
    id: String,
    /// The finished blocks as JSON.
    content: Vec<u8>,
    block: Option<Block>,
    stop: Stop,
    explanation: Option<String>,
    /// Bytes collected so far.
    pub size: usize,
    pub body: Option<String>,
}

enum Block {
    Text(String),
    Thinking { text: String, signature: String },
    Tool { id: String, name: String, input: String },
}

impl Whole {
    pub const fn new(model: String) -> Self {
        Self {
            model,
            id: String::new(),
            content: Vec::new(),
            block: None,
            stop: Stop::Done,
            explanation: None,
            size: 0,
            body: None,
        }
    }

    fn end_block(&mut self) {
        let Some(block) = self.block.take() else { return };
        if !self.content.is_empty() {
            self.content.push(b',');
        }
        let mut write = |parts: &[(&str, &str)]| {
            for (before, text) in parts {
                self.content.extend_from_slice(before.as_bytes());
                escape_into(&mut self.content, text);
            }
        };
        match &block {
            Block::Text(text) => write(&[("{\"type\":\"text\",\"text\":\"", text), ("\"}", "")]),
            Block::Thinking { text, signature } => write(&[
                ("{\"type\":\"thinking\",\"thinking\":\"", text),
                ("\",\"signature\":\"", signature),
                ("\"}", ""),
            ]),
            Block::Tool { id, name, input } => {
                write(&[("{\"type\":\"tool_use\",\"id\":\"", id), ("\",\"name\":\"", name), ("\",\"input\":", "")]);
                // Kept as the text the model wrote. When the limit cut it off, there is no object to give.
                self.content.extend_from_slice(if is_object(input) { input.as_bytes() } else { b"{}" });
                self.content.push(b'}');
            }
        }
    }

    fn finish(&mut self, usage: &Usage) {
        self.end_block();
        let mut message = message(&self.id, &self.model, usage);
        message["stop_reason"] = stop_reason(self.stop).into();
        message["stop_details"] = stop_details(self.stop, self.explanation.as_deref());
        let content = String::from_utf8_lossy(&self.content);
        // The first `[]` is the empty content: nothing before it can hold brackets outside an escaped string.
        let text = message.to_string();
        let place = "\"content\":[]";
        self.body = text.find(place).map(|at| {
            let (before, after) = text.split_at(at);
            format!("{before}\"content\":[{content}]{}", &after[place.len()..])
        });
    }
}

/// Whether the text is a complete JSON object. A model may nest deeper than a request may.
fn is_object(text: &str) -> bool {
    match Node::parse(text.as_bytes()) {
        Ok(node) => node.kind() == Kind::Object,
        Err(broken) => broken.deep && text.trim_start().starts_with('{') && push::is_complete(text.as_bytes()),
    }
}

impl Writer for Whole {
    fn step(&mut self, step: Step<'_>, usage: &Usage) {
        let mut add = |place: &mut String, text: &str| {
            self.size += text.len();
            place.push_str(text);
        };
        match (step, &mut self.block) {
            (Step::Start { id }, _) => id.clone_into(&mut self.id),
            (Step::TextStart, _) => {
                self.end_block();
                self.block = Some(Block::Text(String::new()));
            }
            (Step::ThinkingStart, _) => {
                self.end_block();
                self.block = Some(Block::Thinking { text: String::new(), signature: String::new() });
            }
            (Step::ToolStart { id, name }, _) => {
                self.size += id.len() + name.len() + 100;
                self.end_block();
                self.block = Some(Block::Tool { id: id.to_owned(), name: name.to_owned(), input: String::new() });
            }
            (Step::Text(piece) | Step::Refusal(piece), Some(Block::Text(text))) => add(text, piece),
            (Step::Thinking(piece), Some(Block::Thinking { text, .. })) => add(text, piece),
            (Step::Signature(piece), Some(Block::Thinking { signature, .. })) => add(signature, piece),
            (Step::Arguments(piece), Some(Block::Tool { input, .. })) => add(input, piece),
            (Step::BlockEnd, _) => self.end_block(),
            (Step::Stop { stop, explanation }, _) => {
                self.stop = stop;
                self.explanation = explanation.map(str::to_owned);
            }
            (Step::End, _) => self.finish(usage),
            _ => {}
        }
    }
}
