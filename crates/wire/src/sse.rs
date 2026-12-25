//! The one reader of event streams in this product. It takes bytes in pieces of any size, lines that end with LF, CRLF
//! or CR, comments, and several data lines in one event.
//!
//! [`Reader`] gives whole events, up to a size. [`crate::tap::Tap`] sits on the same splitter and keeps no event.

use std::collections::VecDeque;

/// Is told the parts of an event as they arrive.
pub(crate) trait Sink {
    /// An `event:` line begins. The last one of an event counts.
    fn name_begins(&mut self) {}
    /// A part of the value of an `event:` line.
    fn name(&mut self, _part: &[u8]) {}
    /// A part of the value of a `data:` line.
    fn data(&mut self, part: &[u8]);
    /// The `data:` line is over.
    fn data_end(&mut self);
    /// A `retry:` line begins. The last one of an event counts.
    fn retry_begins(&mut self) {}
    /// A part of the value of a `retry:` line.
    fn retry(&mut self, _part: &[u8]) {}
    /// The blank line: the event is complete.
    fn end(&mut self);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum At {
    #[default]
    LineStart,
    Field,
    /// Directly after the colon, where one space does not count.
    Colon,
    Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Field {
    #[default]
    Other,
    Name,
    Data,
    Retry,
}

/// Cuts a stream into fields. Its size never changes.
#[derive(Default)]
pub(crate) struct Splitter {
    at: At,
    word: [u8; 6],
    word_len: usize,
    field: Field,
    /// The last byte was CR, so a LF now belongs to it.
    after_cr: bool,
    /// The current event has a field.
    open: bool,
    /// Bytes of a byte order mark seen at the very start; 3 when that is over.
    mark: usize,
}

impl Splitter {
    pub fn push<S: Sink>(&mut self, piece: &[u8], sink: &mut S) {
        let mut rest = self.skip_mark(piece);
        while let Some(&byte) = rest.first() {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                rest = &rest[1..];
                continue;
            }
            if self.at == At::Value {
                let end = memchr::memchr2(b'\n', b'\r', rest).unwrap_or(rest.len());
                self.value(&rest[..end], sink);
                rest = &rest[end..];
                if rest.is_empty() {
                    return;
                }
                self.line_end(sink);
                self.after_cr = rest[0] == b'\r';
                rest = &rest[1..];
                continue;
            }
            self.one(byte, sink);
            // A colon is followed by at most one space.
            if self.at == At::Colon {
                self.at = At::Value;
                match rest.get(1) {
                    Some(b' ') => rest = &rest[1..],
                    Some(_) => {}
                    None => self.at = At::Colon,
                }
            }
            rest = rest.get(1..).unwrap_or_default();
        }
    }

    /// The stream is over. Clients accept a last event without its blank line.
    pub fn finish<S: Sink>(&mut self, sink: &mut S) {
        if self.at != At::LineStart {
            self.line_end(sink);
        }
        if self.open {
            self.open = false;
            sink.end();
        }
    }

    /// Whether the last byte ended an event, so something of our own may be written here.
    pub fn between_events(&self) -> bool {
        self.is_idle() && !self.after_cr
    }

    /// Whether no line and no event is open. A LF that belongs to the last CR may still follow.
    pub fn is_idle(&self) -> bool {
        self.at == At::LineStart && !self.open
    }

    fn skip_mark<'a>(&mut self, mut piece: &'a [u8]) -> &'a [u8] {
        const MARK: [u8; 3] = [0xEF, 0xBB, 0xBF];
        while self.mark < MARK.len() {
            let Some((byte, rest)) = piece.split_first() else { break };
            if *byte != MARK[self.mark] {
                self.mark = MARK.len();
                break;
            }
            self.mark += 1;
            piece = rest;
        }
        piece
    }

    fn one<S: Sink>(&mut self, byte: u8, sink: &mut S) {
        match (self.at, byte) {
            (_, b'\n' | b'\r') => {
                self.line_end(sink);
                self.after_cr = byte == b'\r';
            }
            (At::Colon, _) => {
                // The piece ended with the colon.
                self.at = At::Value;
                if byte != b' ' {
                    self.value(&[byte], sink);
                }
            }
            (_, b':') => {
                self.field_begins(sink);
                self.at = At::Colon;
            }
            _ => {
                self.at = At::Field;
                if let Some(place) = self.word.get_mut(self.word_len) {
                    *place = byte;
                }
                self.word_len = (self.word_len + 1).min(self.word.len() + 1);
            }
        }
    }

    fn field_begins<S: Sink>(&mut self, sink: &mut S) {
        self.field = self.known();
        self.open |= self.field != Field::Other;
        match self.field {
            Field::Name => sink.name_begins(),
            Field::Retry => sink.retry_begins(),
            Field::Data | Field::Other => {}
        }
    }

    fn known(&self) -> Field {
        match self.word.get(..self.word_len) {
            Some(b"event") => Field::Name,
            Some(b"data") => Field::Data,
            Some(b"retry") => Field::Retry,
            _ => Field::Other,
        }
    }

    fn value<S: Sink>(&mut self, part: &[u8], sink: &mut S) {
        if part.is_empty() {
            return;
        }
        match self.field {
            Field::Name => sink.name(part),
            Field::Data => sink.data(part),
            Field::Retry => sink.retry(part),
            Field::Other => {}
        }
    }

    fn line_end<S: Sink>(&mut self, sink: &mut S) {
        match self.at {
            At::LineStart => {
                if std::mem::take(&mut self.open) {
                    sink.end();
                }
            }
            // A line without a colon is a field without a value.
            At::Field => {
                self.field_begins(sink);
                if self.field == Field::Data {
                    sink.data_end();
                }
            }
            At::Colon | At::Value => {
                if self.field == Field::Data {
                    sink.data_end();
                }
            }
        }
        self.at = At::LineStart;
        self.word_len = 0;
        self.field = Field::Other;
    }
}

