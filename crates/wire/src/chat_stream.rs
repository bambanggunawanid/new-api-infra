//! Takes the usage chunk out of a forwarded Chat stream again when the client did not ask for it.

use bytes::{Bytes, BytesMut};

use crate::json::{Kind, Node};
use crate::sse::{Sink, Splitter};

/// A usage chunk is never larger. Anything longer passes at once.
const LARGEST: usize = 8 << 10;

/// Holds back at most one short event, and only while it is incomplete. Comments pass at once: they keep a connection
/// awake while the model thinks.
#[derive(Default)]
pub struct HideUsage {
    splitter: Splitter,
    event: Collected,
    /// Bytes of the open event that were not passed on yet.
    held: BytesMut,
    /// The open event is too long to be the one, so it passes as it comes.
    passing: bool,
    /// The last bytes that were dealt with end with CR, and whether they were hidden: a LF that follows belongs to them.
    after_cr: Option<bool>,
}

#[derive(Default)]
struct Collected {
    data: Vec<u8>,
    ended: bool,
}

impl Sink for Collected {
    fn data(&mut self, part: &[u8]) {
        if self.data.len() + part.len() <= LARGEST {
            self.data.extend_from_slice(part);
        }
    }

    fn data_end(&mut self) {}

    fn end(&mut self) {
        self.ended = true;
    }
}

impl HideUsage {
    /// Takes a piece of the provider's stream and gives what the client may have of it.
    pub fn push(&mut self, piece: &Bytes) -> Bytes {
        let mut out = BytesMut::new();
        let mut rest: &[u8] = piece;
        while let Some(&first) = rest.first() {
            if let Some(hidden) = self.after_cr.take()
                && first == b'\n'
            {
                self.splitter.push(b"\n", &mut self.event);
                if !hidden {
                    out.extend_from_slice(b"\n");
                }
                rest = rest.get(1..).unwrap_or_default();
                continue;
            }
            // Up to and with the next line feed: an event can only end there or at a lone CR.
            let end = memchr::memchr2(b'\n', b'\r', rest).map_or(rest.len(), |at| at + 1);
            let (line, tail) = rest.split_at(end);
            rest = tail;
            self.splitter.push(line, &mut self.event);
            self.held.extend_from_slice(line);
            if self.event.ended {
                let hidden = !self.passing && is_usage(&self.event.data);
                if !hidden {
                    out.extend_from_slice(&self.held);
                }
                self.after_cr = line.ends_with(b"\r").then_some(hidden);
                self.held.clear();
                self.event.data.clear();
                (self.event.ended, self.passing) = (false, false);
            } else if self.splitter.is_idle() {
                self.after_cr = line.ends_with(b"\r").then_some(false);
                out.extend_from_slice(&self.held);
                self.held.clear();
            } else if self.passing || self.held.len() > LARGEST {
                self.passing = true;
                out.extend_from_slice(&self.held);
                self.held.clear();
            }
        }
        out.freeze()
    }

    /// The stream is over: gives what was still held back.
    pub fn finish(&mut self) -> Bytes {
        self.splitter.finish(&mut self.event);
        let hide = !self.passing && is_usage(&self.event.data);
        if hide { Bytes::new() } else { self.held.split().freeze() }
    }
}

/// `{"choices":[], "usage":{…}}`. A chunk that also ends the text has choices and stays.
fn is_usage(data: &[u8]) -> bool {
    let Ok(chunk) = Node::parse(data) else { return false };
    let empty = chunk.get("choices").is_some_and(|c| c.kind() == Kind::Array && c.is_empty());
    empty && chunk.get("usage").is_some_and(|u| u.kind() == Kind::Object)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const TEXT: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}],\"usage\":null}\n\n";
    const USAGE: &str = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1}}\n\n";
    const BOTH: &str = "data: {\"choices\":[{\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":1}}\n\n";
    const DONE: &str = ": x\n\ndata: [DONE]\n\n";

    fn run(stream: &str, cuts: &[usize]) -> String {
        let (mut hide, mut out, mut from) = (HideUsage::default(), Vec::new(), 0);
        let bytes = Bytes::copy_from_slice(stream.as_bytes());
        for cut in cuts.iter().copied().chain([stream.len()]) {
            let cut = cut.clamp(from, stream.len());
            out.extend_from_slice(&hide.push(&bytes.slice(from..cut)));
            from = cut;
        }
        out.extend_from_slice(&hide.finish());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn only_the_usage_chunk_goes() {
        assert_eq!(run(&[TEXT, USAGE, DONE].concat(), &[]), [TEXT, DONE].concat());
        assert_eq!(run(&[TEXT, BOTH, DONE].concat(), &[]), [TEXT, BOTH, DONE].concat());
        assert_eq!(run(&[TEXT, USAGE.trim_end()].concat(), &[]), TEXT);
        assert_eq!(run(&[TEXT, "data: {\"cut"].concat(), &[]), [TEXT, "data: {\"cut"].concat());
        let crlf = [TEXT, USAGE, DONE].concat().replace('\n', "\r\n");
        assert_eq!(run(&crlf, &[]), [TEXT, DONE].concat().replace('\n', "\r\n"));
    }

    #[test]
    fn comments_pass_at_once() {
        let mut hide = HideUsage::default();
        for (piece, out) in [
            (": PROCESSING\n", 13),
            ("\n", 1),
            (": half", 0),
            (" done\r", 12),
            ("\n", 1),
            ("\r", 1),
            ("\n", 1),
            ("event: x\n", 0),
            (": inside\n", 0),
            ("data: {}\n", 0),
            ("\n", 28),
        ] {
            assert_eq!(hide.push(&Bytes::from_static(piece.as_bytes())).len(), out, "{piece:?}");
        }
    }

    #[test]
    fn long_events_pass_as_they_come() {
        let mut hide = HideUsage::default();
        assert!(hide.push(&Bytes::from_static(b"data: {\"x\":\"")).is_empty());
        assert!(hide.push(&vec![b'a'; LARGEST].into()).len() > LARGEST);
        assert_eq!(hide.push(&Bytes::from_static(b"aaa")).len(), 3);
        assert_eq!(hide.push(&Bytes::from_static(b"\"}\n\n")).len(), 4);
        assert!(hide.push(&Bytes::from_static(USAGE.as_bytes())).is_empty());
    }

    proptest! {
        #[test]
        fn any_split_gives_the_same(order in proptest::collection::vec(0_usize..4, 0..8), crlf in any::<bool>(),
                                    mut cuts in proptest::collection::vec(0_usize..600, 0..20)) {
            let of = |parts: &[usize]| {
                let text: String = parts.iter().map(|i| [TEXT, USAGE, BOTH, DONE][*i]).collect();
                if crlf { text.replace('\n', "\r\n") } else { text }
            };
            cuts.sort_unstable();
            let kept: Vec<usize> = order.iter().copied().filter(|i| *i != 1).collect();
            prop_assert_eq!(run(&of(&order), &cuts), of(&kept));
        }
    }
}
