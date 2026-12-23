//! Content of the Messages format.

use super::keys::Once;
use super::refusal::Fault;
use super::walk::{Done, Walk};
use crate::convert::OUR_SIGNATURE;
use crate::json::{Kind, unescape};

const NO_FILES: &str = "Stored files belong to all customers of this service together. Send the content itself.";
const NO_ADDRESS: &str = "Documents by address cannot be counted before they are read. Send the content itself.";

/// Where the content of an image or a document comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Source {
    #[default]
    None,
    /// Bytes of base64.
    Inline(u64),
    Address,
}

impl Walk<'_> {
    /// `messages`
    pub(super) fn messages(&mut self) -> Done {
        if self.cursor.kind()? != Kind::Array {
            return self.loose();
        }
        self.array(|walk| {
            let (kind, start) = walk.ahead()?;
            if kind != Kind::Object {
                walk.count_block(start)?;
                return walk.loose();
            }
            let before = walk.found.blocks;
            let mut once = Once::default();
            walk.object(|walk, name, key| {
                if name != b"content" {
                    return walk.loose_value(name);
                }
                once.add(0, key.span.start)?;
                walk.blocks()
            })?;
            if walk.found.blocks == before { walk.count_block(start) } else { Ok(()) }
        })
    }

    /// Plain text, or a list of content blocks.
    pub(super) fn blocks(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Text => self.words(),
            Kind::Array => self.array(Self::block),
            Kind::Object => self.block(),
            _ => self.skip(),
        }
    }

    fn block(&mut self) -> Done {
        let (kind, start) = self.ahead()?;
        self.count_block(start)?;
        if kind != Kind::Object {
            return self.words();
        }
        let mut once = Once::default();
        let (mut kind, mut source, mut source_at) = (Block::Other, Source::None, start);
        self.object(|walk, name, key| {
            let mut only_once = |number| once.add(number, key.span.start);
            match name {
                b"type" => {
                    only_once(0)?;
                    if let Some(text) = walk.string()? {
                        kind = Block::of(&unescape(walk.raw(text)));
                    }
                    Ok(())
                }
                b"source" => {
                    only_once(1)?;
                    source_at = walk.ahead()?.1;
                    source = walk.source()?;
                    Ok(())
                }
                b"content" => {
                    only_once(2)?;
                    walk.blocks()
                }
                b"text" => {
                    only_once(3)?;
                    walk.words()
                }
                b"thinking" => {
                    only_once(4)?;
                    walk.words()
                }
                b"signature" => {
                    only_once(5)?;
                    walk.signature()
                }
                // The encrypted thinking of a `redacted_thinking` block.
                b"data" => {
                    only_once(6)?;
                    walk.sealed()
                }
                b"input" => {
                    let span = walk.cursor.skip()?;
                    walk.found.tool_bytes += span.len() as u64;
                    Ok(())
                }
                b"title" | b"context" => walk.words(),
                b"tool_changes" => walk.blocks(),
                _ => walk.loose_value(name),
            }
        })?;
        match (kind, source) {
            (Block::Upload, _) => return Err(Fault::not_offered(start, NO_FILES)),
            (Block::Document, Source::Address) => return Err(Fault::not_offered(source_at, NO_ADDRESS)),
            (Block::Document, Source::Inline(bytes)) => {
                self.found.media.files += 1;
                self.found.media.base64_bytes += bytes;
            }
            (Block::Image, Source::Inline(bytes)) => {
                self.found.media.images += 1;
                self.found.media.base64_bytes += bytes;
            }
            (Block::Image, _) => {
                self.found.media.images += 1;
                self.found.media.images_by_address += u64::from(source == Source::Address);
            }
            (Block::Thinking, _) => self.found.tied_to_provider = true,
            _ => {}
        }
        Ok(())
    }

    /// A signature or encrypted text from an earlier answer.
    pub(super) fn sealed(&mut self) -> Done {
        if let Some(text) = self.string()? {
            self.found.sealed_bytes += text.len;
        }
        Ok(())
    }

    fn signature(&mut self) -> Done {
        let start = self.ahead()?.1;
        let Some(text) = self.string()? else { return Ok(()) };
        self.found.sealed_bytes += text.len;
        let head = text.span.of(self.body);
        let head = unescape(head.get(..head.len().min(6 * OUR_SIGNATURE.len())).unwrap_or_default());
        if head.starts_with(OUR_SIGNATURE) && self.found.unfit.is_none() {
            self.found.unfit = Some(Fault::our_signature(start));
        }
        Ok(())
    }

    fn source(&mut self) -> Result<Source, Fault> {
        if self.cursor.kind()? != Kind::Object {
            self.loose()?;
            return Ok(Source::None);
        }
        let (mut kind, mut data) = (Source::None, None);
        self.strict_object(|walk, name, _| match name {
            b"type" => {
                let at = walk.ahead()?.1;
                let Some(text) = walk.string()? else { return Ok(()) };
                match &*unescape(walk.raw(text)) {
                    "base64" => kind = Source::Inline(0),
                    "url" => kind = Source::Address,
                    "file" => return Err(Fault::not_offered(at, NO_FILES)),
                    _ => {}
                }
                Ok(())
            }
            b"data" => {
                data = walk.string()?;
                Ok(())
            }
            b"content" => walk.blocks(),
            _ => walk.loose_value(name),
        })?;
        let Some(data) = data else { return Ok(kind) };
        if let Source::Inline(bytes) = &mut kind {
            *bytes = data.span.len() as u64;
        } else {
            self.found.text_bytes += data.len;
        }
        Ok(kind)
    }

    /// `tools`, wherever it stands.
    pub(super) fn tools(&mut self) -> Done {
        let (kind, start) = self.ahead()?;
        match kind {
            Kind::Null => self.skip(),
            Kind::Array => self.array(Self::tool),
            _ => Err(Fault::wrong(start, "Must be a list of tools.")),
        }
    }

    pub(super) fn tool(&mut self) -> Done {
        let (kind, start) = self.ahead()?;
        self.count_tool(start)?;
        if kind != Kind::Object {
            return Err(Fault::wrong(start, "A tool must be an object."));
        }
        let messages = self.found.endpoint.dialect().is_messages();
        self.tool_text(if messages { Self::messages_tool } else { Self::openai_tool })
    }

    fn messages_tool(&mut self) -> Done {
        self.strict_object(|walk, name, _| match name {
            b"type" => {
                let (kind, at) = walk.ahead()?;
                let text = walk.string()?;
                match text.map(|text| added_by(&unescape(walk.raw(text)))) {
                    None if kind == Kind::Null => Ok(()),
                    Some(Some(tokens)) => {
                        walk.found.tool_overhead += tokens;
                        Ok(())
                    }
                    _ => Err(Fault::tool(at)),
                }
            }
            b"input_schema" | b"input_examples" => walk.skip(),
            _ => walk.loose_value(name),
        })
    }

    /// The value of a key without a meaning of its own. What costs money or points to stored things is found here too.
    pub(super) fn loose_value(&mut self, name: &[u8]) -> Done {
        let (kind, start) = self.ahead()?;
        if kind == Kind::Null {
            return self.skip();
        }
        let container = matches!(kind, Kind::Object | Kind::Array);
        // No key below is shorter. Bodies made of short keys are the ones with the most keys.
        if name.len() < 5 {
            return if container { self.loose() } else { self.skip() };
        }
        let messages = self.found.endpoint.dialect().is_messages();
        match name {
            b"cache_control" | b"prompt_cache_breakpoint" => self.cache_control(),
            b"encrypted_content" => {
                self.found.tied_to_provider = true;
                self.sealed()
            }
            b"file_id" => Err(Fault::not_offered(start, NO_FILES)),
            // A `tool_addition` block may carry a whole tool.
            b"definition" if messages && kind == Kind::Object => self.tool(),
            b"source" if messages => self.source().map(|_| ()),
            b"file_url" | b"input_audio" | b"comparison_response_id" | b"prewarm" if !messages => {
                Err(Fault::field(start, ""))
            }
            b"tools" if !messages => self.tools(),
            // Written by customers or by the model: a key in here means nothing to the provider.
            b"input_schema" | b"parameters" | b"schema" | b"arguments" | b"input" | b"metadata" => self.skip(),
            _ if container => self.loose(),
            _ => self.skip(),
        }
    }

    pub(super) fn loose(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Object => self.object(|walk, name, _| walk.loose_value(name)),
            Kind::Array => self.array(Self::loose),
            _ => self.skip(),
        }
    }
}

/// The kinds of blocks that matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Image,
    Document,
    Thinking,
    Upload,
    Other,
}

impl Block {
    fn of(kind: &str) -> Self {
        match kind {
            "image" => Self::Image,
            "document" => Self::Document,
            "thinking" | "redacted_thinking" => Self::Thinking,
            "container_upload" => Self::Upload,
            _ => Self::Other,
        }
    }
}

/// What Anthropic adds to the input for a tool of this type, at most. `None` for a type that is not offered.
///
/// Offered are tools that run on the customer's side. Everything the provider runs itself has a cost without an upper
/// limit.
fn added_by(kind: &str) -> Option<u64> {
    // The last two are not published. They describe less than an editor does.
    const FAMILIES: [(&str, u64); 6] = [
        ("bash_", 325),
        ("text_editor_", 974),
        ("computer_", 4_590),
        ("browser_", 7_550),
        ("memory_", 974),
        ("wait_", 974),
    ];
    if kind == "custom" {
        return Some(0);
    }
    FAMILIES.iter().find(|(family, _)| kind.starts_with(family)).map(|(_, tokens)| *tokens)
}
