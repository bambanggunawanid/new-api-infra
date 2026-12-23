use std::borrow::Cow;

use bytes::Bytes;

use super::build::Picture;
use super::chat_request::ClaudeModel;
use super::{Build, Ignored, data_url, is_picture, not_offered, only, safe_id, shown, text_of, wrong};
use crate::error::ApiError;
use crate::json::{Kind, Node};

const NO_ASSISTANT: &str = "Claude models need the last message to come from the user or a tool.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    System,
    User,
    /// Speaks in the turn of the user.
    Tool,
    Assistant,
}

impl Role {
    const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User | Self::Tool => "user",
            Self::Assistant => "assistant",
        }
    }

    fn of(message: Node<'_>) -> Option<Self> {
        match &*message.text("role") {
            "system" | "developer" => Some(Self::System),
            "user" => Some(Self::User),
            "tool" => Some(Self::Tool),
            "assistant" => Some(Self::Assistant),
            _ => None,
        }
    }
}

/// The conversation. Messages of one role that follow each other become one turn.
pub(super) struct Talk<'a> {
    source: &'a Bytes,
    pub system: Build<'a>,
    pub messages: Build<'a>,
    turn: Option<Turn<'a>>,
    last_role: Option<Role>,
    /// The model has answered at least once.
    pub has_answer: bool,
}

/// The turn that is being written. Results of tools have to stand before everything else.
struct Turn<'a> {
    role: Role,
    results: Build<'a>,
    parts: Build<'a>,
}

impl<'a> Talk<'a> {
    pub fn read(
        source: &'a Bytes,
        messages: Option<Node<'a>>,
        model: &ClaudeModel<'_>,
        ignored: &mut Ignored,
    ) -> Result<Self, ApiError> {
        let (system, messages_out) = (Build::new(source), Build::new(source));
        let mut talk = Self { source, system, messages: messages_out, turn: None, last_role: None, has_answer: false };
        let list = || messages.into_iter().flat_map(Node::items);
        let roles: Vec<_> = list().map(Role::of).collect();
        let before_answer = before_answer(&roles);
        for (index, ((message, role), before_answer)) in list().zip(roles).zip(before_answer).enumerate() {
            let path = format!("messages[{index}]");
            let Some(role) = role else {
                return not_offered(
                    &format!("{path}.role"),
                    "The role must be system, developer, user, assistant or tool.",
                );
            };
            match role {
                Role::System => {
                    // In the middle it may stand only after the user and before an answer or the end.
                    let after_user = matches!(talk.last_role, Some(Role::User | Role::System));
                    let in_place = model.mid_system && after_user && before_answer;
                    talk.system_message(message, &path, in_place, ignored)?;
                }
                Role::Tool => talk.tool_message(message, &path, ignored)?,
                Role::User => talk.user_message(message, &path, ignored)?,
                Role::Assistant => talk.assistant_message(message, &path, ignored)?,
            }
        }
        talk.end_turn();
        match talk.last_role {
            None => wrong("messages", "The conversation needs at least one message with content."),
            Some(Role::Assistant) => wrong("messages", NO_ASSISTANT),
            _ => Ok(talk),
        }
    }

    fn end_turn(&mut self) {
        let Some(turn) = self.turn.take() else { return };
        let out = self.messages.item(b"{").key("role").string(turn.role.name()).key("content").raw(b"[");
        out.append(&turn.results);
        if !turn.parts.is_empty() {
            out.item(b"").append(&turn.parts);
        }
        out.raw(b"]}");
    }

