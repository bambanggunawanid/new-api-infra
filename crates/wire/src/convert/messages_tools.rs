use std::collections::HashMap;

use super::messages_request::fault;
use super::{Build, schema, shown, text_of};
use crate::error::{ApiError, Code};
use crate::json::{Kind, Node};

/// A tool of the Messages format.
struct Tool<'a> {
    name: Node<'a>,
    description: Option<Node<'a>>,
    schema: Option<Node<'a>>,
    strict: bool,
    /// The conversation has shown it to the model.
    shown: bool,
}

/// The tools, and which of them the conversation has shown so far.
#[derive(Default)]
pub(super) struct Tools<'a> {
    list: Vec<Tool<'a>>,
    /// Position by name: tools can appear and disappear in the middle of a conversation.
    named: HashMap<String, usize>,
}

impl<'a> Tools<'a> {
    pub fn read(tools: Option<Node<'a>>) -> Result<Self, ApiError> {
        let mut all = Self::default();
        for (index, tool) in tools.into_iter().flat_map(Node::items).enumerate() {
            all.add(tool, false, &format!("tools[{index}]"))?;
        }
        Ok(all)
    }

    /// Adds a tool, or replaces the one with the same name. `now`: it is shown whatever it says about itself.
    pub fn add(&mut self, tool: Node<'a>, now: bool, path: &str) -> Result<(), ApiError> {
        let keys = ["type", "name", "description", "input_schema", "strict", "defer_loading"];
        let [kind, name, description, schema, strict, deferred] = tool.pick(keys, |_, _| {});
        let kind = text_of(kind);
        if !matches!(&*kind, "" | "custom") {
            let text = format!("{}: Input tag '{}' works only with Claude models.", super::dots(path), shown(&kind));
            return Err(ApiError::new(Code::FeatureNotOffered, text).at(format!("{path}.type")));
        }
        let Some(name) = name.filter(|n| n.kind() == Kind::Text) else {
            return fault(&format!("{path}.name"), "Field required");
        };
        let tool = Tool {
            name,
            description: description.filter(|d| d.kind() == Kind::Text),
            schema,
            strict: strict.is_some_and(Node::is_true),
            shown: now || !deferred.is_some_and(Node::is_true),
        };
        let name = text_of(Some(name)).into_owned();
        if let Some(place) = self.named.get(&name).and_then(|at| self.list.get_mut(*at)) {
            *place = tool;
        } else {
            self.named.insert(name, self.list.len());
            self.list.push(tool);
        }
        Ok(())
    }

    pub fn show(&mut self, name: &str, shown: bool) {
        if let Some(tool) = self.named.get(name).and_then(|at| self.list.get_mut(*at)) {
            tool.shown = shown;
        }
    }

    /// Writes `tools`, `tool_choice` and `parallel_tool_calls`.
    pub fn write(&self, out: &mut Build<'_>, choice: Option<Node<'_>>) -> Result<(), ApiError> {
        if !self.list.iter().any(|tool| tool.shown) {
            return Ok(());
        }
        out.key("tools").raw(b"[");
        for tool in self.list.iter().filter(|tool| tool.shown) {
            let out = out.item(br#"{"type":"function""#).key("name").value(tool.name);
            if let Some(text) = tool.description {
                out.key("description").value(text);
            }
            schema(out.key("parameters"), tool.schema);
            // Always said: when it is missing, Responses switches it on and rewrites the schema.
            out.key("strict").raw(if tool.strict { b"true" } else { b"false" }).raw(b"}");
        }
        out.raw(b"]").key("tool_choice");
        match choice.map(|c| c.text("type")).as_deref() {
            None | Some("auto") => out.raw(b"\"auto\""),
            Some("any") => out.raw(b"\"required\""),
            Some("none") => out.raw(b"\"none\""),
            Some("tool") => {
                let Some(name) = choice.and_then(|c| c.get("name")).filter(|n| n.kind() == Kind::Text) else {
                    return fault("tool_choice.name", "Field required");
                };
                out.raw(br#"{"type":"function","name":"#).value(name).raw(b"}")
            }
            Some(_) => return fault("tool_choice.type", "This model takes auto, any, none or tool."),
        };
        if choice.and_then(|c| c.get("disable_parallel_tool_use")).is_some_and(Node::is_true) {
            out.key("parallel_tool_calls").raw(b"false");
        }
        Ok(())
    }
}
