//! Changes a body without writing it anew: the parts that stay are ranges of the original bytes.

use bytes::{Bytes, BytesMut};

use crate::Endpoint;
use crate::json::{Kind, Span, quote};
use crate::scan::{Scan, limit_names};

/// A body in pieces. Cloning it copies no text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Body {
    pieces: Vec<Bytes>,
    len: usize,
}

impl Body {
    /// A body without anything in it.
    pub const fn new() -> Self {
        Self { pieces: Vec::new(), len: 0 }
    }

    /// Adds a piece at the end. Empty ones are left out.
    pub fn push(&mut self, piece: Bytes) {
        if !piece.is_empty() {
            self.len += piece.len();
            self.pieces.push(piece);
        }
    }

    /// The value of `content-length`.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether it has no bytes.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The pieces in their order.
    pub fn pieces(&self) -> &[Bytes] {
        &self.pieces
    }

    /// Adds all pieces of another body.
    pub fn extend(&mut self, other: &Self) {
        for piece in &other.pieces {
            self.push(piece.clone());
        }
    }

    /// The same, to send them without a copy.
    pub fn into_pieces(self) -> Vec<Bytes> {
        self.pieces
    }

    /// Everything in one buffer. This copies, unless there is only one piece.
    pub fn to_bytes(&self) -> Bytes {
        if let [only] = self.pieces.as_slice() {
            return only.clone();
        }
        let mut all = BytesMut::with_capacity(self.len);
        for piece in &self.pieces {
            all.extend_from_slice(piece);
        }
        all.freeze()
    }
}

impl From<Bytes> for Body {
    fn from(bytes: Bytes) -> Self {
        let mut body = Self::default();
        body.push(bytes);
        body
    }
}

/// Which fields a maker knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// OpenAI itself.
    OpenAi,
    /// Another maker with the same format.
    Compatible,
}

/// Who the request is for, as opaque values that are the same for ever.
#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    /// Stable HMAC of the account: `metadata.user_id`, `safety_identifier` or `user`.
    pub end_user: &'a str,
    /// HMAC of the account and the client's own value or nothing, so nobody can test another customer's cache.
    pub cache_key: &'a str,
}

/// What core changes in a body that goes to a provider of the same format.
#[derive(Clone, Copy, Debug)]
pub struct Changes<'a> {
    /// The provider's name for the model, when it is another one.
    pub model: Option<&'a str>,
    /// The output limit that was reserved. `None` leaves the client's.
    pub limit: Option<u64>,
    /// Who the request is for.
    pub identity: Identity<'a>,
    /// Which fields the provider knows.
    pub preset: Preset,
}

/// One replaced range.
struct Edit {
    span: Span,
    text: Bytes,
}

/// Collects the changes of one body.
struct Editor<'a> {
    body: &'a Bytes,
    scan: &'a Scan,
    edits: Vec<Edit>,
    /// New members, each `"name":value`.
    new: Vec<Vec<u8>>,
    removed: Vec<usize>,
}

