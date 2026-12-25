//! Messages to Responses, for clients of Anthropic's SDK and Claude Code that call an OpenAI model.

use bytes::Bytes;

use super::messages_input::Input;
use super::messages_tools::Tools;
use super::{Build, Converted, Ignored, LEAST_RESPONSES_LIMIT, dots, text_of};
use crate::error::{ApiError, Code};
use crate::json::{Kind, Node};
use crate::scan::Scan;
use crate::splice::Identity;

/// What the catalogue knows about an OpenAI model that matters here.
#[derive(Clone, Copy, Debug)]
pub struct ResponsesModel<'a> {
    /// The name the provider knows it by.
    pub name: &'a str,
    /// Reasoning can be switched off.
    pub effort_none: bool,
}

/// Converts a scanned Messages request.
///
/// Fields without a counterpart are named in [`Converted::ignored`]: they are sent nowhere, so they cannot cost money,
/// and every release of a coding tool brings new ones.
pub fn messages_to_responses(
    body: &Bytes,
    scan: &Scan,
    model: &ResponsesModel<'_>,
    identity: &Identity<'_>,
) -> Result<Converted, ApiError> {
    let mut work = Work::default();
    let mut messages = None;
    let mut system = None;
    for field in scan.fields.iter().filter(|f| f.kind != Kind::Null) {
        let value = Node::within(body, field.value);
        match field.name {
            Some("messages") => messages = Some(value),
            Some("system") => system = Some(value),
            Some(name) => work.field(name, value)?,
            None => work.ignored.add(&String::from_utf8_lossy(field.key.of(body))),
        }
    }
    if scan.limit == Some(0) {
        return fault("max_tokens", "This model cannot warm its cache with an empty answer. Ask for at least 1 token.");
    }

    let ignored = std::mem::take(&mut work.ignored);
    let mut input = Input { out: Build::new(body), tools: Tools::read(work.tools)?, ignored };
    // Standing rules go first as a developer message and not to `instructions`: newer models never cache those.
    input.message("developer", system, "system")?;
    let mut last_is_answer = true;
    for (index, message) in messages.into_iter().flat_map(Node::items).enumerate() {
        last_is_answer = input.turn(message, &format!("messages[{index}]"))?;
    }
    if last_is_answer {
        let text =
            "This model does not support assistant message prefill. The conversation must end with a user message.";
        return fault("messages", text);
    }

    let mut counted = Build::new(body);
    counted.key("input").raw(b"[").append(&input.out).raw(b"]");
    input.tools.write(&mut counted, work.tool_choice)?;
    work.settings(&mut counted, model)?;

    let mut other = Build::new(body);
    other.raw(br#""store":false,"stream":true,"include":["reasoning.encrypted_content"],"service_tier":"default""#);
    other.key("stream_options").raw(br#"{"include_obfuscation":false}"#);
    other.key("safety_identifier").string(identity.end_user);
    other.key("prompt_cache_key").string(identity.cache_key);

    let mut converted = Converted::new(scan, model.name, counted, other, "max_output_tokens");
    converted.least_limit = LEAST_RESPONSES_LIMIT;
    converted.ignored = input.ignored.0;
    Ok(converted)
}

/// An error that begins with the path, as Anthropic's API writes it.
pub(super) fn fault<T>(param: &str, sentence: &str) -> Result<T, ApiError> {
    Err(ApiError::new(Code::FeatureNotOffered, format!("{}: {sentence}", dots(param))).at(param))
}

/// The fields outside the messages.
#[derive(Default)]
struct Work<'a> {
    tools: Option<Node<'a>>,
    tool_choice: Option<Node<'a>>,
    thinking: Option<Node<'a>>,
    effort: Option<Node<'a>>,
    format: Option<Node<'a>>,
    ignored: Ignored,
}

impl<'a> Work<'a> {
    fn field(&mut self, name: &'static str, value: Node<'a>) -> Result<(), ApiError> {
        match name {
            "tools" => self.tools = Some(value),
            "tool_choice" => self.tool_choice = Some(value),
            "thinking" => self.thinking = Some(value),
            "output_config" => {
                for (key, value) in value.members().filter(|(_, v)| !v.is_empty()) {
                    match &*key {
                        "effort" => self.effort = Some(value),
                        "format" => self.format = Some(value),
                        other => self.ignored.add_in("output_config.", other),
                    }
                }
            }
            "output_format" => self.format = Some(value),
            "temperature" | "top_p" if value.f64().is_some_and(|n| (n - 1.0).abs() < f64::EPSILON) => {}
            "temperature" | "top_p" | "top_k" => {
                return fault(name, "This model has a fixed value here. Leave the field out.");
            }
            "stop_sequences" if !value.is_empty() => return fault(name, "This model takes no stop sequences."),
            "context_management" => {
                // Old thinking is cleared by OpenAI itself. Every other edit would change what the model sees.
                let edits = value.get("edits").into_iter().flat_map(Node::items);
                if edits.into_iter().any(|e| !e.text("type").starts_with("clear_thinking")) {
                    return fault(name, "Extra inputs are not permitted. This edit works only with Claude models.");
                }
                self.ignored.add(name);
            }
            "max_tokens" | "model" | "stream" | "stop_sequences" | "service_tier" | "speed" | "inference_geo" => {}
            _ if value.is_empty() => {}
            other => self.ignored.add(other),
        }
        Ok(())
    }

    /// `reasoning` and `text`
    fn settings(&self, out: &mut Build<'_>, model: &ResponsesModel<'_>) -> Result<(), ApiError> {
        let mut effort = self.effort.and_then(Node::str).map(String::from);
        let mut summary = false;
        if let Some(thinking) = self.thinking {
            match &*thinking.text("type") {
                "" | "adaptive" => summary = thinking.text("display") == "summarized",
                "disabled" if model.effort_none => effort = Some("none".to_owned()),
                _ => {
                    return fault(
                        "thinking.type",
                        "This model decides itself how long it thinks. Send \"adaptive\" or nothing.",
                    );
                }
            }
        }
        if effort.is_some() || summary {
            out.key("reasoning").raw(b"{");
            if let Some(effort) = effort {
                out.key("effort").string(&effort);
            }
            if summary {
                out.key("summary").raw(b"\"auto\"");
            }
            out.raw(b"}");
        }
        if let Some(format) = self.format {
            let [kind, schema] = format.pick(["type", "schema"], |_, _| {});
            let Some(schema) = schema.filter(|_| text_of(kind) == "json_schema") else {
                return fault("output_config.format", "This model takes only json_schema with a schema.");
            };
            out.key("text").raw(br#"{"format":{"type":"json_schema","name":"output","strict":true,"schema":"#);
            out.value(schema).raw(b"}}");
        }
        Ok(())
    }
}
