//! Passes a provider's stream on in whole events. A customer can do nothing with half of one, and when the provider breaks
//! off in the middle, the error that follows must not stand behind a broken line: clients read every event as JSON and
//! would only tell about that.

use blance_wire::tap::Tap;
use bytes::Bytes;
use memchr::{memchr, memmem};

/// A longer event passes as it comes. Only the last one of `/v1/responses` is ever that long.
const LONGEST: usize = 16 << 10;

/// Holds the beginning of an event back until its end is there. Usual pieces have whole events and pass as they are.
#[derive(Debug, Default)]
pub(super) struct Whole {
    held: Vec<u8>,
    /// A part of a long event is out already.
    is_torn: bool,
}

/// Shows a piece to the tap and tells where its last complete event ends. Reading stops at an error event: the customer
/// gets our words for it, not the provider's.
pub(super) fn read(tap: &mut Tap, piece: &[u8]) -> usize {
    let is_whole = piece.ends_with(b"\n\n") || piece.ends_with(b"\r\n\r\n");
    // The word stands in every error event, perhaps in the part of it that came before this piece.
    if tap.between_events() && is_whole && memmem::find(piece, b"error").is_none() {
        tap.feed(piece);
        return piece.len();
    }
    let (mut at, mut end) = (0, 0);
    while let Some(rest) = piece.get(at..).filter(|rest| !rest.is_empty()) {
        let line = memchr(b'\n', rest).map_or(rest.len(), |feed| feed + 1);
        tap.feed(rest.get(..line).unwrap_or(rest));
        at += line;
        if tap.seen().error.is_some() {
            break;
        }
        if tap.between_events() {
            end = at;
        }
    }
    end
}

impl Whole {
    /// Takes a piece whose last complete event ends at `end`, and gives what the customer may have now.
    pub fn pass(&mut self, piece: Bytes, end: usize) -> Bytes {
        if piece.is_empty() {
            return piece;
        }
        let rest = piece.len().saturating_sub(end);
        if end > 0 {
            self.is_torn = false;
        }
        let is_too_long = self.held.len() + rest > LONGEST;
        if rest == 0 || self.is_torn || (is_too_long && self.held.is_empty()) {
            self.is_torn = rest > 0;
            return self.behind_held(piece);
        }
        let out = if end > 0 { self.behind_held(piece.slice(..end)) } else { Bytes::new() };
        self.held.extend_from_slice(piece.get(end..).unwrap_or_default());
        if self.held.len() <= LONGEST {
            return out;
        }
        self.is_torn = true;
        let mut all = out.to_vec();
        all.append(&mut self.held);
        all.into()
    }

    /// The piece has an error event behind `end`. What came before it still passes; the event itself does not, nor what is
    /// already held of it.
    pub fn before_error(&mut self, piece: &Bytes, end: usize) -> Bytes {
        if end == 0 {
            self.held.clear();
            return Bytes::new();
        }
        self.behind_held(piece.slice(..end))
    }

    /// The stream is over. The last event may lack its last line break, but only a complete answer gets it.
    pub fn finish(&mut self, is_complete: bool) -> Bytes {
        let held = std::mem::take(&mut self.held);
        if is_complete { held.into() } else { Bytes::new() }
    }

    /// Whether something of ours can be put in now without falling into the middle of an event.
    pub const fn is_between_events(&self) -> bool {
        !self.is_torn
    }

    fn behind_held(&mut self, piece: Bytes) -> Bytes {
        if self.held.is_empty() {
            return piece;
        }
        let mut all = std::mem::take(&mut self.held);
        all.extend_from_slice(&piece);
        all.into()
    }
}

#[cfg(test)]
mod tests {
    use blance_wire::Endpoint;
    use proptest::prelude::*;

    use super::*;

    const START: &str = "event: message_start\ndata: {\"type\":\"message_start\"}\n\n";
    const PING: &str = ": ping\n\n";
    const END: &str = "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    fn long() -> String {
        format!("data: {{\"type\":\"x\",\"text\":\"{}\"}}\n\n", "a".repeat(40_000))
    }

    /// Sends a text in pieces that end at `cuts` and collects what passes.
    fn run(text: &str, cuts: &[usize]) -> (Vec<Bytes>, Whole) {
        let (mut tap, mut whole) = (Tap::new(Endpoint::Messages, true), Whole::default());
        let (all, mut from, mut out) = (Bytes::copy_from_slice(text.as_bytes()), 0, Vec::new());
        for cut in cuts.iter().copied().chain([text.len()]) {
            let cut = cut.clamp(from, text.len());
            let piece = all.slice(from..cut);
            let end = read(&mut tap, &piece);
            out.push(whole.pass(piece, end));
            from = cut;
        }
        (out, whole)
    }

    proptest! {
        #[test]
        fn every_byte_passes_and_short_events_only_as_a_whole(
            events in proptest::collection::vec(0..4usize, 1..6),
            is_crlf in any::<bool>(),
            mut cuts in proptest::collection::vec(0..90_000usize, 0..12),
        ) {
            let long = long();
            let text: String = events.iter().map(|event| [START, PING, END, long.as_str()][*event]).collect();
            let text = if is_crlf { text.replace('\n', "\r\n") } else { text };
            cuts.iter_mut().for_each(|cut| *cut %= text.len() + 1);
            cuts.sort_unstable();
            let (out, whole) = run(&text, &cuts);
            let all: Vec<u8> = out.iter().flatten().copied().collect();
            prop_assert_eq!(String::from_utf8(all).unwrap(), &text[..]);
            prop_assert!(whole.is_between_events());
            if !events.contains(&3) {
                // A comment passes with its line; the empty line behind it may come later.
                for piece in out.iter().filter(|piece| !piece.is_empty()) {
                    let first = std::str::from_utf8(piece).unwrap().trim_start_matches(['\r', '\n']);
                    prop_assert!(first.is_empty() || first.starts_with("event: ") || first.starts_with(": "), "{first}");
                    prop_assert!(piece.ends_with(b"\n") || piece.ends_with(b"\r"), "{piece:?}");
                }
            }
        }
    }

    #[test]
    fn the_end_of_a_complete_answer_may_lack_its_line_break_and_a_broken_event_is_never_told() {
        let text = END.trim_end();
        let (out, mut whole) = run(text, &[7, 20]);
        assert!(out.iter().all(Bytes::is_empty));
        assert_eq!(whole.finish(true), text);
        let (_, mut whole) = run(text, &[7, 20]);
        assert_eq!(whole.finish(false), "");
    }

    #[test]
    fn relay_5_8_an_error_event_in_two_pieces_leaves_nothing_behind() {
        let bad =
            "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"org-Owner\"}}\n\n";
        for cut in 1..bad.len() {
            let (mut tap, mut whole) = (Tap::new(Endpoint::Messages, true), Whole::default());
            let mut out = Vec::new();
            for piece in [START, &bad[..cut], &bad[cut..]] {
                let piece = Bytes::copy_from_slice(piece.as_bytes());
                let end = read(&mut tap, &piece);
                let is_error = tap.seen().error.is_some();
                out.extend(if is_error { whole.before_error(&piece, end) } else { whole.pass(piece, end) });
                if is_error {
                    break;
                }
            }
            assert_eq!(String::from_utf8(out).unwrap(), START, "cut at {cut}");
        }
    }
}