/// Builds the body for the provider. Everything outside the changes is byte for byte what the client sent.
///
/// `body` must be the text that `scan` was made from.
pub fn outgoing(body: &Bytes, scan: &Scan, changes: &Changes<'_>) -> Body {
    let mut editor = Editor { body, scan, edits: Vec::new(), new: Vec::new(), removed: Vec::new() };
    let end_user = quote(changes.identity.end_user);
    let cache_key = quote(changes.identity.cache_key);
    if let Some(model) = changes.model {
        editor.set("model", &quote(model));
    }
    match scan.endpoint {
        Endpoint::CountTokens => {}
        Endpoint::Messages => {
            // Any `metadata`, null included, is the client's own business.
            if scan.field("metadata").is_none() {
                editor.set("metadata", &[b"{\"user_id\":", end_user.as_slice(), b"}"].concat());
            }
            editor.limit("max_tokens", changes.limit);
        }
        Endpoint::Chat => {
            editor.remove("n");
            if changes.preset == Preset::OpenAi {
                editor.remove("max_tokens");
                editor.limit("max_completion_tokens", changes.limit);
                editor.set("store", b"false");
                editor.set("service_tier", b"\"default\"");
                editor.set("safety_identifier", &end_user);
                editor.set("prompt_cache_key", &cache_key);
                if scan.stream {
                    editor.set("stream_options", br#"{"include_usage":true,"include_obfuscation":false}"#);
                }
            } else {
                editor.remove("max_completion_tokens");
                editor.limit("max_tokens", changes.limit);
                for name in ["store", "service_tier", "safety_identifier", "prompt_cache_key"] {
                    editor.remove(name);
                }
                if scan.stream {
                    editor.set("stream_options", br#"{"include_usage":true}"#);
                }
            }
        }
        Endpoint::Responses => {
            editor.remove("max_tool_calls");
            editor.limit("max_output_tokens", changes.limit);
            editor.set("store", b"false");
            editor.set("service_tier", b"\"default\"");
            editor.set("safety_identifier", &end_user);
            editor.set("prompt_cache_key", &cache_key);
            if scan.stream {
                editor.set("stream_options", br#"{"include_obfuscation":false}"#);
            }
        }
        Endpoint::Embeddings => editor.set("user", &end_user),
    }
    editor.build()
}

/// Names of the fields core accepted in a body and does not pass on as they were.
pub fn ignored(scan: &Scan, body: &[u8], preset: Preset) -> Vec<&'static str> {
    let sent = |name: &&'static str| scan.field(name).is_some_and(|f| f.kind != Kind::Null);
    let names: &[&'static str] = match (scan.endpoint, preset) {
        (Endpoint::Chat, Preset::Compatible) => &["prompt_cache_key", "safety_identifier", "store"],
        (Endpoint::Responses, _) => &["safety_identifier", "max_tool_calls"],
        (Endpoint::Chat, Preset::OpenAi) => &["safety_identifier"],
        (Endpoint::Embeddings, _) => &["user"],
        (Endpoint::Messages | Endpoint::CountTokens, _) => &[],
    };
    let mut names: Vec<_> = names.iter().copied().filter(|n| sent(n)).collect();
    let stored = scan.field("store").is_some_and(|f| f.value.of(body) == b"true");
    if stored && !names.contains(&"store") {
        names.push("store");
    }
    names
}

/// The body for the provider's own token counter, made of the client's slices. `None` when no counter takes this format.
pub fn count_body(body: &Bytes, scan: &Scan, model: Option<&str>) -> Option<Body> {
    let names: &[&str] = match scan.endpoint {
        Endpoint::Messages | Endpoint::CountTokens => {
            &["messages", "system", "tools", "tool_choice", "thinking", "output_config", "cache_control"]
        }
        Endpoint::Responses => &[
            "input",
            "instructions",
            "tools",
            "tool_choice",
            "parallel_tool_calls",
            "reasoning",
            "text",
            "personality",
            "truncation",
        ],
        Endpoint::Chat | Endpoint::Embeddings => return None,
    };
    let mut out = Body::default();
    let name = quote(model.unwrap_or(&scan.model));
    out.push([b"{\"model\":", name.as_slice()].concat().into());
    for name in names {
        let Some(field) = scan.field(name).filter(|f| f.kind != Kind::Null) else { continue };
        out.push(format!(",\"{name}\":").into());
        out.push(slice(body, field.value));
    }
    out.push(Bytes::from_static(b"}"));
    Some(out)
}

fn slice(body: &Bytes, span: Span) -> Bytes {
    if span.start <= span.end && span.end <= body.len() { body.slice(span.start..span.end) } else { Bytes::new() }
}

impl Editor<'_> {
    /// Gives a field this value, whether it was there or not.
    fn set(&mut self, name: &'static str, value: &[u8]) {
        match self.scan.field(name) {
            Some(field) if field.value.of(self.body) == value => {}
            Some(field) => self.edits.push(Edit { span: field.value, text: Bytes::copy_from_slice(value) }),
            None => self.new.push([b"\"", name.as_bytes(), b"\":", value].concat()),
        }
    }

    /// Sets the output limit under this name. When it is not to be changed, the client's number moves here.
    fn limit(&mut self, name: &'static str, limit: Option<u64>) {
        debug_assert!(limit_names(self.scan.endpoint).contains(&name));
        if let Some(limit) = limit.or(self.scan.limit) {
            self.set(name, limit.to_string().as_bytes());
        }
    }

    fn remove(&mut self, name: &str) {
        let places = self.scan.fields.iter().enumerate().filter(|(_, f)| f.name == Some(name));
        self.removed.extend(places.map(|(index, _)| index));
    }

    fn build(mut self) -> Body {
        self.cut_removed();
        let kept = self.scan.fields.len() - self.removed.len();
        let mut new = self.new.join(&b',');
        if !new.is_empty() {
            if kept > 0 {
                new.push(b',');
            }
            let open = Span { start: self.scan.open, end: self.scan.open };
            self.edits.push(Edit { span: open, text: new.into() });
        }
        // Cuts may overlap, so each piece begins where the last change ended.
        self.edits.sort_by_key(|e| e.span.start);
        let mut out = Body::default();
        let mut at = 0;
        for edit in self.edits {
            out.push(slice(self.body, Span { start: at, end: edit.span.start.max(at) }));
            out.push(edit.text);
            at = edit.span.end.max(at);
        }
        out.push(slice(self.body, Span { start: at, end: self.body.len() }));
        out
    }

    /// Takes the removed members out, each with one comma.
    fn cut_removed(&mut self) {
        let fields = &self.scan.fields;
        self.removed.sort_unstable();
        let is_removed = |index: usize| self.removed.binary_search(&index).is_ok();
        for &index in &self.removed {
            // Keys are spans between the quotes.
            let start = fields[index].key.start - 1;
            let span = match fields.get(index + 1) {
                Some(next) => Span { start, end: next.key.start - 1 },
                None => {
                    let before = (0..index).rev().find(|i| !is_removed(*i));
                    // The comma before the last member goes with it.
                    let start = before.map_or(self.scan.open, |i| fields[i].value.end);
                    Span { start, end: fields[index].value.end }
                }
            };
            self.edits.push(Edit { span, text: Bytes::new() });
        }
    }
}
