//! Conversions between the formats of the two families.
//!
//! A request that is converted always asks the provider for a stream; core collects the answer when the client wants it
//! in one piece. Schemas and the inputs of tools are carried over as the text they were sent in: models write fields in
//! the order of the schema.

mod answer;
mod build;
mod chat_request;
mod chat_talk;
mod from_messages;
mod from_responses;
mod messages_input;
mod messages_request;
mod messages_tools;
mod step;
mod to_chat;
mod to_messages;

use std::borrow::Cow;

use blance_money::CacheAsk;

pub use answer::{AnswerConverter, ChatOptions, LARGEST_ANSWER, TooLarge, chat_answer, messages_answer};
use build::Build;
pub use chat_request::{ClaudeModel, chat_to_messages};
pub use messages_request::{ResponsesModel, messages_to_responses};

use crate::bound::{self, Media, ModelSize};
use crate::error::{ApiError, Code};
use crate::json::{Kind, Node};
use crate::scan::Scan;
use crate::splice::Body;

/// The beginning of a signature that carries OpenAI's encrypted reasoning. Anthropic must never see one.
pub(crate) const OUR_SIGNATURE: &str = "bl1.";

/// The smallest `max_output_tokens` that Responses takes.
const LEAST_RESPONSES_LIMIT: u64 = 16;

/// A request in the other family's format. The output limit is still open, because it depends on the money.
#[derive(Clone, Debug)]
pub struct Converted {
    /// `"model":…`
    model: Body,
    /// The members a token counter takes too.
    counted: Body,
    /// The other members.
    other: Body,
    limit_name: &'static str,
    /// Tools were sent, so the maker adds its own text about them.
    tools: bool,
    /// The pictures and files in the new body. These count and not the ones of the scan, because a conversion leaves
    /// out what has no place in the other format.
    pub media: Media,
    /// The smallest limit that may be sent. The reservation must use at least this.
    pub least_limit: u64,
    /// Names of what the client sent and the other format has no place for.
    pub ignored: Vec<String>,
    /// The cache lifetime the new body asks for.
    pub cache: CacheAsk,
    /// The `anthropic-version` this body needs, when it is not the usual one.
    pub anthropic_version: Option<&'static str>,
}

impl Converted {
    fn new(scan: &Scan, model: &str, counted: Build<'_>, other: Build<'_>, limit_name: &'static str) -> Self {
        let name = [b"\"model\":".as_slice(), &crate::json::quote(model)].concat();
        let (counted, media) = counted.finish();
        Self {
            model: bytes::Bytes::from(name).into(),
            counted,
            other: other.finish().0,
            limit_name,
            tools: scan.tools > 0,
            media,
            least_limit: 1,
            ignored: Vec::new(),
            cache: CacheAsk::None,
            anthropic_version: None,
        }
    }

    /// The body to send, with this output limit.
    pub fn body(&self, limit: u64) -> Body {
        let limit = format!("\"{}\":{}", self.limit_name, limit.max(self.least_limit));
        joined(&[&self.model, &bytes::Bytes::from(limit).into(), &self.counted, &self.other])
    }

    /// The most input tokens this request can have. It takes the place of [`crate::bound::from_bytes`].
    pub fn input_bound(&self, size: &ModelSize) -> u64 {
        let added = if self.tools { size.tool_overhead } else { 0 };
        bound::of_body(self.body(u64::MAX).len() as u64, &self.media, added, size)
    }

    /// The body for the provider's token counter.
    pub fn count_body(&self) -> Body {
        joined(&[&self.model, &self.counted])
    }
}

fn joined(parts: &[&Body]) -> Body {
    let mut body = Body::new();
    let mut open: &[u8] = b"{";
    for part in parts.iter().filter(|p| !p.is_empty()) {
        body.push(bytes::Bytes::from_static(if open == b"{" { b"{" } else { b"," }));
        open = b",";
        body.extend(part);
    }
    body.push(bytes::Bytes::from_static(b"}"));
    body
}

/// Collects names for the header `x-blance-ignored`, each once.
#[derive(Default)]
struct Ignored(Vec<String>);

impl Ignored {
    /// The header has room for a few names, not for as many as a body can hold.
    const MOST: usize = 30;

    fn add(&mut self, name: &str) {
        self.add_in("", name);
    }

    /// The name with a place before it. Nothing is written for a name that is there already: a body can hold millions.
    fn add_in(&mut self, place: &str, name: &str) {
        if self.0.len() >= Self::MOST {
            return;
        }
        let fine = |c: &char| c.is_ascii_graphic() && *c != ',';
        let clean = || name.chars().filter(fine).take(64 - place.len());
        if !self.0.iter().any(|old| old.strip_prefix(place).is_some_and(|rest| rest.chars().eq(clean()))) {
            self.0.push(place.chars().chain(clean()).collect());
        }
    }
}

