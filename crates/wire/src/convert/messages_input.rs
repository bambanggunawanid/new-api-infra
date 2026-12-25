use std::borrow::Cow;

use super::build::Picture;
use super::messages_request::fault;
use super::messages_tools::Tools;
use super::step::open_signature;
use super::{Build, Ignored, is_picture, safe_id, shown, text_of};
use crate::error::ApiError;
use crate::json::{Kind, Node};

/// The members of a content block, read in one pass: the value of any of them can be as large as the body.
struct Block<'a> {
    kind: Cow<'a, str>,
    text: Option<Node<'a>>,
    source: Option<Node<'a>>,
    content: Option<Node<'a>>,
    tool_use_id: Option<Node<'a>>,
    is_error: Option<Node<'a>>,
    id: Option<Node<'a>>,
    name: Option<Node<'a>>,
    input: Option<Node<'a>>,
    signature: Option<Node<'a>>,
    tool_name: Option<Node<'a>>,
    tool: Option<Node<'a>>,
    title: Option<Node<'a>>,
}

impl<'a> Block<'a> {
    fn read(node: Node<'a>, ignored: &mut Ignored) -> Self {
        let empty = |kind| Self {
            kind,
            text: None,
            source: None,
            content: None,
            tool_use_id: None,
            is_error: None,
            id: None,
            name: None,
            input: None,
            signature: None,
            tool_name: None,
            tool: None,
            title: None,
        };
        // A string is short for a block of text.
        if node.kind() == Kind::Text {
            return Self { text: Some(node), ..empty("text".into()) };
        }
        let keys = [
            "type",
            "text",
            "source",
            "content",
            "tool_use_id",
            "is_error",
            "id",
            "name",
            "input",
            "signature",
            "tool_name",
            "tool",
            "title",
        ];
        let [kind, text, source, content, tool_use_id, is_error, id, name, input, signature, tool_name, tool, title] =
            node.pick(keys, |key, value| match key {
                "cache_control" | "citations" if !value.is_empty() => ignored.add(key),
                // These say nothing a model needs, and `thinking` is named where the block is dropped.
                "caller" | "thinking" | "data" => {}
                _ if value.is_empty() => {}
                _ => ignored.add_in("content.", key),
            });
        let kind = text_of(kind);
        let block = Self {
            text,
            source,
            content,
            tool_use_id,
            is_error,
            id,
            name,
            input,
            signature,
            tool_name,
            tool,
            title,
            ..empty(kind)
        };
        block.name_foreign(ignored);
        block
    }

    /// Names the members that a block of this type does not have, because they are left out.
    fn name_foreign(&self, ignored: &mut Ignored) {
        for (name, value, kinds) in [
            ("text", self.text, ["text", ""]),
            ("source", self.source, ["image", "document"]),
            ("content", self.content, ["tool_result", ""]),
        ] {
            if value.is_some_and(|v| !v.is_empty()) && !kinds.contains(&&*self.kind) {
                ignored.add_in("content.", name);
            }
        }
    }
}

/// The blocks of a content that may be one string.
fn blocks(content: Option<Node<'_>>) -> impl Iterator<Item = Node<'_>> {
    let text = content.filter(|c| c.kind() == Kind::Text);
    text.into_iter().chain(content.into_iter().flat_map(Node::items))
}

/// Content parts of one message.
struct Parts<'a> {
    out: Build<'a>,
    count: usize,
}

impl<'a> Parts<'a> {
    fn next(&mut self) -> &mut Build<'a> {
        self.count += 1;
        self.out.item(b"")
    }

    fn text(&mut self, text: Option<Node<'_>>) {
        if let Some(text) = text.filter(|t| t.has_text()) {
            self.next().raw(br#"{"type":"input_text","text":"#).value(text).raw(b"}");
        }
    }
}

/// The list of input items that is being written.
pub(super) struct Input<'a> {
    pub out: Build<'a>,
    pub tools: Tools<'a>,
    pub ignored: Ignored,
}

