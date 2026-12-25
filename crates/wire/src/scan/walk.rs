//! The steps every part of the scanner is made of.

use blance_money::CacheAsk;

use super::keys::Keys;
use super::refusal::Fault;
use super::{MOST_BLOCKS, MOST_TOOLS, Scan};
use crate::json::{Cursor, Kind, Text, plain_integer, with_unescaped};

/// The state of the one pass.
pub(super) struct Walk<'a> {
    pub cursor: Cursor<'a>,
    pub body: &'a [u8],
    pub found: Scan,
    /// Lists of keys that can be used again, so that a hundred thousand small objects need no memory each.
    pub spare: Vec<Keys>,
}

pub(super) type Done = Result<(), Fault>;

impl<'a> Walk<'a> {
    /// The bytes between the quotes of a string that was read.
    pub fn raw(&self, text: Text) -> &'a [u8] {
        self.body.get(text.span.start..text.span.end).unwrap_or_default()
    }

    /// Calls `each` for every key of the object that comes next. `each` has to read the value.
    pub fn members(&mut self, mut each: impl FnMut(&mut Self, Text) -> Done) -> Done {
        let mut first = true;
        self.cursor.enter()?;
        while let Some(key) = self.cursor.key(&mut first)? {
            each(self, key)?;
        }
        Ok(())
    }

    /// The same with the name of each key, its escapes resolved.
    pub fn object(&mut self, mut each: impl FnMut(&mut Self, &[u8], Text) -> Done) -> Done {
        self.members(|walk, key| {
            let raw = walk.raw(key);
            if key.escaped { with_unescaped(raw, |name| each(walk, name, key)) } else { each(walk, raw, key) }
        })
    }

    /// The same as [`Walk::object`], and refuses a doubled key and more than 100 keys.
    pub fn strict_object(&mut self, mut each: impl FnMut(&mut Self, &[u8], Text) -> Done) -> Done {
        let mut keys = self.spare.pop().unwrap_or_default();
        self.object(|walk, name, key| {
            keys.add(walk.body, name, key)?;
            each(walk, name, key)
        })?;
        keys.clear();
        self.spare.push(keys);
        Ok(())
    }

    /// Calls `each` for every item of the array that comes next.
    pub fn array(&mut self, mut each: impl FnMut(&mut Self) -> Done) -> Done {
        let mut first = true;
        self.cursor.enter()?;
        while self.cursor.item(&mut first)? {
            each(self)?;
        }
        Ok(())
    }

    pub fn skip(&mut self) -> Done {
        self.cursor.skip()?;
        Ok(())
    }

    /// The kind and the place of the next value.
    pub fn ahead(&mut self) -> Result<(Kind, usize), Fault> {
        let kind = self.cursor.kind()?;
        Ok((kind, self.cursor.pos()))
    }

    /// Reads the next value if it is a string. Something else is walked like a field without a meaning: what must not
    /// pass does not pass because it stands in an odd place.
    pub fn string(&mut self) -> Result<Option<Text>, Fault> {
        if self.cursor.kind()? == Kind::Text {
            return Ok(Some(self.cursor.text()?));
        }
        self.loose()?;
        Ok(None)
    }

    pub fn whole_number(&mut self, sentence: &'static str) -> Result<Option<u64>, Fault> {
        let (kind, start) = self.ahead()?;
        let span = self.cursor.skip()?;
        if kind == Kind::Null {
            return Ok(None);
        }
        plain_integer(span.of(self.body)).map(Some).ok_or_else(|| Fault::wrong(start, sentence))
    }

    /// Counts a string as text.
    pub fn words(&mut self) -> Done {
        if let Some(text) = self.string()? {
            self.found.text_bytes += text.len;
        }
        Ok(())
    }

    /// The same for the OpenAI formats, where nothing but a string or null may stand. Some makers accept more than
    /// OpenAI does, and what they would read could not be priced.
    pub fn only_words(&mut self) -> Done {
        match self.ahead()? {
            (Kind::Text | Kind::Null, _) => self.words(),
            (_, start) => Err(Fault::wrong(start, "Must be a string.")),
        }
    }

    /// Counts the next value as part of the tools. A schema for the answer is read and billed like one for a tool.
    pub fn tool_text(&mut self, read: impl FnOnce(&mut Self) -> Done) -> Done {
        let start = self.ahead()?.1;
        read(self)?;
        self.found.tool_bytes += (self.cursor.pos() - start) as u64;
        Ok(())
    }

    pub fn cache(&mut self, ask: CacheAsk) {
        self.found.cache = self.found.cache.max(ask);
    }

    pub fn count_block(&mut self, at: usize) -> Done {
        self.found.blocks += 1;
        if self.found.blocks > u64::from(MOST_BLOCKS) {
            return Err(Fault::wrong(at, "A request may have at most 200000 content blocks."));
        }
        Ok(())
    }

    pub fn count_tool(&mut self, at: usize) -> Done {
        self.found.tools += 1;
        if self.found.tools > u64::from(MOST_TOOLS) {
            return Err(Fault::wrong(at, "A request may have at most 2000 tools."));
        }
        Ok(())
    }
}
