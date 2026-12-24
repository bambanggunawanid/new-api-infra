//! Content of the Chat, Responses and Embeddings formats.

use super::keys::Once;
use super::refusal::Fault;
use super::walk::{Done, Walk};
use crate::Endpoint;
use crate::json::{Kind, Span, unescape};

const PARTS: &str = "Send text, images or files.";
const ITEMS: &str = "";
const STORED: &str = "Answers are not stored here, so an earlier item has to be sent again as a whole.";
const SEALED: &str = "Answers are not stored here, so a reasoning item needs its encrypted_content. Ask for it with \
                      \"include\": [\"reasoning.encrypted_content\"], or leave the item out.";

/// Where an image or a file comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    /// Bytes of base64.
    Inline(u64),
    Address,
    Unknown,
}

impl Walk<'_> {
    /// `messages` of Chat Completions
    pub(super) fn chat_messages(&mut self) -> Done {
        self.list(|walk| {
            let start = walk.an_object()?;
            let before = walk.found.blocks;
            let mut once = Once::default();
            walk.object(|walk, name, key| match name {
                b"content" => {
                    once.add(0, key.span.start)?;
                    walk.parts()
                }
                b"tool_calls" => {
                    once.add(1, key.span.start)?;
                    walk.calls()
                }
                b"function_call" => walk.call_part(),
                b"refusal" | b"reasoning_content" | b"reasoning" => walk.only_words(),
                b"audio" => {
                    let (kind, at) = walk.ahead()?;
                    if kind != Kind::Null && walk.found.unfit.is_none() {
                        walk.found.unfit = Some(Fault::field(at, "Only text is offered."));
                    }
                    walk.skip()
                }
                _ => walk.loose_value(name),
            })?;
            if walk.found.blocks == before { walk.count_block(start) } else { Ok(()) }
        })
    }

    /// A list or null. Anything else would be stepped over here and perhaps read by a maker.
    fn list(&mut self, each: impl FnMut(&mut Self) -> Done) -> Done {
        match self.ahead()? {
            (Kind::Array, _) => self.array(each),
            (Kind::Null, _) => self.skip(),
            (_, start) => Err(Fault::wrong(start, "Must be a list.")),
        }
    }

    /// The place of the object that has to come next.
    fn an_object(&mut self) -> Result<usize, Fault> {
        match self.ahead()? {
            (Kind::Object, start) => Ok(start),
            (_, start) => Err(Fault::wrong(start, "Must be an object.")),
        }
    }

    /// `tool_calls` of an assistant message
    fn calls(&mut self) -> Done {
        self.list(|walk| {
            let start = walk.an_object()?;
            walk.count_block(start)?;
            walk.object(|walk, name, _| match name {
                b"function" | b"custom" => walk.call_part(),
                _ => walk.loose_value(name),
            })
        })
    }

    /// `{"name": …, "arguments": …}`
    fn call_part(&mut self) -> Done {
        if self.cursor.kind()? == Kind::Null {
            return self.skip();
        }
        self.an_object()?;
        self.object(|walk, name, _| match name {
            b"arguments" | b"input" => walk.tool_input(),
            _ => walk.loose_value(name),
        })
    }

    fn tool_input(&mut self) -> Done {
        if self.cursor.kind()? != Kind::Text {
            return self.tool_text(Self::skip);
        }
        self.found.tool_bytes += self.cursor.text()?.len;
        Ok(())
    }

    /// `input` of Responses
    pub(super) fn input(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Array => self.array(Self::item),
            _ => self.only_words(),
        }
    }

    fn item(&mut self) -> Done {
        let start = self.an_object()?;
        let before = self.found.blocks;
        let mut once = Once::default();
        let (mut typed, mut has_role) = (false, false);
        let (mut is_thinking, mut has_id, mut is_whole) = (false, false, false);
        self.object(|walk, name, key| {
            let mut only_once = |number| once.add(number, key.span.start);
            match name {
                b"type" => {
                    only_once(0)?;
                    let (kind, at) = walk.ahead()?;
                    let text = walk.string()?;
                    typed = text.is_some();
                    let text = text.map(|text| unescape(walk.raw(text)));
                    is_thinking = text.as_deref() == Some("reasoning");
                    match text {
                        Some(text) if !is_item(&text) => Err(Fault::kind(at, ITEMS)),
                        None if kind != Kind::Null => Err(Fault::wrong(at, "The type must be a string.")),
                        _ => Ok(()),
                    }
                }
                b"role" => {
                    only_once(1)?;
                    has_role = walk.string()?.is_some();
                    Ok(())
                }
                b"content" | b"summary" | b"output" => {
                    only_once(match name {
                        b"content" => 2,
                        b"summary" => 3,
                        _ => 4,
                    })?;
                    is_whole |= name == b"content" && walk.cursor.kind()? != Kind::Null;
                    walk.parts()
                }
                b"arguments" | b"input" => walk.tool_input(),
                b"id" => {
                    has_id = walk.cursor.kind()? != Kind::Null;
                    walk.loose_value(name)
                }
                b"encrypted_content" => {
                    is_whole |= walk.cursor.kind()? != Kind::Null;
                    walk.loose_value(name)
                }
                _ => walk.loose_value(name),
            }
        })?;
        // Without a type and a role the provider takes `{"id": …}` for a reference to something it has stored, and so it
        // does with thinking that has only a name and perhaps a summary.
        if !typed && !has_role {
            return Err(Fault::not_offered(start, STORED));
        }
        if is_thinking && has_id && !is_whole {
            return Err(Fault::not_offered(start, SEALED));
        }
        if self.found.blocks == before { self.count_block(start) } else { Ok(()) }
    }

    /// Plain text, or a list of content parts.
    fn parts(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Array => self.array(Self::part),
            Kind::Object => self.part(),
            _ => self.only_words(),
        }
    }

    fn part(&mut self) -> Done {
        let start = self.an_object()?;
        self.count_block(start)?;
        let mut once = Once::default();
        let mut part = None;
        let (mut image, mut file) = (None, None);
        self.object(|walk, name, key| {
            let mut only_once = |number| once.add(number, key.span.start);
            match name {
                b"type" => {
                    only_once(0)?;
                    let at = walk.ahead()?.1;
                    let text = walk.string()?.ok_or(Fault::wrong(at, "The type must be a string."))?;
                    part = Some(Part::of(&unescape(walk.raw(text))).ok_or(Fault::kind(at, PARTS))?);
                    Ok(())
                }
                b"text" | b"refusal" => {
                    only_once(if name == b"text" { 1 } else { 2 })?;
                    walk.only_words()
                }
                b"image_url" => {
                    only_once(3)?;
                    image = walk.nested(b"url", Self::image)?;
                    Ok(())
                }
                b"file" => {
                    only_once(4)?;
                    file = walk.nested(b"file_data", Self::file)?;
                    Ok(())
                }
                b"file_data" => {
                    only_once(5)?;
                    file = walk.file()?;
                    Ok(())
                }
                _ => walk.loose_value(name),
            }
        })?;
        match part {
            None => return Err(Fault::wrong(start, "A content part needs a type.")),
            Some(Part::Image) => {
                self.found.media.images += 1;
                match image {
                    Some(Origin::Inline(bytes)) => self.found.media.base64_bytes += bytes,
                    Some(Origin::Address) => self.found.media.images_by_address += 1,
                    _ => {}
                }
            }
            Some(Part::File) => {
                self.found.media.files += 1;
                if let Some(Origin::Inline(bytes)) = file {
                    self.found.media.base64_bytes += bytes;
                }
            }
            Some(Part::Text) => {}
        }
        Ok(())
    }

    /// A value that stands directly there, or one level deeper under `inner`.
    fn nested(
        &mut self,
        inner: &[u8],
        read: impl Fn(&mut Self) -> Result<Option<Origin>, Fault>,
    ) -> Result<Option<Origin>, Fault> {
        if self.cursor.kind()? != Kind::Object {
            return read(self);
        }
        let mut media = None;
        let mut once = Once::default();
        self.object(|walk, name, key| {
            if name != inner {
                return walk.loose_value(name);
            }
            once.add(0, key.span.start)?;
            media = read(walk)?;
            Ok(())
        })?;
        Ok(media)
    }

    fn image(&mut self) -> Result<Option<Origin>, Fault> {
        let (kind, start) = self.ahead()?;
        if kind == Kind::Null {
            self.skip()?;
            return Ok(None);
        }
        match self.media()? {
            Origin::Unknown => {
                Err(Fault::wrong(start, "An image must be a data URL or an address that begins with http or https."))
            }
            media => Ok(Some(media)),
        }
    }

    fn file(&mut self) -> Result<Option<Origin>, Fault> {
        let start = self.ahead()?.1;
        match self.media()? {
            Origin::Address => {
                Err(Fault::not_offered(start, "Files by address are not offered. Send the content itself."))
            }
            media => Ok(Some(media)),
        }
    }

    /// Reads a string that is a data URL or an address. Only its beginning is looked at.
    fn media(&mut self) -> Result<Origin, Fault> {
        let Some(text) = self.string()? else { return Ok(Origin::Unknown) };
        let head = Span { end: text.span.end.min(text.span.start + 512), ..text.span };
        let head = unescape(head.of(self.body));
        let begins = |with: &str| head.get(..with.len()).is_some_and(|h| h.eq_ignore_ascii_case(with));
        if begins("https://") || begins("http://") {
            return Ok(Origin::Address);
        }
        if !begins("data:") {
            return Ok(Origin::Unknown);
        }
        // Without base64 the bytes are text and stay counted as text.
        let data = head.split_once(";base64,").map_or(0, |(kind, _)| text.len.saturating_sub(kind.len() as u64 + 8));
        Ok(Origin::Inline(data))
    }

    pub(super) fn openai_tool(&mut self) -> Done {
        let chat = self.found.endpoint == Endpoint::Chat;
        let start = self.cursor.pos();
        let (mut searches, mut by_client) = (None, false);
        let mut typed = false;
        self.strict_object(|walk, name, _| {
            match name {
                b"type" => {
                    let at = walk.ahead()?.1;
                    let text = walk.string()?.ok_or(Fault::tool(at))?;
                    typed = true;
                    match &*unescape(walk.raw(text)) {
                        "function" | "custom" => Ok(()),
                        "namespace" if !chat => Ok(()),
                        "tool_search" if !chat => {
                            searches = Some(at);
                            Ok(())
                        }
                        _ => Err(Fault::tool(at)),
                    }
                }
                b"execution" => {
                    by_client = walk.string()?.is_some_and(|t| walk.raw(t) == b"client");
                    Ok(())
                }
                // The nested object of Chat is a tool as well: no doubled keys.
                b"function" | b"custom" if walk.cursor.kind()? == Kind::Object => {
                    walk.strict_object(|walk, name, _| walk.loose_value(name))
                }
                _ => walk.loose_value(name),
            }
        })?;
        if !typed {
            return Err(Fault::wrong(start, "A tool needs a type."));
        }
        match searches {
            Some(at) if !by_client => Err(Fault::not_offered(at, "tool_search needs \"execution\": \"client\".")),
            _ => Ok(()),
        }
    }

    /// `input` of embeddings: a text, texts, token ids, or lists of token ids.
    pub(super) fn embed(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Array => self.array(Self::embed),
            Kind::Number => {
                self.found.token_ids += 1;
                self.cursor.number()?;
                Ok(())
            }
            Kind::Text => self.words(),
            _ => {
                let start = self.cursor.pos();
                Err(Fault::wrong(start, "Only texts and token ids can be embedded."))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Text,
    Image,
    File,
}

impl Part {
    fn of(kind: &str) -> Option<Self> {
        match kind {
            // The last two stand in reasoning items that clients send back.
            "text" | "input_text" | "output_text" | "refusal" | "summary_text" | "reasoning_text" => Some(Self::Text),
            "image_url" | "input_image" => Some(Self::Image),
            "file" | "input_file" => Some(Self::File),
            _ => None,
        }
    }
}

fn is_item(kind: &str) -> bool {
    matches!(
        kind,
        "message"
            | "reasoning"
            | "function_call"
            | "function_call_output"
            | "custom_tool_call"
            | "custom_tool_call_output"
            | "additional_tools"
            | "tool_search_call"
            | "tool_search_output"
    )
}