impl<'a> Input<'a> {
    fn parts(&self) -> Parts<'a> {
        Parts { out: Build::new(self.out.source()), count: 0 }
    }

    /// Adds one message of the conversation. Says whether it was an answer of the model.
    pub fn turn(&mut self, message: Node<'a>, path: &str) -> Result<bool, ApiError> {
        let [role, content] = message.pick(["role", "content"], |key, value| {
            if !value.is_empty() {
                self.ignored.add_in("messages.", key);
            }
        });
        let inside = format!("{path}.content");
        match &*text_of(role) {
            "user" => self.message("user", content, &inside).map(|()| false),
            "system" => self.message("developer", content, &inside).map(|()| false),
            "assistant" => {
                for (index, block) in blocks(content).enumerate() {
                    self.answer(block, &format!("{inside}[{index}]"))?;
                }
                Ok(true)
            }
            _ => fault(&format!("{path}.role"), "The role must be user, assistant or system."),
        }
    }

    /// Adds a message. The results of tools are items of their own and go before it.
    pub fn message(&mut self, role: &str, content: Option<Node<'a>>, path: &str) -> Result<(), ApiError> {
        let mut parts = self.parts();
        for (index, block) in blocks(content).enumerate() {
            let path = format!("{path}[{index}]");
            let block = Block::read(block, &mut self.ignored);
            if block.kind == "tool_result" {
                self.tool_result(&block, &path)?;
            } else {
                self.part(&mut parts, &block, &path)?;
            }
        }
        if parts.count > 0 {
            self.out.item(b"{").key("role").string(role).key("content").raw(b"[").append(&parts.out).raw(b"]}");
        }
        Ok(())
    }

    fn tool_result(&mut self, block: &Block<'a>, path: &str) -> Result<(), ApiError> {
        let mut parts = self.parts();
        // Responses has no flag for this.
        let failed = block.is_error.is_some_and(Node::is_true);
        if failed {
            parts.next().raw(br#"{"type":"input_text","text":"[tool error]"}"#);
        }
        let (mut count, mut last_text) = (0, None);
        for (index, inner) in blocks(block.content).enumerate() {
            let inner = Block::read(inner, &mut self.ignored);
            self.part(&mut parts, &inner, &format!("{path}.content[{index}]"))?;
            count += 1;
            last_text = inner.text.filter(|t| inner.kind == "text" && t.kind() == Kind::Text);
        }
        let out = self.out.item(br#"{"type":"function_call_output","call_id":"#);
        out.string(&safe_id(&text_of(block.tool_use_id))).key("output");
        // A single text needs no list.
        match last_text {
            Some(text) if count == 1 && !failed => out.value(text),
            _ if parts.count == 0 => out.raw(b"\"\""),
            _ => out.raw(b"[").append(&parts.out).raw(b"]"),
        };
        out.raw(b"}");
        Ok(())
    }

    /// One block of an earlier answer.
    fn answer(&mut self, block: Node<'a>, path: &str) -> Result<(), ApiError> {
        let block = Block::read(block, &mut self.ignored);
        match &*block.kind {
            "text" => {
                if let Some(text) = block.text.filter(|t| t.has_text()) {
                    self.out.item(br#"{"role":"assistant","content":"#).value(text).raw(b"}");
                }
            }
            "tool_use" => {
                let Some(name) = block.name.filter(|n| n.kind() == Kind::Text) else {
                    return fault(&format!("{path}.name"), "Field required");
                };
                let input = block.input.map_or(b"{}".as_slice(), Node::raw);
                let out = self.out.item(br#"{"type":"function_call","call_id":"#).string(&safe_id(&text_of(block.id)));
                out.key("name").value(name);
                out.key("arguments").string(&String::from_utf8_lossy(input)).raw(b"}");
            }
            "thinking" => match open_signature(&text_of(block.signature)) {
                Some((id, sealed)) => {
                    let out = self.out.item(br#"{"type":"reasoning","id":"#).string(&id);
                    out.key("summary").raw(b"[]").key("encrypted_content").string(sealed).raw(b"}");
                }
                // Encrypted for Anthropic and useless to everybody else.
                None => self.ignored.add("thinking"),
            },
            "redacted_thinking" => self.ignored.add("redacted_thinking"),
            other => return only_claude(other, path),
        }
        Ok(())
    }

    /// One block that the user, a tool or the system wrote.
    fn part(&mut self, parts: &mut Parts<'a>, block: &Block<'a>, path: &str) -> Result<(), ApiError> {
        match &*block.kind {
            "text" => parts.text(block.text),
            "image" => self.image(parts, block, path)?,
            "document" => self.document(parts, block, path)?,
            "tool_reference" => {
                let name = text_of(block.tool_name);
                self.tools.show(&name, true);
                let out = parts.next().raw(br#"{"type":"input_text","text":"#);
                out.string(&format!("The tool {name} is now available.")).raw(b"}");
            }
            change @ ("tool_addition" | "tool_removal") => {
                let [definition, name] =
                    block.tool.map(|t| t.pick(["definition", "name"], |_, _| {})).unwrap_or_default();
                match definition {
                    Some(definition) => self.tools.add(definition, true, &format!("{path}.tool.definition"))?,
                    None => self.tools.show(&text_of(name), change == "tool_addition"),
                }
            }
            other => return only_claude(other, path),
        }
        Ok(())
    }

    fn image(&mut self, parts: &mut Parts<'a>, block: &Block<'a>, path: &str) -> Result<(), ApiError> {
        let source = Source::read(block);
        let picture = match (&*source.kind, source.url, source.data.and_then(Node::inside)) {
            ("url", Some(url), _) if url.kind() == Kind::Text => Picture::Address(url),
            ("base64", _, Some(data)) => {
                let kind = source.media_type.to_ascii_lowercase();
                if !is_picture(&kind) {
                    let text = "Input should be a PNG, JPEG, GIF or WebP image.";
                    return fault(&format!("{path}.source.media_type"), text);
                }
                Picture::Inline { kind, data }
            }
            _ => return fault(&format!("{path}.source"), "Send the image as base64 or with its address."),
        };
        // `high` has an upper limit that is a tenth of the default's.
        let out = parts.next().raw(br#"{"type":"input_image","detail":"high","image_url":"#);
        out.picture_url(&picture).raw(b"}");
        Ok(())
    }

    fn document(&mut self, parts: &mut Parts<'a>, block: &Block<'a>, path: &str) -> Result<(), ApiError> {
        let source = Source::read(block);
        match &*source.kind {
            "base64" => {
                let out = parts.next().raw(br#"{"type":"input_file","filename":"#);
                match block.title.filter(|t| t.kind() == Kind::Text) {
                    Some(title) => out.value(title),
                    None => out.raw(b"\"document.pdf\""),
                };
                let data = source.data.and_then(Node::inside).unwrap_or_default();
                out.key("file_data").file_url(&source.media_type, data).raw(b"}");
            }
            "text" => parts.text(source.data),
            "content" => {
                for (index, inner) in blocks(source.content).enumerate() {
                    let path = format!("{path}.source.content[{index}]");
                    let inner = Block::read(inner, &mut self.ignored);
                    // The API allows nothing else. With documents in documents every level would be read once more for
                    // each level around it.
                    if !matches!(&*inner.kind, "text" | "image") {
                        return fault(&format!("{path}.type"), "Only text and images can stand inside a document.");
                    }
                    self.part(parts, &inner, &path)?;
                }
            }
            _ => return fault(&format!("{path}.source"), "Send the document as base64, text or content."),
        }
        Ok(())
    }
}

/// Where the content of an image or a document comes from.
struct Source<'a> {
    kind: Cow<'a, str>,
    media_type: Cow<'a, str>,
    data: Option<Node<'a>>,
    url: Option<Node<'a>>,
    content: Option<Node<'a>>,
}

impl<'a> Source<'a> {
    fn read(block: &Block<'a>) -> Self {
        let keys = ["type", "media_type", "data", "url", "content"];
        let [kind, media_type, data, url, content] = block.source.map(|s| s.pick(keys, |_, _| {})).unwrap_or_default();
        Self { kind: text_of(kind), media_type: text_of(media_type), data, url, content }
    }
}

fn only_claude<T>(kind: &str, path: &str) -> Result<T, ApiError> {
    fault(&format!("{path}.type"), &format!("Blocks of the type '{}' work only with Claude models.", shown(kind)))
}
