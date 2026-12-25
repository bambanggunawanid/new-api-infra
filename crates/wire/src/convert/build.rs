use bytes::Bytes;

use crate::bound::Media;
use crate::json::{Node, Span, escape_into};
use crate::splice::Body;

/// Slices up to this size are copied, longer ones are shared with the client's body.
const COPY: usize = 2_048;

/// Writes JSON next to parts of the client's body. Pictures, schemas and long texts are not copied.
///
/// Commas are its own business: [`Build::key`] and [`Build::item`] put one where the last byte asks for it.
pub(super) struct Build<'a> {
    source: &'a Bytes,
    done: Body,
    text: Vec<u8>,
    last: u8,
    /// The pictures and files in here. Counted where they are written, so one that is left out is not counted.
    media: Media,
}

impl<'a> Build<'a> {
    pub fn new(source: &'a Bytes) -> Self {
        Self { source, done: Body::new(), text: Vec::new(), last: b'{', media: Media::default() }
    }

    pub const fn source(&self) -> &'a Bytes {
        self.source
    }

    pub const fn is_empty(&self) -> bool {
        self.done.is_empty() && self.text.is_empty()
    }

    /// Writes JSON as it is.
    pub fn raw(&mut self, json: &[u8]) -> &mut Self {
        if let Some(last) = json.last() {
            self.text.extend_from_slice(json);
            self.last = *last;
        }
        self
    }

    fn comma(&mut self) {
        if !matches!(self.last, b'{' | b'[' | b',' | b':') {
            self.raw(b",");
        }
    }

    /// Begins a member of an object.
    pub fn key(&mut self, name: &str) -> &mut Self {
        self.comma();
        self.raw(b"\"").raw(name.as_bytes()).raw(b"\":")
    }

    /// Begins an item of an array and writes how it starts.
    pub fn item(&mut self, json: &[u8]) -> &mut Self {
        self.comma();
        self.raw(json)
    }

    /// A string of ours.
    pub fn string(&mut self, text: &str) -> &mut Self {
        self.raw(b"\"");
        escape_into(&mut self.text, text);
        self.raw(b"\"")
    }

    /// A range of the client's body.
    pub fn slice(&mut self, span: Span) -> &mut Self {
        if span.len() <= COPY || span.end > self.source.len() {
            return self.raw(span.of(self.source));
        }
        self.last = self.source.get(span.end - 1).copied().unwrap_or(self.last);
        self.done.push(std::mem::take(&mut self.text).into());
        self.done.push(self.source.slice(span.start..span.end));
        self
    }

    /// A value of the client's body, exactly as it was written.
    pub fn value(&mut self, node: Node<'_>) -> &mut Self {
        self.slice(node.span())
    }

    /// Base64 text of the client's body, between quotes that stand there already.
    fn base64(&mut self, data: Span) -> &mut Self {
        self.media.base64_bytes += data.len() as u64;
        self.slice(data)
    }

    /// A data URL around base64 text of the client's body.
    fn data_url(&mut self, kind: &str, data: Span) -> &mut Self {
        self.raw(b"\"data:");
        escape_into(&mut self.text, kind);
        self.raw(b";base64,").base64(data).raw(b"\"")
    }

    /// The value of a picture for Responses.
    pub fn picture_url(&mut self, picture: &Picture<'_>) -> &mut Self {
        self.count_picture(picture);
        match picture {
            Picture::Address(url) => self.value(*url),
            Picture::Inline { kind, data } => self.data_url(kind, *data),
        }
    }

    /// The `source` of a picture for Messages.
    pub fn picture_source(&mut self, picture: &Picture<'_>) -> &mut Self {
        self.count_picture(picture);
        match picture {
            Picture::Address(url) => self.raw(br#"{"type":"url","url":"#).value(*url).raw(b"}"),
            Picture::Inline { kind, data } => self.base64_source(kind, *data),
        }
    }

    fn count_picture(&mut self, picture: &Picture<'_>) {
        self.media.images += 1;
        self.media.images_by_address += u64::from(matches!(picture, Picture::Address(_)));
    }

    /// The value of a file for Responses.
    pub fn file_url(&mut self, kind: &str, data: Span) -> &mut Self {
        self.media.files += 1;
        self.data_url(kind, data)
    }

    /// The `source` of a file for Messages.
    pub fn file_source(&mut self, kind: &str, data: Span) -> &mut Self {
        self.media.files += 1;
        self.base64_source(kind, data)
    }

    fn base64_source(&mut self, kind: &str, data: Span) -> &mut Self {
        self.raw(br#"{"type":"base64","media_type":"#).string(kind).key("data");
        self.raw(b"\"").base64(data).raw(b"\"}")
    }

    /// Adds what another one has written.
    pub fn append(&mut self, other: &Self) -> &mut Self {
        for piece in other.done.pieces() {
            if piece.len() <= COPY {
                self.raw(piece);
            } else {
                self.done.push(std::mem::take(&mut self.text).into());
                self.done.push(piece.clone());
                self.last = piece.last().copied().unwrap_or(self.last);
            }
        }
        self.media.add(&other.media);
        self.raw(&other.text)
    }

    /// The finished text, and the pictures and files in it.
    pub fn finish(mut self) -> (Body, Media) {
        self.done.push(self.text.into());
        (self.done, self.media)
    }
}

/// A picture of the client's body.
pub(super) enum Picture<'a> {
    /// A string with an address.
    Address(Node<'a>),
    /// Base64 text of this media type.
    Inline { kind: String, data: Span },
}
