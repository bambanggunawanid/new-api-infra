//! Chat Completions to Messages, for clients of OpenAI's SDK that call Claude.

use blance_money::CacheAsk;
use bytes::Bytes;

use super::chat_talk::Talk;
use super::{Build, Converted, Ignored, not_offered, only, schema, text_of, wrong};
use crate::bound;
use crate::error::ApiError;
use crate::json::{Kind, Node};
use crate::scan::Scan;

/// What the catalogue knows about a Claude model that matters here.
#[derive(Clone, Copy, Debug)]
pub struct ClaudeModel<'a> {
    /// The name the provider knows it by.
    pub name: &'a str,
    /// Takes `tool_choice` `any` and `tool`.
    pub forced_tools: bool,
    /// Takes system messages in the middle of a conversation.
    pub mid_system: bool,
    /// Takes `temperature` and `top_p`.
    pub sampling: bool,
    /// Thinking can be switched off.
    pub thinking_off: bool,
    /// The feature `chat_cache`: long conversations get a cache marker, because Chat clients cannot ask for one.
    pub chat_cache: bool,
}

/// Conversations with fewer tokens get no cache marker of ours: most models would not store them.
const WORTH_CACHING: u64 = 4_096;

/// Converts a scanned Chat request. `end_user` goes to `metadata.user_id`.
pub fn chat_to_messages(
    body: &Bytes,
    scan: &Scan,
    model: &ClaudeModel<'_>,
    end_user: &str,
) -> Result<Converted, ApiError> {
    let mut work = Work {
        model,
        counted: Build::new(body),
        other: Build::new(body),
        effort: None,
        format: None,
        tools: 0,
        choice: None,
        serial: false,
        ignored: Ignored::default(),
        old_version: false,
    };
    work.other.key("stream").raw(b"true").key("metadata").raw(b"{\"user_id\":").string(end_user).raw(b"}");
    let mut messages = None;
    for field in scan.fields.iter().filter(|f| f.kind != Kind::Null) {
        let value = Node::within(body, field.value);
        match field.name {
            Some("messages") => messages = Some(value),
            Some(name) => work.field(name, value)?,
            None => {}
        }
    }
    if scan.limit == Some(0) {
        return wrong("max_completion_tokens", "Must be at least 1.");
    }
    work.tool_choice()?;
    work.output_config();
    let talk = Talk::read(body, messages, model, &mut work.ignored)?;
    if !talk.system.is_empty() {
        work.counted.key("system").raw(b"[").append(&talk.system).raw(b"]");
    }
    work.counted.key("messages").raw(b"[").append(&talk.messages).raw(b"]");
    let cached = model.chat_cache && talk.has_answer && bound::own_text(scan) >= WORTH_CACHING;
    if cached {
        work.counted.key("cache_control").raw(br#"{"type":"ephemeral"}"#);
    }
    let mut converted = Converted::new(scan, model.name, work.counted, work.other, "max_tokens");
    converted.ignored = work.ignored.0;
    converted.cache = if cached { CacheAsk::Minutes5 } else { CacheAsk::None };
    converted.anthropic_version = work.old_version.then_some("2023-06-01");
    Ok(converted)
}

/// The fields outside the messages.
struct Work<'a, 'm> {
    model: &'m ClaudeModel<'m>,
    counted: Build<'a>,
    other: Build<'a>,
    effort: Option<String>,
    format: Option<Node<'a>>,
    tools: usize,
    choice: Option<Node<'a>>,
    serial: bool,
    ignored: Ignored,
    old_version: bool,
}

impl<'a> Work<'a, '_> {
    fn field(&mut self, name: &'static str, value: Node<'a>) -> Result<(), ApiError> {
        let zero = value.f64() == Some(0.0);
        match name {
            "tools" => self.tools(value)?,
            "tool_choice" => self.choice = Some(value),
            "parallel_tool_calls" => self.serial = value.kind() == Kind::False,
            "response_format" => self.response_format(value)?,
            "reasoning_effort" => self.reasoning(value)?,
            "temperature" | "top_p" => self.sampling(name, value)?,
            "stop" => self.stop(value)?,
            "user"
            | "safety_identifier"
            | "prompt_cache_key"
            | "prompt_cache_options"
            | "prompt_cache_retention"
            | "metadata" => {
                if !value.is_empty() {
                    self.ignored.add(name);
                }
            }
            "store" if value.is_true() => self.ignored.add(name),
            "logprobs" if value.kind() != Kind::False => return no_counterpart(name),
            "frequency_penalty" | "presence_penalty" if !zero => return no_counterpart(name),
            "logit_bias" if !value.is_empty() => return no_counterpart(name),
            "seed" | "top_logprobs" | "verbosity" => return no_counterpart(name),
            _ => {}
        }
        Ok(())
    }

    fn sampling(&mut self, name: &'static str, value: Node<'_>) -> Result<(), ApiError> {
        let number = value.f64();
        // The usual value: nothing to say.
        if number.is_some_and(|n| (n - 1.0).abs() < f64::EPSILON) {
            return Ok(());
        }
        if !self.model.sampling {
            return not_offered(name, format!("This model has a fixed {name}. Leave the field out."));
        }
        if !number.is_some_and(|n| (0.0..=1.0).contains(&n)) {
            return wrong(name, "Claude models take a number from 0 to 1.");
        }
        self.other.key(name).value(value);
        self.old_version = true;
        Ok(())
    }

    fn stop(&mut self, value: Node<'_>) -> Result<(), ApiError> {
        let list: Vec<Node<'_>> = if value.kind() == Kind::Array { value.items().collect() } else { vec![value] };
        if list.is_empty() {
            return Ok(());
        }
        if list.iter().any(|text| text.str().is_none_or(|t| t.trim().is_empty())) {
            return wrong("stop", "Claude models need stop texts with at least one character that is not white space.");
        }
        self.other.key("stop_sequences").raw(b"[");
        for text in list {
            self.other.item(b"").value(text);
        }
        self.other.raw(b"]");
        Ok(())
    }

    fn reasoning(&mut self, value: Node<'_>) -> Result<(), ApiError> {
        match value.str().as_deref() {
            Some("none") if self.model.thinking_off => {
                self.counted.key("thinking").raw(br#"{"type":"disabled"}"#);
            }
            Some(effort @ ("low" | "medium" | "high" | "xhigh" | "max")) => self.effort = Some(effort.to_owned()),
            _ => {
                return not_offered("reasoning_effort", "This model takes low, medium, high, xhigh or max.");
            }
        }
        Ok(())
    }

    fn response_format(&mut self, value: Node<'a>) -> Result<(), ApiError> {
        const NAME: &str = "response_format";
        let [kind, spec] = value.pick(["type", "json_schema"], |_, _| {});
        match &*text_of(kind) {
            "text" => {}
            "json_schema" => {
                let [strict, schema] = spec.map(|s| s.pick(["strict", "schema"], |_, _| {})).unwrap_or_default();
                let schema = schema.filter(|s| s.kind() == Kind::Object);
                if !strict.is_some_and(Node::is_true) || schema.is_none() {
                    return not_offered(NAME, "Claude models need json_schema with \"strict\": true and a schema.");
                }
                self.format = schema;
            }
            _ => {
                let text =
                    "Claude models take text or json_schema. For json_object send a schema with \"strict\": true.";
                return not_offered(NAME, text);
            }
        }
        Ok(())
    }

    fn output_config(&mut self) {
        if self.effort.is_none() && self.format.is_none() {
            return;
        }
        let out = self.counted.key("output_config").raw(b"{");
        if let Some(effort) = &self.effort {
            out.key("effort").string(effort);
        }
        if let Some(schema) = self.format {
            out.key("format").raw(br#"{"type":"json_schema","schema":"#).value(schema).raw(b"}");
        }
        out.raw(b"}");
    }

    fn tools(&mut self, value: Node<'_>) -> Result<(), ApiError> {
        if value.is_empty() {
            return Ok(());
        }
        self.counted.key("tools").raw(b"[");
        for (index, tool) in value.items().enumerate() {
            let path = format!("tools[{index}]");
            if tool.text("type") != "function" {
                return not_offered(&format!("{path}.type"), "Claude models take only tools of the type function.");
            }
            let [_, function] = only(tool, ["type", "function"], &path)?;
            let path = format!("{path}.function");
            let Some(function) = function else { return wrong(&path, "The function is missing.") };
            let keys = ["name", "description", "parameters", "strict"];
            let [name, description, parameters, strict] = only(function, keys, &path)?;
            let Some(name) = name.filter(|n| n.kind() == Kind::Text) else {
                return wrong(&format!("{path}.name"), "The name is missing.");
            };
            let out = self.counted.item(b"{").key("name").value(name);
            if let Some(text) = description.filter(|d| d.kind() == Kind::Text) {
                out.key("description").value(text);
            }
            schema(out.key("input_schema"), parameters);
            if strict.is_some_and(Node::is_true) {
                out.key("strict").raw(b"true");
            }
            out.raw(b"}");
            self.tools += 1;
        }
        self.counted.raw(b"]");
        Ok(())
    }

    fn tool_choice(&mut self) -> Result<(), ApiError> {
        const NAME: &str = "tool_choice";
        let mut forced = None;
        let choice = match self.choice {
            None => "auto",
            Some(node) => match (node.str().as_deref(), &*node.text("type")) {
                (Some("auto"), _) => "auto",
                (Some("none"), _) => "none",
                (Some("required"), _) => "any",
                (None, "function") => {
                    forced = node.get("function").and_then(|f| f.get("name")).filter(|n| n.kind() == Kind::Text);
                    if forced.is_none() {
                        return wrong("tool_choice.function.name", "The name is missing.");
                    }
                    "tool"
                }
                _ => return not_offered(NAME, "Claude models take auto, none, required or one function."),
            },
        };
        let must = matches!(choice, "any" | "tool");
        if self.tools == 0 {
            return if must { wrong(NAME, "A tool can be required only when tools are sent.") } else { Ok(()) };
        }
        if must && !self.model.forced_tools {
            return not_offered(NAME, "This model cannot be forced to use a tool. Send auto.");
        }
        let serial = self.serial && choice != "none";
        if choice == "auto" && !serial {
            return Ok(());
        }
        let out = self.counted.key(NAME).raw(b"{").key("type").string(choice);
        if let Some(name) = forced {
            out.key("name").value(name);
        }
        if serial {
            out.key("disable_parallel_tool_use").raw(b"true");
        }
        out.raw(b"}");
        Ok(())
    }
}

fn no_counterpart(name: &str) -> Result<(), ApiError> {
    not_offered(name, format!("Claude models have nothing like '{name}'. Leave the field out."))
}