    /// The turn of this role, a new one when somebody else spoke last.
    fn turn(&mut self, role: Role) -> &mut Turn<'a> {
        if self.turn.as_ref().is_some_and(|t| t.role != role) {
            self.end_turn();
        }
        self.last_role = Some(role);
        self.has_answer |= role == Role::Assistant;
        let source = self.source;
        self.turn.get_or_insert_with(|| Turn { role, results: Build::new(source), parts: Build::new(source) })
    }

    /// Adds a finished list of blocks to the turn. An empty one makes no turn.
    fn add(&mut self, role: Role, blocks: &Build<'a>) {
        if !blocks.is_empty() {
            self.turn(role).parts.item(b"").append(blocks);
        }
    }

    fn system_message(
        &mut self,
        message: Node<'_>,
        path: &str,
        in_place: bool,
        ignored: &mut Ignored,
    ) -> Result<(), ApiError> {
        let [_, content, name] = only(message, ["role", "content", "name"], path)?;
        note_name(name, ignored);
        let mut blocks = Build::new(self.source);
        text_blocks(&mut blocks, content, path, ignored)?;
        if blocks.is_empty() {
            return Ok(());
        }
        if in_place {
            self.add(Role::System, &blocks);
        } else {
            if self.last_role.is_some() {
                ignored.add("messages.system_position");
            }
            self.system.item(b"").append(&blocks);
        }
        Ok(())
    }

    fn user_message(&mut self, message: Node<'_>, path: &str, ignored: &mut Ignored) -> Result<(), ApiError> {
        let [_, content, name] = only(message, ["role", "content", "name"], path)?;
        note_name(name, ignored);
        let mut blocks = Build::new(self.source);
        if content.is_some_and(|c| c.kind() == Kind::Array) {
            for (index, part) in content.into_iter().flat_map(Node::items).enumerate() {
                user_part(&mut blocks, part, &format!("{path}.content[{index}]"), ignored)?;
            }
        } else {
            text_blocks(&mut blocks, content, path, ignored)?;
        }
        self.add(Role::User, &blocks);
        Ok(())
    }

    fn tool_message(&mut self, message: Node<'_>, path: &str, ignored: &mut Ignored) -> Result<(), ApiError> {
        let [_, content, name, id] = only(message, ["role", "content", "name", "tool_call_id"], path)?;
        note_name(name, ignored);
        let id = text_of(id);
        if id.is_empty() {
            return wrong(&format!("{path}.tool_call_id"), "The id of the call is missing.");
        }
        let mut blocks = Build::new(self.source);
        text_blocks(&mut blocks, content, path, ignored)?;
        let out = &mut self.turn(Role::User).results;
        out.item(br#"{"type":"tool_result","tool_use_id":"#).string(&safe_id(&id));
        if !blocks.is_empty() {
            out.key("content").raw(b"[").append(&blocks).raw(b"]");
        }
        out.raw(b"}");
        Ok(())
    }

    fn assistant_message(&mut self, message: Node<'_>, path: &str, ignored: &mut Ignored) -> Result<(), ApiError> {
        // Clients send the last five back from an earlier answer. They hold nothing the model needs.
        let keys = [
            "content",
            "tool_calls",
            "name",
            "role",
            "refusal",
            "annotations",
            "audio",
            "function_call",
            "reasoning_content",
        ];
        let [content, calls, name, ..] = only(message, keys, path)?;
        note_name(name, ignored);
        let mut blocks = Build::new(self.source);
        text_blocks(&mut blocks, content, path, &mut Ignored::default())?;
        for (index, call) in calls.into_iter().flat_map(Node::items).enumerate() {
            let path = format!("{path}.tool_calls[{index}]");
            if !matches!(&*call.text("type"), "function" | "") {
                return not_offered(&format!("{path}.type"), "Claude models take only calls of functions.");
            }
            let [id, function, ..] = only(call, ["id", "function", "type", "index"], &path)?;
            let Some(function) = function else { return wrong(&path, "The function is missing.") };
            let [name, arguments] = function.pick(["name", "arguments"], |_, _| {});
            let Some(name) = name.filter(|n| n.kind() == Kind::Text) else {
                return wrong(&format!("{path}.function.name"), "The name is missing.");
            };
            let arguments = text_of(arguments);
            let input = if arguments.trim().is_empty() { "{}" } else { arguments.trim() };
            if !Node::parse(input.as_bytes()).is_ok_and(|n| n.kind() == Kind::Object) {
                return wrong(
                    &format!("{path}.function.arguments"),
                    "The arguments must be a JSON object in a string.",
                );
            }
            let out = blocks.item(br#"{"type":"tool_use","id":"#).string(&safe_id(&text_of(id)));
            out.key("name").value(name).key("input").raw(input.as_bytes()).raw(b"}");
        }
        self.add(Role::Assistant, &blocks);
        Ok(())
    }
}

/// For each message whether the next one that is not from the system is an answer, or there is none.
fn before_answer(roles: &[Option<Role>]) -> Vec<bool> {
    let mut answer = true;
    let mut out: Vec<bool> = roles
        .iter()
        .rev()
        .map(|role| {
            let next = answer;
            if *role != Some(Role::System) {
                answer = *role == Some(Role::Assistant);
            }
            next
        })
        .collect();
    out.reverse();
    out
}

/// Content that may only be text: a string or a list of parts.
fn text_blocks(
    out: &mut Build<'_>,
    content: Option<Node<'_>>,
    path: &str,
    ignored: &mut Ignored,
) -> Result<(), ApiError> {
    let Some(content) = content else { return Ok(()) };
    match content.kind() {
        Kind::Text => text_block(out, Some(content)),
        Kind::Array => {
            for (index, part) in content.items().enumerate() {
                let path = format!("{path}.content[{index}]");
                let part = Part::read(part, &path, ignored)?;
                match &*part.kind {
                    "text" => text_block(out, part.text),
                    "refusal" => text_block(out, part.refusal),
                    _ => return not_offered(&format!("{path}.type"), "Only text can stand in this message."),
                }
            }
        }
        _ => return wrong(&format!("{path}.content"), "The content must be a string or a list of parts."),
    }
    Ok(())
}

/// Empty texts are an error at the provider, so they are left out.
fn text_block(out: &mut Build<'_>, text: Option<Node<'_>>) {
    if let Some(text) = text.filter(|t| t.has_text()) {
        out.item(br#"{"type":"text","text":"#).value(text).raw(b"}");
    }
}

fn note_name(name: Option<Node<'_>>, ignored: &mut Ignored) {
    if name.is_some_and(|n| !n.is_empty()) {
        ignored.add("messages.name");
    }
}

/// A content part. At most the member that belongs to its type is there.
struct Part<'a> {
    kind: Cow<'a, str>,
    text: Option<Node<'a>>,
    refusal: Option<Node<'a>>,
    image: Option<Node<'a>>,
    file: Option<Node<'a>>,
}

impl<'a> Part<'a> {
    fn read(part: Node<'a>, path: &str, ignored: &mut Ignored) -> Result<Self, ApiError> {
        const BREAKPOINT: &str = "prompt_cache_breakpoint";
        let keys = ["type", "text", "refusal", "image_url", "file", BREAKPOINT];
        let [kind, text, refusal, image, file, breakpoint] = only(part, keys, path)?;
        if breakpoint.is_some() {
            ignored.add(BREAKPOINT);
        }
        let kind = text_of(kind);
        // A member of another type of part would be lost without a word.
        for (name, member) in [("text", text), ("refusal", refusal), ("image_url", image), ("file", file)] {
            if kind != name && member.is_some_and(|m| !m.is_empty()) {
                let sentence = format!("A part of the type '{}' has no '{name}'.", shown(&kind));
                return not_offered(&format!("{path}.{name}"), sentence);
            }
        }
        Ok(Self { kind, text, refusal, image, file })
    }
}

fn user_part(out: &mut Build<'_>, part: Node<'_>, path: &str, ignored: &mut Ignored) -> Result<(), ApiError> {
    let part = Part::read(part, path, ignored)?;
    match &*part.kind {
        "text" => text_block(out, part.text),
        "image_url" => image_part(out, part.image, &format!("{path}.image_url"), ignored)?,
        "file" => file_part(out, part.file, &format!("{path}.file"))?,
        _ => return not_offered(&format!("{path}.type"), "Claude models take text, images and PDF files."),
    }
    Ok(())
}

fn image_part(out: &mut Build<'_>, image: Option<Node<'_>>, path: &str, ignored: &mut Ignored) -> Result<(), ApiError> {
    let [url, detail] = image.map_or(Ok([None; 2]), |i| only(i, ["url", "detail"], path))?;
    if detail.is_some() {
        ignored.add("image_url.detail");
    }
    let path = format!("{path}.url");
    let Some(url) = url.filter(|u| u.kind() == Kind::Text) else {
        return wrong(&path, "The address is missing.");
    };
    let picture = match data_url(url) {
        Some((kind, data)) if is_picture(&kind) => Picture::Inline { kind, data },
        None if url.str().is_some_and(|u| !u.starts_with("data:")) => Picture::Address(url),
        _ => {
            let text = "Claude models take PNG, JPEG, GIF and WebP, as an address or as a data URL with base64.";
            return not_offered(&path, text);
        }
    };
    out.item(br#"{"type":"image","source":"#).picture_source(&picture).raw(b"}");
    Ok(())
}

fn file_part(out: &mut Build<'_>, file: Option<Node<'_>>, path: &str) -> Result<(), ApiError> {
    let [name, data] = file.map_or(Ok([None; 2]), |f| only(f, ["filename", "file_data"], path))?;
    let Some((kind, data)) = data.and_then(data_url).filter(|(kind, _)| kind == "application/pdf") else {
        return not_offered(path, "Claude models take PDF files, sent in file_data as a data URL with base64.");
    };
    out.item(br#"{"type":"document","source":"#).file_source(&kind, data);
    if let Some(name) = name.filter(|n| n.kind() == Kind::Text) {
        out.key("title").value(name);
    }
    out.raw(b"}");
    Ok(())
}
