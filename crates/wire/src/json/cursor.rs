use super::Span;
use super::text::hex4;

/// Deeper nesting is refused. The common JSON readers stop at the same depth.
pub(crate) const MAX_DEPTH: usize = 128;

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGHS: u64 = 0x8080_8080_8080_8080;

/// What a value is, seen from its first byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// `{…}`
    Object,
    /// `[…]`
    Array,
    /// `"…"`
    Text,
    /// Any number.
    Number,
    /// `true`
    True,
    /// `false`
    False,
    /// `null`
    #[default]
    Null,
}

/// The text is not JSON, at this byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Broken {
    pub at: usize,
    pub deep: bool,
}

/// A string: the bytes between the quotes, and how long it is once the escapes are resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Text {
    pub span: Span,
    pub escaped: bool,
    pub len: u64,
}

/// Reads a JSON text from the front. Every step checks the grammar, nothing is copied.
pub(crate) struct Cursor<'a> {
    text: &'a [u8],
    pos: usize,
    depth: usize,
}

type Read<T> = Result<T, Broken>;

impl<'a> Cursor<'a> {
    pub const fn new(text: &'a [u8]) -> Self {
        Self { text, pos: 0, depth: 0 }
    }

    /// A cursor that starts at a value in the middle of a text that was read before.
    pub const fn at(text: &'a [u8], pos: usize) -> Self {
        Self { text, pos, depth: 0 }
    }

    pub const fn pos(&self) -> usize {
        self.pos
    }

    #[inline]
    const fn broken<T>(&self) -> Read<T> {
        Err(Broken { at: self.pos, deep: false })
    }

    #[inline]
    fn peek(&self) -> Read<u8> {
        self.text.get(self.pos).copied().ok_or(Broken { at: self.pos, deep: false })
    }

    #[inline]
    fn space(&mut self) {
        while let Some(b' ' | b'\n' | b'\r' | b'\t') = self.text.get(self.pos) {
            self.pos += 1;
        }
    }

    /// The kind of the value that comes next. The cursor then stands on its first byte.
    #[inline]
    pub fn kind(&mut self) -> Read<Kind> {
        self.space();
        match self.peek()? {
            b'{' => Ok(Kind::Object),
            b'[' => Ok(Kind::Array),
            b'"' => Ok(Kind::Text),
            b'-' | b'0'..=b'9' => Ok(Kind::Number),
            b't' => Ok(Kind::True),
            b'f' => Ok(Kind::False),
            b'n' => Ok(Kind::Null),
            _ => self.broken(),
        }
    }

    /// Reads a string.
    #[inline]
    pub fn text(&mut self) -> Read<Text> {
        self.space();
        if self.peek()? != b'"' {
            return self.broken();
        }
        self.pos += 1;
        let start = self.pos;
        let mut shorter = 0;
        let mut escaped = false;
        loop {
            self.pos = plain_run(self.text, self.pos);
            match self.peek()? {
                b'"' => break,
                b'\\' => {
                    escaped = true;
                    shorter += self.escape()?;
                }
                // Control characters have to be escaped.
                _ => return self.broken(),
            }
        }
        let span = Span::new(start, self.pos);
        self.pos += 1;
        Ok(Text { span, escaped, len: (span.len() - shorter) as u64 })
    }