/// An id that both families accept: letters, digits, `_` and `-`, at most 64. A longer or odd one becomes a hash of
/// itself, so a call and its result still belong together.
fn safe_id(id: &str) -> Cow<'_, str> {
    let fine = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    if (1..=64).contains(&id.len()) && id.bytes().all(fine) {
        return Cow::Borrowed(id);
    }
    // FNV-1a with 128 bits. Only ids of one request have to differ.
    let hash = id.bytes().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128, |hash, byte| {
        (hash ^ u128::from(byte)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
    });
    Cow::Owned(format!("callx_{hash:032x}"))
}

/// Refuses a value that changes the answer and has no counterpart.
fn not_offered<T>(param: &str, sentence: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::new(Code::FeatureNotOffered, sentence).at(param))
}

fn wrong<T>(param: &str, sentence: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::new(Code::InvalidRequest, sentence).at(param))
}

/// The values under these keys. Refuses other keys, unless their value says nothing.
fn only<'a, const N: usize>(node: Node<'a>, keys: [&str; N], path: &str) -> Result<[Option<Node<'a>>; N], ApiError> {
    let mut unknown = None;
    let found = node.pick(keys, |key, value| {
        if unknown.is_none() && !value.is_empty() {
            unknown = Some(key.chars().take(64).collect::<String>());
        }
    });
    match unknown {
        Some(key) => {
            not_offered(&format!("{path}.{key}"), format!("The field '{key}' cannot be used with this model."))
        }
        None => Ok(found),
    }
}

/// The text of a string, or an empty one.
fn text_of(node: Option<Node<'_>>) -> Cow<'_, str> {
    node.and_then(Node::str).unwrap_or_default()
}

/// `messages[0].role` the way Anthropic's API writes it: `messages.0.role`.
fn dots(path: &str) -> String {
    path.replace('[', ".").replace(']', "")
}

/// The type of a tool or block as it may stand in a sentence.
fn shown(kind: &str) -> String {
    kind.chars().filter(|c| !c.is_control()).take(60).collect()
}

/// The pictures both families read.
fn is_picture(kind: &str) -> bool {
    matches!(kind, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
}

/// The media type and the place of the base64 text of a data URL.
fn data_url<'a>(node: Node<'a>) -> Option<(String, crate::json::Span)> {
    let inside = node.inside()?;
    let raw: &'a [u8] = node.inner()?;
    let head = raw.get(..raw.len().min(256))?;
    let at = memchr::memmem::find(head, b";base64,")?;
    let head = crate::json::unescape(head.get(..at)?);
    let kind = head.get(..5).filter(|h| h.eq_ignore_ascii_case("data:")).and_then(|_| head.get(5..))?;
    let kind = kind.split(';').next().unwrap_or_default().to_ascii_lowercase();
    // A common mistake that everybody else forgives.
    let kind = if kind == "image/jpg" { "image/jpeg".to_owned() } else { kind };
    Some((kind, crate::json::Span { start: inside.start + at + 8, end: inside.end }))
}

/// A schema, or the empty one when the client sent none.
fn schema<'a, 'b>(out: &'b mut Build<'a>, schema: Option<Node<'_>>) -> &'b mut Build<'a> {
    match schema.filter(|s| s.kind() == Kind::Object && !s.is_empty()) {
        Some(schema) => out.value(schema),
        None => out.raw(br#"{"type":"object","properties":{}}"#),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    proptest! {
        #[test]
        fn ids_are_always_accepted_and_stay_the_same(id in ".{0,90}") {
            let safe = safe_id(&id);
            prop_assert!((1..=64).contains(&safe.len()));
            prop_assert!(safe.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'));
            prop_assert_eq!(&safe, &safe_id(&id));
        }
    }

    #[test]
    fn reads_data_urls() {
        let read = |text: &str| {
            let json = format!("\"{text}\"");
            let node = Node::parse(json.as_bytes()).unwrap();
            data_url(node).map(|(kind, span)| (kind, String::from_utf8(span.of(json.as_bytes()).to_vec()).unwrap()))
        };
        assert_eq!(read("data:image/png;base64,QUJD"), Some(("image/png".into(), "QUJD".into())));
        assert_eq!(read(r"DATA:image\/JPG;a=b;base64,Q\/A"), Some(("image/jpeg".into(), r"Q\/A".into())));
        assert_eq!(read("data:image/png,QUJD"), None);
        assert_eq!(read("http://a;base64,"), None);
    }

    #[test]
    fn ignored_names_are_few_and_clean() {
        let mut ignored = Ignored::default();
        for name in ["a", "a", "b,\r\nc"] {
            ignored.add(name);
        }
        assert_eq!(ignored.0, ["a", "bc"]);
        (0..100).for_each(|i| ignored.add(&i.to_string()));
        assert_eq!(ignored.0.len(), Ignored::MOST);
    }
}