/// One event of a stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// The name from the `event:` line, often empty.
    pub name: String,
    /// The values of its `data:` lines, joined by line feeds.
    pub data: String,
    /// The event was larger than the limit. Its data is empty.
    pub too_large: bool,
}

/// Collects whole events. It holds at most the limit, plus the events of the last piece until they are taken.
pub struct Reader {
    splitter: Splitter,
    building: Building,
}

struct Building {
    name: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    too_large: bool,
    limit: usize,
    retry: Option<u64>,
    digits: Vec<u8>,
    ready: VecDeque<Event>,
}

/// Longer event names do not exist in any format.
const LONGEST_NAME: usize = 256;
const LONGEST_RETRY: usize = 21;

impl Reader {
    /// A reader for events of at most `limit` bytes of data.
    pub fn new(limit: usize) -> Self {
        let building = Building {
            name: Vec::new(),
            data: Vec::new(),
            has_data: false,
            too_large: false,
            limit,
            retry: None,
            digits: Vec::new(),
            ready: VecDeque::new(),
        };
        Self { splitter: Splitter::default(), building }
    }

    /// Takes the next piece of the stream. Then call [`Reader::next`] until it gives nothing.
    pub fn push(&mut self, piece: &[u8]) {
        self.splitter.push(piece, &mut self.building);
    }

    /// The stream has ended. A last event without its blank line still counts.
    pub fn finish(&mut self) {
        self.splitter.finish(&mut self.building);
    }

    /// The next complete event.
    #[expect(clippy::should_implement_trait, reason = "events also come after a None, which an iterator should not do")]
    pub fn next(&mut self) -> Option<Event> {
        self.building.ready.pop_front()
    }

    /// The server's wish from the last `retry:` line, in milliseconds.
    pub const fn retry(&self) -> Option<u64> {
        self.building.retry
    }

    /// Whether everything that was pushed belongs to a complete event.
    pub fn between_events(&self) -> bool {
        self.splitter.between_events()
    }
}

impl Building {
    fn give_up(&mut self) {
        self.too_large = true;
        self.data = Vec::new();
    }
}

impl Sink for Building {
    fn name_begins(&mut self) {
        self.name.clear();
    }

    fn name(&mut self, part: &[u8]) {
        let room = LONGEST_NAME.saturating_sub(self.name.len());
        self.name.extend_from_slice(&part[..part.len().min(room)]);
    }

    fn data(&mut self, part: &[u8]) {
        self.has_data = true;
        if self.too_large {
            return;
        }
        if self.data.len() + part.len() > self.limit {
            self.give_up();
        } else {
            self.data.extend_from_slice(part);
        }
    }

    fn data_end(&mut self) {
        self.has_data = true;
        if self.too_large {
            return;
        }
        // One more than the limit, because the last line feed is taken away again.
        if self.data.len() > self.limit {
            self.give_up();
        } else {
            self.data.push(b'\n');
        }
    }

    fn retry_begins(&mut self) {
        self.digits.clear();
    }

    fn retry(&mut self, part: &[u8]) {
        // One digit more than the largest number has, so that a longer one is none, however it is cut.
        let room = LONGEST_RETRY.saturating_sub(self.digits.len());
        self.digits.extend_from_slice(&part[..part.len().min(room)]);
    }