    /// Steps over one escape and tells how many bytes shorter its character is.
    fn escape(&mut self) -> Read<usize> {
        match self.text.get(self.pos + 1) {
            Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                self.pos += 2;
                Ok(1)
            }
            Some(b'u') => match self.text.get(self.pos + 2..self.pos + 6).and_then(hex4) {
                Some(code) => {
                    self.pos += 6;
                    // Each half of a surrogate pair stands for two of the four bytes.
                    Ok(match code {
                        0..0x80 => 5,
                        0x80..0x800 | 0xD800..0xE000 => 4,
                        _ => 3,
                    })
                }
                None => self.broken(),
            },
            _ => self.broken(),
        }
    }

    /// Steps over the number the cursor stands on.
    pub fn number(&mut self) -> Read<()> {
        if self.peek()? == b'-' {
            self.pos += 1;
        }
        if self.peek()? == b'0' {
            self.pos += 1;
        } else {
            self.digits()?;
        }
        if self.text.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            self.digits()?;
        }
        if let Some(b'e' | b'E') = self.text.get(self.pos) {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.text.get(self.pos) {
                self.pos += 1;
            }
            self.digits()?;
        }
        Ok(())
    }

    fn digits(&mut self) -> Read<()> {
        let start = self.pos;
        while let Some(b'0'..=b'9') = self.text.get(self.pos) {
            self.pos += 1;
        }
        if self.pos == start { self.broken() } else { Ok(()) }
    }

    fn word(&mut self, word: &[u8]) -> Read<()> {
        if self.text.get(self.pos..self.pos + word.len()) == Some(word) {
            self.pos += word.len();
            return Ok(());
        }
        self.broken()
    }

    /// Steps into the object or array the cursor stands on.
    #[inline]
    pub fn enter(&mut self) -> Read<()> {
        if self.depth >= MAX_DEPTH {
            return Err(Broken { at: self.pos, deep: true });
        }
        self.depth += 1;
        self.pos += 1;
        Ok(())
    }

    /// The next key of the object that was entered; the cursor then stands before its value. `None` ends the object.
    #[inline]
    pub fn key(&mut self, first: &mut bool) -> Read<Option<Text>> {
        self.space();
        match (self.peek()?, std::mem::take(first)) {
            (b'}', _) => {
                self.pos += 1;
                self.depth -= 1;
                return Ok(None);
            }
            (b',', false) => self.pos += 1,
            (_, true) => {}
            _ => return self.broken(),
        }
        self.name().map(Some)
    }

    #[inline]
    fn name(&mut self) -> Read<Text> {
        let name = self.text()?;
        self.space();
        if self.peek()? != b':' {
            return self.broken();
        }
        self.pos += 1;
        Ok(name)
    }

    /// Whether the array that was entered has a further item; the cursor then stands before it.
    #[inline]
    pub fn item(&mut self, first: &mut bool) -> Read<bool> {
        self.space();
        match (self.peek()?, std::mem::take(first)) {
            (b']', _) => {
                self.pos += 1;
                self.depth -= 1;
                Ok(false)
            }
            (b',', false) => {
                self.pos += 1;
                Ok(true)
            }
            (_, true) => Ok(true),
            _ => self.broken(),
        }
    }

    /// Steps over one whole value and tells where it stands.
    #[inline]
    pub fn skip(&mut self) -> Read<Span> {
        let kind = self.kind()?;
        let start = self.pos;
        if matches!(kind, Kind::Object | Kind::Array) {
            self.skip_container()?;
        } else {
            self.scalar(kind)?;
        }
        Ok(Span::new(start, self.pos))
    }

    /// The same for a text that was checked before: only brackets and strings are looked at, which takes a third of the
    /// time. A conversion steps over a large value once for each level around it.
    pub fn pass(&mut self) -> Read<Span> {
        let kind = self.kind()?;
        if !matches!(kind, Kind::Object | Kind::Array) {
            return self.skip();
        }
        let start = self.pos;
        let mut open = 0_usize;
        loop {
            match self.peek()? {
                b'{' | b'[' => open += 1,
                b'}' | b']' => open = open.saturating_sub(1),
                b'"' => {
                    self.text()?;
                    continue;
                }
                _ => {}
            }
            self.pos += 1;
            if open == 0 {
                return Ok(Span::new(start, self.pos));
            }
        }
    }

    #[inline]
    fn scalar(&mut self, kind: Kind) -> Read<()> {
        match kind {
            Kind::Text => self.text().map(|_| ()),
            Kind::Number => self.number(),
            Kind::True => self.word(b"true"),
            Kind::False => self.word(b"false"),
            Kind::Null | Kind::Object | Kind::Array => self.word(b"null"),
        }
    }

    /// A loop with one bit for each open container, because recursion is slower. 1 stands for an object.
    fn skip_container(&mut self) -> Read<()> {
        let mut kinds = 0_u128;
        let mut open = 0_usize;
        loop {
            let kind = self.kind()?;
            if matches!(kind, Kind::Object | Kind::Array) {
                if self.depth + open >= MAX_DEPTH {
                    return Err(Broken { at: self.pos, deep: true });
                }
                self.pos += 1;
                self.space();
                let object = kind == Kind::Object;
                if self.peek()? == if object { b'}' } else { b']' } {
                    self.pos += 1;
                } else {
                    kinds = kinds << 1 | u128::from(object);
                    open += 1;
                    if object {
                        self.name()?;
                    }
                    continue;
                }
            } else {
                self.scalar(kind)?;
            }
            loop {
                if open == 0 {
                    return Ok(());
                }
                self.space();
                let object = kinds & 1 == 1;
                match self.peek()? {
                    b',' => {
                        self.pos += 1;
                        if object {
                            self.name()?;
                        }
                        break;
                    }
                    b'}' if object => {}
                    b']' if !object => {}
                    _ => return self.broken(),
                }
                self.pos += 1;
                kinds >>= 1;
                open -= 1;
            }
        }
    }

    /// Whether the container that was entered ends here already.
    pub fn closes(&mut self, bracket: u8) -> bool {
        self.space();
        self.peek() == Ok(bracket)
    }

    /// Checks that nothing but white space follows.
    pub fn end(&mut self) -> Read<()> {
        self.space();
        if self.pos == self.text.len() { Ok(()) } else { self.broken() }
    }
}

