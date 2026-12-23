//! Fields that nobody here knows, and ids of stored objects in them.

use super::refusal::Fault;
use super::walk::{Done, Walk};
use crate::json::{Kind, Text, with_unescaped};

impl Walk<'_> {
    /// A field nobody here knows. Anthropic's format passes it on, unless it points to a stored object: all customers
    /// share one workspace there. The OpenAI formats refuse it, because a new field can be a new way to spend money.
    pub(super) fn unknown(&mut self, start: usize) -> Done {
        if !self.found.endpoint.dialect().is_messages() {
            return Err(Fault::field(start, ""));
        }
        self.search()
    }

    /// Looks for an id of a stored object in any string, keys included.
    fn search(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Text => {
                let text = self.cursor.text()?;
                self.not_stored(text)
            }
            Kind::Object => self.members(|walk, key| {
                walk.not_stored(key)?;
                // Without a call for each number: these are the dearest bodies there are.
                match walk.cursor.kind()? {
                    Kind::Text | Kind::Object | Kind::Array => walk.search(),
                    _ => walk.skip(),
                }
            }),
            Kind::Array => self.array(Self::search),
            _ => self.skip(),
        }
    }

    #[inline]
    fn not_stored(&self, text: Text) -> Done {
        // Most strings are too short, and resolving their escapes would cost more than everything else.
        if text.len < SHORTEST_ID as u64 {
            return Ok(());
        }
        if is_stored_id(self.raw(text), text.escaped) {
            let sentence = "Stored objects belong to all customers of this service together.";
            return Err(Fault::field(text.span.start, sentence));
        }
        Ok(())
    }
}

/// Two letters, `_`, `0` and 15 more.
const SHORTEST_ID: usize = 19;

/// `file_011CNha8iCJcU1wXNR6q4V8w`: lower case letters, `_0`, and at least 15 letters or digits.
#[inline(never)]
fn is_stored_id(text: &[u8], escaped: bool) -> bool {
    if escaped {
        return with_unescaped(text, |text| is_stored_id(text, false));
    }
    let name = text.iter().take(21).take_while(|b| b.is_ascii_lowercase()).count();
    let Some((b'_', id)) = text.get(name..).and_then(<[u8]>::split_first) else { return false };
    (2..=20).contains(&name) && id.len() >= 16 && id.first() == Some(&b'0') && id.iter().all(u8::is_ascii_alphanumeric)
}
