//! A JSON reader for text that arrives in pieces. It never keeps a value: strings are counted, and only their first
//! bytes stay in one small buffer that is used again for the next string.

use super::plain_run;
use super::text::hex4;

/// How much of a string is kept for the sink.
pub(crate) const HEAD: usize = 256;
/// How many levels a path can name. Values further down are read, but nobody is told.
const STEPS: usize = 12;
/// How many levels are checked, one bit for each. Below them only brackets and strings are looked at, so no nesting
/// ends the reading: the model writes the inputs of tools, and a customer can ask it for any depth.
const CHECKED: usize = 64;

/// The step of a path that stands for "an item of an array".
pub(crate) const ITEM: u8 = 255;
/// The step for a key the sink does not know.
pub(crate) const OTHER: u8 = 0;

/// A value that is not an object or array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Leaf<'a> {
    /// The first bytes of a string, and the length of the whole string without escapes.
    Text {
        head: &'a [u8],
        len: u64,
    },
    Number(&'a [u8]),
    Bool(bool),
    Null,
}

/// Is told what was read, and where it stood.
pub(crate) trait Sink {
    /// The number of a key in this sink's paths; [`OTHER`] when it does not matter.
    fn step(key: &[u8]) -> u8;
    fn leaf(&mut self, path: &[u8], leaf: Leaf<'_>);
    fn open(&mut self, _path: &[u8]) {}
    /// An object or array ended; `len` is its length in the text.
    fn close(&mut self, _path: &[u8], _len: u64) {}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum At {
    #[default]
    Value,
    /// Directly after `[`.
    FirstItem,
    /// Directly after `{`.
    FirstKey,
    Key,
    Colon,
    /// After a value inside a container.
    Next,
    Text,
    Escape,
    Unicode,
    /// Inside a number or one of the three words.
    Plain,
    /// Below the checked levels, outside a string.
    Deep,
    DeepText,
    DeepEscape,
    /// The value is complete.
    Done,
    Lost,
}

/// The state between two pieces. Its size never changes.
pub(crate) struct Push {
    at: At,
    /// The string that is being read is a key.
    in_key: bool,
    depth: usize,
    /// One bit for each open container, 1 for an object.
    objects: u64,
    /// Open containers below the checked levels.
    buried: u64,
    steps: [u8; STEPS],
    starts: [u64; STEPS],
    /// Bytes read before the current piece.
    before: u64,
    head: [u8; HEAD],
    kept: usize,
    len: u64,
    digits: [u8; 4],
    digit: usize,
    /// The first half of a surrogate pair.
    high: Option<u32>,
}

impl Default for Push {
    fn default() -> Self {
        Self {
            at: At::Value,
            in_key: false,
            depth: 0,
            objects: 0,
            buried: 0,
            steps: [OTHER; STEPS],
            starts: [0; STEPS],
            before: 0,
            head: [0; HEAD],
            kept: 0,
            len: 0,
            digits: [0; 4],
            digit: 0,
            high: None,
        }
    }
}

impl Push {
    /// Starts a new text.
    pub fn reset(&mut self) {
        self.at = At::Value;
        self.in_key = false;
        self.depth = 0;
        self.buried = 0;
        self.before = 0;
        self.begin_text();
    }

    /// Whether one whole value was read.
    pub fn done(&self) -> bool {
        self.at == At::Done
    }

    /// Whether anything of a value was read.
    pub fn started(&self) -> bool {
        self.depth > 0 || self.at != At::Value
    }

    pub fn feed<S: Sink>(&mut self, piece: &[u8], sink: &mut S) {
        let mut pos = 0;
        while let Some(&byte) = piece.get(pos) {
            match self.at {
                At::Text => {
                    pos = self.text(piece, pos, sink);
                    continue;
                }
                At::Plain => {
                    if matches!(byte, b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'+' | b'-' | b'.') {
                        self.keep(&[byte]);
                    } else {
                        // This byte does not belong to the word, so it is looked at again.
                        self.end_plain(sink);
                        continue;
                    }
                }
                At::Deep => self.deep(byte),
                At::DeepText => {
                    pos = plain_run(piece, pos);
                    match piece.get(pos) {
                        Some(b'"') => self.at = At::Deep,
                        Some(b'\\') => self.at = At::DeepEscape,
                        _ => {}
                    }
                }
                At::DeepEscape => self.at = At::DeepText,
                At::Escape => self.escape(byte),
                At::Unicode => self.unicode(byte),
                At::Lost => break,
                _ => {
                    if !matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
                        self.structure(byte, self.before + pos as u64, sink);
                    }
                }
            }
            pos += 1;
        }
        self.before += piece.len() as u64;
    }

    /// The text is over. Only a number that is the whole text still waits for this.
    pub fn finish<S: Sink>(&mut self, sink: &mut S) {
        if self.at == At::Plain {
            self.end_plain(sink);
        }
    }

    fn structure<S: Sink>(&mut self, byte: u8, position: u64, sink: &mut S) {
        match (self.at, byte) {
            (At::Value | At::FirstItem, b'{') => self.push(true, position, sink),
            (At::Value | At::FirstItem, b'[') => self.push(false, position, sink),
            (At::FirstItem, b']') | (At::FirstKey, b'}') => self.pop(position, sink),
            (At::Next, b']') if !self.in_object() => self.pop(position, sink),
            (At::Next, b'}') if self.in_object() => self.pop(position, sink),
            (At::Next, b',') => self.at = if self.in_object() { At::Key } else { At::Value },
            (At::Colon, b':') => self.at = At::Value,
            (At::Value | At::FirstItem, b'"') => self.start_text(false),
            (At::Key | At::FirstKey, b'"') => self.start_text(true),
            (At::Value | At::FirstItem, b'-' | b'0'..=b'9' | b't' | b'f' | b'n') => {
                self.begin_text();
                self.keep(&[byte]);
                self.at = At::Plain;
            }
            _ => self.at = At::Lost,
        }
    }

    fn in_object(&self) -> bool {
        self.depth > 0 && self.objects >> (self.depth - 1) & 1 == 1
    }

    /// The path of a value inside the innermost container. `None` when it is too deep to have one.
    fn path(&self, depth: usize) -> Option<&[u8]> {
        self.steps.get(..depth)
    }

    fn push<S: Sink>(&mut self, object: bool, position: u64, sink: &mut S) {
        if self.depth >= CHECKED {
            self.buried = 1;
            self.at = At::Deep;
            return;
        }
        if let Some(path) = self.path(self.depth) {
            sink.open(path);
        }
        let mark = 1 << self.depth;
        self.objects = if object { self.objects | mark } else { self.objects & !mark };
        if let (Some(step), Some(start)) = (self.steps.get_mut(self.depth), self.starts.get_mut(self.depth)) {
            *step = if object { OTHER } else { ITEM };
            *start = position;
        }
        self.depth += 1;
        self.at = if object { At::FirstKey } else { At::FirstItem };
    }

    fn pop<S: Sink>(&mut self, position: u64, sink: &mut S) {
        self.depth -= 1;
        if let (Some(path), Some(start)) = (self.path(self.depth), self.starts.get(self.depth)) {
            sink.close(path, position + 1 - start);
        }
        self.after_value();
    }

    /// A byte below the checked levels.
    fn deep(&mut self, byte: u8) {
        match byte {
            b'"' => self.at = At::DeepText,
            b'{' | b'[' => self.buried += 1,
            b'}' | b']' => {
                self.buried -= 1;
                if self.buried == 0 {
                    self.after_value();
                }
            }
            _ => {}
        }
    }

    fn after_value(&mut self) {
        self.at = if self.depth == 0 { At::Done } else { At::Next };
    }

    fn begin_text(&mut self) {
        self.kept = 0;
        self.len = 0;
        self.high = None;
    }

    fn start_text(&mut self, key: bool) {
        self.begin_text();
        self.in_key = key;
        self.at = At::Text;
    }

    fn keep(&mut self, bytes: &[u8]) {
        self.len += bytes.len() as u64;
        let room = HEAD - self.kept;
        let taken = &bytes[..bytes.len().min(room)];
        self.head[self.kept..self.kept + taken.len()].copy_from_slice(taken);
        self.kept += taken.len();
    }

    fn keep_char(&mut self, sign: char) {
        self.keep(sign.encode_utf8(&mut [0; 4]).as_bytes());
    }

    /// A first half that never got its second one.
    fn end_pair(&mut self) {
        if self.high.take().is_some() {
            self.keep_char(char::REPLACEMENT_CHARACTER);
        }
    }

    fn text<S: Sink>(&mut self, piece: &[u8], pos: usize, sink: &mut S) -> usize {
        let end = plain_run(piece, pos);
        if end > pos {
            self.end_pair();
            self.keep(&piece[pos..end]);
        }
        match piece.get(end) {
            None => return end,
            Some(b'"') => {
                self.end_pair();
                self.end_text(sink);
            }
            Some(b'\\') => self.at = At::Escape,
            // Not allowed in JSON, but nothing here depends on it.
            Some(&other) => self.keep(&[other]),
        }
        end + 1
    }

    fn end_text<S: Sink>(&mut self, sink: &mut S) {
        if self.in_key {
            // A longer key is none of ours; its first bytes may look like one.
            let whole = self.len == self.kept as u64;
            let step = if whole { S::step(&self.head[..self.kept]) } else { OTHER };
            if let Some(place) = self.steps.get_mut(self.depth - 1) {
                *place = step;
            }
            self.at = At::Colon;
            return;
        }
        if let Some(path) = self.path(self.depth) {
            sink.leaf(path, Leaf::Text { head: &self.head[..self.kept], len: self.len });
        }
        self.after_value();
    }

    fn escape(&mut self, byte: u8) {
        self.at = At::Text;
        if byte == b'u' {
            self.digit = 0;
            self.at = At::Unicode;
            return;
        }
        self.end_pair();
        self.keep(&[match byte {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'b' => 8,
            b'f' => 12,
            other => other,
        }]);
    }

    fn unicode(&mut self, byte: u8) {
        self.digits[self.digit] = byte;
        self.digit += 1;
        if self.digit < self.digits.len() {
            return;
        }
        self.at = At::Text;
        let Some(code) = hex4(&self.digits) else {
            self.at = At::Lost;
            return;
        };
        match (self.high.take(), code) {
            (Some(high), 0xDC00..0xE000) => {
                let sign = char::from_u32(0x10000 + ((high - 0xD800) << 10) + (code - 0xDC00));
                self.keep_char(sign.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            (first, _) => {
                self.high = first;
                self.end_pair();
                if (0xD800..0xDC00).contains(&code) {
                    self.high = Some(code);
                } else {
                    self.keep_char(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
            }
        }
    }

    fn end_plain<S: Sink>(&mut self, sink: &mut S) {
        let word = &self.head[..self.kept];
        let leaf = match word {
            b"true" => Leaf::Bool(true),
            b"false" => Leaf::Bool(false),
            b"null" => Leaf::Null,
            number if number.first().is_some_and(|b| *b == b'-' || b.is_ascii_digit()) => Leaf::Number(number),
            _ => {
                self.at = At::Lost;
                return;
            }
        };
        if let Some(path) = self.path(self.depth) {
            sink.leaf(path, leaf);
        }
        self.after_value();
    }
}

/// Whether the text is one complete value of any depth. The grammar is checked only in its upper levels.
pub(crate) fn is_complete(text: &[u8]) -> bool {
    struct Nobody;
    impl Sink for Nobody {
        fn step(_: &[u8]) -> u8 {
            OTHER
        }
        fn leaf(&mut self, _: &[u8], _: Leaf<'_>) {}
    }
    let mut push = Push::default();
    push.feed(text, &mut Nobody);
    push.finish(&mut Nobody);
    push.done()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::Value;

    use super::*;

    /// Writes down everything it is told.
    #[derive(Default, Debug, PartialEq)]
    struct Log(Vec<String>);

    impl Sink for Log {
        fn step(key: &[u8]) -> u8 {
            match key {
                b"a" => 1,
                b"b" => 2,
                b"\xc3\xa9" => 3,
                _ => OTHER,
            }
        }

        fn leaf(&mut self, path: &[u8], leaf: Leaf<'_>) {
            self.0.push(match leaf {
                Leaf::Text { head, len } => format!("{path:?} {len} {}", String::from_utf8_lossy(head)),
                Leaf::Number(n) => format!("{path:?} #{}", String::from_utf8_lossy(n)),
                other => format!("{path:?} {other:?}"),
            });
        }

        fn close(&mut self, path: &[u8], len: u64) {
            self.0.push(format!("{path:?} end {len}"));
        }
    }

    fn read(text: &[u8], cuts: &[usize]) -> (Vec<String>, bool) {
        let (mut push, mut log, mut from) = (Push::default(), Log::default(), 0);
        for cut in cuts {
            let cut = (*cut).clamp(from, text.len());
            push.feed(&text[from..cut], &mut log);
            from = cut;
        }
        push.feed(&text[from..], &mut log);
        push.finish(&mut log);
        (log.0, push.done())
    }

    #[test]
    fn tells_paths_and_lengths() {
        let text = r#"{"a":[1,{"b":"x\u00e9\ud83d\ude42"}], "\u00e9" : {"zz":true}, "a":null}"#;
        let (log, done) = read(text.as_bytes(), &[]);
        assert!(done);
        assert_eq!(
            log,
            [
                "[1, 255] #1",
                "[1, 255, 2] 7 xé🙂",
                "[1, 255] end 27",
                "[1] end 31",
                "[3, 0] Bool(true)",
                "[3] end 11",
                "[1] Null",
                "[] end 71",
            ]
        );
    }

    #[test]
    fn long_strings_keep_only_their_beginning() {
        let mut push = Push::default();
        let mut log = Log::default();
        push.feed(b"\"", &mut log);
        for _ in 0..1000 {
            push.feed(&[b'k'; 999], &mut log);
        }
        push.feed(b"\"", &mut log);
        assert_eq!(log.0, [format!("[] 999000 {}", "k".repeat(HEAD))]);
        assert!(std::mem::size_of::<Push>() < 600);
    }

    #[test]
    fn what_is_not_json_is_given_up_quietly() {
        for bad in ["[1}", "{1:2}", "{\"a\" 1}", "[tru]", "]", "\"\\uZZZZ\"", "{} {}", &"[".repeat(600)] {
            let (_, done) = read(bad.as_bytes(), &[]);
            assert!(!done, "{bad}");
        }
        assert!(read(b"12", &[1]).1);
    }

    #[test]
    fn no_depth_ends_the_reading() {
        for levels in [1, 12, 63, 64, 65, 100, 600, 100_000] {
            for inner in ["1", r#""}]\"}\\""#, r#"{"x":["}"]}"#, "[]"] {
                let deep = format!("{}{inner}{}", r#"{"z":["#.repeat(levels / 2), "]}".repeat(levels / 2));
                let text = format!(r#"[{{"z":{deep}}},{{"a":"after"}}]"#);
                let (log, done) = read(text.as_bytes(), &[text.len() / 2, text.len() / 2 + 1]);
                assert!(done, "{levels} {inner}");
                assert!(log.contains(&"[255, 1] 5 after".to_owned()), "{levels} {inner}");
            }
        }
    }

    fn tree() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i32>().prop_map(Value::from),
            any::<String>().prop_map(Value::from),
        ];
        leaf.prop_recursive(5, 60, 6, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 0..5).prop_map(Value::from),
                proptest::collection::vec(("[abcé]{0,2}", inner), 0..5)
                    .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    proptest! {
        #[test]
        fn any_split_tells_the_same(value in tree(), mut cuts in proptest::collection::vec(0_usize..400, 0..30)) {
            let text = value.to_string();
            cuts.sort_unstable();
            let whole = read(text.as_bytes(), &[]);
            prop_assert!(whole.1);
            prop_assert_eq!(whole, read(text.as_bytes(), &cuts));
        }

        #[test]
        fn random_bytes_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..200)) {
            read(&raw, &[7, 30]);
        }

        #[test]
        fn escaped_text_has_its_real_length(text in any::<String>()) {
            let units: String = text.encode_utf16().map(|u| format!("\\u{u:04x}")).collect();
            let (log, _) = read(format!("\"{units}\"").as_bytes(), &[]);
            let start = format!("[] {} ", text.len());
            prop_assert!(log[0].starts_with(&start), "{:?}", log);
        }
    }
}