/// The first position from `pos` on with a quote, a backslash or a control character; the end if there is none.
/// It looks at eight bytes at a time, so pictures inside a body cost next to nothing.
#[inline]
pub(crate) fn plain_run(text: &[u8], pos: usize) -> usize {
    let rest = text.get(pos..).unwrap_or_default();
    let (words, tail) = rest.as_chunks::<8>();
    for (index, word) in words.iter().enumerate() {
        let word = u64::from_le_bytes(*word);
        let quote = zero(word ^ (ONES * 0x22));
        let slash = zero(word ^ (ONES * 0x5C));
        let control = word.wrapping_sub(ONES * 0x20) & !word & HIGHS;
        // The lowest mark is always a real one, a borrow can only add marks above it.
        let marks = quote | slash | control;
        if marks != 0 {
            return pos + index * 8 + (marks.trailing_zeros() / 8) as usize;
        }
    }
    let before = pos + words.len() * 8;
    before + tail.iter().position(|b| matches!(b, b'"' | b'\\' | 0..0x20)).unwrap_or(tail.len())
}

const fn zero(word: u64) -> u64 {
    word.wrapping_sub(ONES) & !word & HIGHS
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::super::unescape;
    use super::*;

    fn valid(text: &[u8]) -> bool {
        let mut cursor = Cursor::new(text);
        cursor.skip().and_then(|_| cursor.end()).is_ok()
    }

    #[test]
    fn grammar() {
        for good in [
            "{}",
            "[]",
            " [ 1 , -2.5e+3 , 0 , true , false , null , \"\" ] ",
            r#"{"a":{"b":[[],{}]},"c":"\u00e9\n"}"#,
            "0",
            "-0.0E-1",
        ] {
            assert!(valid(good.as_bytes()), "{good}");
        }
        for bad in [
            "",
            "{",
            "[1,]",
            "{\"a\"}",
            "{\"a\":}",
            "{\"a\":1,}",
            "{a:1}",
            "01",
            "1.",
            "1e",
            "-",
            "+1",
            "tru",
            "nul",
            "\"\n\"",
            "\"\\x\"",
            "\"\\u12\"",
            "[1}",
            "{\"a\":1]",
            "[,1]",
            "1 2",
            "[1 2]",
            "NaN",
            "'a'",
        ] {
            assert!(!valid(bad.as_bytes()), "{bad}");
        }
    }

    #[test]
    fn too_deep_is_said() {
        let nested = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(valid(nested(MAX_DEPTH).as_bytes()));
        let err = Cursor::new(nested(MAX_DEPTH + 1).as_bytes()).skip().unwrap_err();
        assert!(err.deep);
    }

    #[test]
    fn plain_runs_stop_at_the_first_special_byte() {
        for len in 0..40 {
            for special in [b'"', b'\\', 0, 0x1f] {
                let mut text = vec![b'x'; 40];
                text[len] = special;
                assert_eq!(plain_run(&text, 0), len);
            }
        }
        assert_eq!(plain_run("aé🙂 \u{7f}\u{80}".as_bytes(), 0), 11);
        assert_eq!(plain_run(b"abc", 9), 9);
    }

    proptest! {
        #[test]
        fn agrees_with_serde_on_random_bytes(text in "[\\[\\]{}\",:0-9a-c\\\\u.eE+\\-tfn \\n]{0,40}") {
            prop_assert_eq!(valid(text.as_bytes()), serde_json::from_str::<serde_json::Value>(&text).is_ok()
                // serde refuses numbers out of range and broken surrogates, the grammar does not
                || (valid(text.as_bytes()) && (text.contains(['e', 'E']) || text.contains("\\u"))));
        }

        #[test]
        fn length_of_a_text_is_the_length_without_escapes(text in any::<String>()) {
            for quoted in [serde_json::to_string(&text).unwrap(), ascii(&text)] {
                let read = Cursor::new(quoted.as_bytes()).text().unwrap();
                prop_assert_eq!(read.len, text.len() as u64);
                prop_assert_eq!(unescape(read.span.of(quoted.as_bytes())), text.as_str());
            }
        }

        #[test]
        fn passing_and_skipping_end_at_the_same_place(text in "[\\[\\]{}\",:0-9a-c\\\\ ]{0,30}") {
            let mut cursor = Cursor::new(text.as_bytes());
            if let Ok(span) = cursor.skip() {
                prop_assert_eq!(Cursor::new(text.as_bytes()).pass(), Ok(span));
            }
            let nested = format!("[{{\"a\":[{}],\"b\":{{}}}},[]]", serde_json::to_string(&text).unwrap());
            prop_assert_eq!(Cursor::new(nested.as_bytes()).pass(), Cursor::new(nested.as_bytes()).skip());
        }

        #[test]
        fn never_panics(text in proptest::collection::vec(any::<u8>(), 0..60)) {
            let _ = valid(&text);
            let _ = Cursor::new(&text).pass();
        }
    }

    /// The text with every character written as `\uXXXX`.
    fn ascii(text: &str) -> String {
        let units: String = text.encode_utf16().map(|u| format!("\\u{u:04x}")).collect();
        format!("\"{units}\"")
    }
}