    fn end(&mut self) {
        if !self.digits.is_empty() {
            let digits = Some(&*self.digits).filter(|digits| digits.len() < LONGEST_RETRY);
            self.retry = digits.and_then(crate::json::plain_integer).or(self.retry);
            self.digits.clear();
        }
        let mut data = std::mem::take(&mut self.data);
        data.pop();
        if std::mem::take(&mut self.has_data) {
            self.ready.push_back(Event {
                name: String::from_utf8_lossy(&self.name).into_owned(),
                data: String::from_utf8(data).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
                too_large: self.too_large,
            });
        }
        self.name.clear();
        self.too_large = false;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn read(text: &[u8], cuts: &[usize]) -> Vec<Event> {
        let (mut reader, mut from, mut out) = (Reader::new(1 << 20), 0, vec![]);
        for cut in cuts.iter().copied().chain([text.len()]) {
            let cut = cut.clamp(from, text.len());
            reader.push(&text[from..cut]);
            out.extend(std::iter::from_fn(|| reader.next()));
            from = cut;
        }
        reader.finish();
        out.extend(std::iter::from_fn(|| reader.next()));
        out
    }

    fn event(name: &str, data: &str) -> Event {
        Event { name: name.into(), data: data.into(), too_large: false }
    }

    /// Found by fuzz/run.sh events.
    #[test]
    fn of_two_names_and_two_waits_the_last_one_counts_however_the_bytes_are_cut() {
        let text =
            b"event: one\nretry: 15\nevent: two\nretry: 30\ndata: x\n\nretry: 000000000000000000030\ndata: y\n\n";
        for step in [1, 2, 3, 7, 20, text.len()] {
            let mut reader = Reader::new(100);
            text.chunks(step).for_each(|piece| reader.push(piece));
            assert_eq!(reader.next(), Some(event("two", "x")), "{step}");
            assert_eq!(reader.next(), Some(event("", "y")), "{step}");
            assert_eq!(reader.retry(), Some(30), "a wait of 21 digits is none: {step}");
        }
    }

    #[test]
    fn every_legal_way_to_write_an_event() {
        let text = "\u{feff}: a comment\n\nevent: one\ndata: {}\n\ndata:x\ndata: y\ndata\ndata:  z\n\nid: 4\nevent: nothing\n\n\
                    foo: bar\nretry: 1500\ndata: \n\n:\n\ndata: last";
        let wanted = [event("one", "{}"), event("", "x\ny\n\n z"), event("", ""), event("", "last")];
        for ending in ["\n", "\r\n", "\r"] {
            assert_eq!(read(text.replace('\n', ending).as_bytes(), &[]), wanted, "{ending:?}");
        }
    }

    #[test]
    fn a_large_event_costs_nothing_and_the_next_one_is_read() {
        let mut reader = Reader::new(100);
        reader.push(b"event: big\ndata: ");
        for _ in 0..10_000 {
            reader.push(&[b'x'; 1000]);
            assert!(reader.building.data.capacity() <= 200);
        }
        reader.push(b"\n\ndata: small\n\n");
        let big = reader.next().unwrap();
        assert!(big.too_large && big.data.is_empty() && big.name == "big");
        assert_eq!(reader.next().unwrap(), event("", "small"));
        reader.push(format!("data: {}\n\n", "y".repeat(100)).as_bytes());
        assert_eq!(reader.next().unwrap().data.len(), 100);
        reader.push(&b"data\n".repeat(500));
        reader.push(b"\n");
        assert!(reader.next().unwrap().too_large);
    }

    #[test]
    fn retry_and_the_place_between_events() {
        let mut reader = Reader::new(100);
        assert!(reader.between_events());
        for (piece, between) in [("retry: 1", false), ("000\n", false), ("\n", true), (": c", false), ("\n", true)] {
            reader.push(piece.as_bytes());
            assert_eq!(reader.between_events(), between, "{piece:?}");
        }
        assert_eq!(reader.retry(), Some(1000));
        reader.push(b"data: a\r\n\r");
        assert!(!reader.between_events());
        reader.push(b"\n");
        assert!(reader.between_events());
        assert_eq!(reader.next().unwrap().data, "a");
    }

    proptest! {
        #[test]
        fn any_split_gives_the_same_events(
            lines in proptest::collection::vec("(data|event|id|:|da|datax|retry)?(: ?)?[ a-zé:]{0,8}", 0..30),
            endings in proptest::collection::vec(prop_oneof![Just("\n"), Just("\r\n"), Just("\r"), Just("\n\n")], 30),
            mut cuts in proptest::collection::vec(0_usize..500, 0..60),
        ) {
            let text: String = lines.iter().zip(&endings).flat_map(|(line, end)| [line.as_str(), end]).collect();
            cuts.sort_unstable();
            prop_assert_eq!(read(text.as_bytes(), &[]), read(text.as_bytes(), &cuts));
        }

        #[test]
        fn random_bytes_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..300)) {
            read(&raw, &[1, 50]);
        }
    }
}
