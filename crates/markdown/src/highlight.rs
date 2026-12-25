//! Colours for the languages our documentation shows.
//!
//! One small reader for all of them. It does not check a program; it finds words, strings, numbers and comments. For a
//! language it does not know, the whole text is plain.

/// What a piece of code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Colour {
    /// A word of the language, a header name, a method.
    Keyword,
    /// A string.
    String,
    /// A number.
    Number,
    /// A comment.
    Comment,
    /// Everything else.
    Plain,
}

/// A piece of code in one colour. All pieces together are the whole text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece<'a> {
    /// The code.
    pub text: &'a str,
    /// Its colour.
    pub colour: Colour,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Bash,
    Json,
    Python,
    Script,
    Rust,
    Toml,
}

/// Colours `code`. `language` is the word after the fence, in any case.
pub fn highlight<'a>(language: &str, code: &'a str) -> Vec<Piece<'a>> {
    let mut out = Pieces { code, start: 0, out: Vec::new() };
    let kind = match language.to_ascii_lowercase().as_str() {
        "bash" | "sh" | "shell" | "zsh" | "console" | "curl" | "dotenv" | "env" => Kind::Bash,
        "json" | "jsonc" | "json5" | "jsonl" => Kind::Json,
        "python" | "py" => Kind::Python,
        "javascript" | "js" | "jsx" | "mjs" | "node" | "typescript" | "ts" | "tsx" => Kind::Script,
        "rust" | "rs" => Kind::Rust,
        "toml" | "ini" => Kind::Toml,
        "http" => {
            http(&mut out);
            return out.out;
        }
        _ => {
            out.plain_to(code.len());
            return out.out;
        }
    };
    read(kind, &mut out, 0);
    out.out
}

struct Pieces<'a> {
    code: &'a str,
    /// Everything before it has been given out.
    start: usize,
    out: Vec<Piece<'a>>,
}

impl Pieces<'_> {
    fn plain_to(&mut self, end: usize) {
        self.to(end, Colour::Plain);
    }

    fn to(&mut self, end: usize, colour: Colour) {
        if end > self.start {
            self.out.push(Piece { text: &self.code[self.start..end], colour });
            self.start = end;
        }
    }

    fn mark(&mut self, from: usize, to: usize, colour: Colour) {
        self.plain_to(from);
        self.to(to, colour);
    }
}

impl Kind {
    fn words(self) -> &'static [&'static str] {
        match self {
            Self::Bash => &[
                "case", "cd", "do", "done", "echo", "elif", "else", "esac", "exit", "export", "fi", "for", "function",
                "if", "in", "local", "return", "set", "source", "then", "unset", "until", "while",
            ],
            Self::Json | Self::Toml => &["false", "null", "true"],
            Self::Python => &[
                "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
                "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
            ],
            Self::Script => &[
                "as",
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "delete",
                "do",
                "else",
                "enum",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "import",
                "in",
                "instanceof",
                "interface",
                "let",
                "new",
                "null",
                "of",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "type",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "yield",
            ],
            Self::Rust => &[
                "Self", "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
                "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
                "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
                "while",
            ],
        }
    }

    fn is_word(self, word: &str) -> bool {
        self.words().binary_search(&word).is_ok()
    }

    /// Whether a comment starts at `at`, and where it ends.
    fn comment(self, bytes: &[u8], at: usize) -> Option<usize> {
        let hash = match self {
            // `#` inside a word, as in `$#` or an address, is no comment.
            Self::Bash => at == 0 || matches!(bytes[at - 1], b' ' | b'\t' | b'\n' | b';'),
            Self::Python | Self::Toml => true,
            _ => false,
        };
        match &bytes[at..] {
            [b'#', ..] if hash => Some(line_end(bytes, at)),
            [b'/', b'/', ..] if matches!(self, Self::Script | Self::Rust | Self::Json) => Some(line_end(bytes, at)),
            [b'/', b'*', ..] if matches!(self, Self::Script | Self::Rust | Self::Json) => {
                Some(find(bytes, at + 2, b"*/").map_or(bytes.len(), |i| i + 2))
            }
            _ => None,
        }
    }

    /// Whether a string starts at `at`, and where it ends.
    fn string(self, bytes: &[u8], at: usize) -> Option<usize> {
        let quote = bytes[at];
        let known = match self {
            Self::Json => quote == b'"',
            Self::Script => matches!(quote, b'"' | b'\'' | b'`'),
            _ => matches!(quote, b'"' | b'\''),
        };
        if !known {
            return None;
        }
        if matches!(self, Self::Python | Self::Toml) && bytes[at..].starts_with(&[quote; 3]) {
            return Some(triple_end(bytes, at + 3, quote));
        }
        if self == Self::Rust && quote == b'\'' {
            return char_end(bytes, at);
        }
        let escapes = !(quote == b'\'' && matches!(self, Self::Bash | Self::Toml));
        let lines = self == Self::Bash || self == Self::Rust || quote == b'`';
        Some(quoted_end(bytes, at + 1, quote, escapes, lines))
    }
}

fn read(kind: Kind, out: &mut Pieces<'_>, from: usize) {
    let code = out.code;
    let bytes = code.as_bytes();
    let mut at = from;
    let mut line_start = true;
    while let Some(&byte) = bytes.get(at) {
        if let Some(end) = kind.comment(bytes, at) {
            out.mark(at, end, Colour::Comment);
            at = end;
        } else if let Some(end) = kind.string(bytes, at) {
            out.mark(at, end, Colour::String);
            at = end;
        } else if kind == Kind::Toml && line_start && byte == b'[' {
            let end = line_end(bytes, at);
            let end = bytes[at..end].iter().rposition(|b| *b == b']').map_or(end, |i| at + i + 1);
            out.mark(at, end, Colour::Keyword);
            at = end;
        } else if byte.is_ascii_digit() {
            let end = number_end(bytes, at);
            // `claude-3` and `sk-1` in a command are names.
            let named = kind == Kind::Bash && at > 0 && !matches!(bytes[at - 1], b' ' | b'\t' | b'\n' | b'=' | b'(');
            if !named {
                out.mark(at, end, Colour::Number);
            }
            at = end;
        } else if is_name(byte) {
            let end = name_end(bytes, at);
            let word = &code[at..end];
            if let Some(end) = prefixed_string(kind, word, bytes, end) {
                out.mark(at, end, Colour::String);
                at = end;
                line_start = false;
                continue;
            }
            // `--set` is an option, `a.in` a field, `x-for` a name.
            let part = at > 0 && matches!(bytes[at - 1], b'-' | b'.' | b'$' | b'/' | b'@')
                || kind == Kind::Bash && matches!(bytes.get(end), Some(b'-' | b'.' | b'/' | b'='));
            if !part && kind.is_word(word) {
                out.mark(at, end, Colour::Keyword);
            }
            at = end;
        } else if kind == Kind::Bash && byte == b'\\' && bytes.get(at + 1).is_some_and(u8::is_ascii) {
            // `\'` outside a string opens none.
            at += 2;
        } else {
            at += 1;
        }
        line_start = byte == b'\n' || (line_start && matches!(byte, b' ' | b'\t'));
    }
    out.plain_to(bytes.len());
}

/// A string with letters before its quote: `f"..."`, `r#"..."#`, `b'x'`.
fn prefixed_string(kind: Kind, word: &str, bytes: &[u8], at: usize) -> Option<usize> {
    match kind {
        Kind::Python if word.len() <= 2 && word.bytes().all(|b| b"rbfuRBFU".contains(&b)) => {
            matches!(bytes.get(at), Some(b'"' | b'\'')).then(|| kind.string(bytes, at)).flatten()
        }
        Kind::Rust if matches!(word, "b" | "c") => {
            matches!(bytes.get(at), Some(b'"' | b'\'')).then(|| kind.string(bytes, at)).flatten()
        }
        Kind::Rust if matches!(word, "r" | "br" | "cr") => {
            let hashes = bytes[at..].iter().take_while(|b| **b == b'#').count();
            if bytes.get(at + hashes) != Some(&b'"') {
                return None;
            }
            let mut from = at + hashes + 1;
            while let Some(quote) = find(bytes, from, b"\"") {
                let closing = bytes[quote + 1..].iter().take(hashes).take_while(|b| **b == b'#').count();
                if closing == hashes {
                    return Some(quote + 1 + hashes);
                }
                from = quote + 1 + closing;
            }
            Some(bytes.len())
        }
        _ => None,
    }
}

/// Method, status and header names; then the body, as JSON if it looks like it.
fn http(out: &mut Pieces<'_>) {
    let code = out.code;
    let bytes = code.as_bytes();
    let mut at = 0;
    let mut first = true;
    while at < bytes.len() {
        let end = line_end(bytes, at);
        let line = &code[at..end];
        if line.trim().is_empty() && !first {
            if code[end..].trim_start().starts_with(['{', '[']) {
                return read(Kind::Json, out, end);
            }
            break;
        }
        if first {
            let word = line.find(' ').unwrap_or(line.len());
            out.mark(at, at + word, Colour::Keyword);
            // `HTTP/1.1 402 Payment Required`
            let status = line[word..].trim_start();
            if line.starts_with("HTTP/") && status.len() >= 3 && status.as_bytes()[..3].iter().all(u8::is_ascii_digit) {
                let from = end - status.len();
                out.mark(from, from + 3, Colour::Number);
            }
        } else if let Some(colon) = line.find(':')
            && line.as_bytes()[..colon].iter().all(|b| is_name(*b) || matches!(b, b'-' | b'0'..=b'9'))
        {
            out.mark(at, at + colon, Colour::Keyword);
        }
        first = false;
        at = end + 1;
    }
    out.plain_to(bytes.len());
}

fn is_name(byte: u8) -> bool {
    // All parts of a character outside ASCII count as letters, so a cut is never inside one.
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

fn name_end(bytes: &[u8], at: usize) -> usize {
    at + bytes[at..].iter().take_while(|b| is_name(**b) || b.is_ascii_digit()).count()
}

fn number_end(bytes: &[u8], at: usize) -> usize {
    let hex = bytes[at..].starts_with(b"0x");
    let mut end = at;
    while let Some(&byte) = bytes.get(end) {
        let next_is_digit = bytes.get(end + 1).is_some_and(u8::is_ascii_digit);
        let sign = matches!(byte, b'+' | b'-') && !hex && matches!(bytes[end - 1], b'e' | b'E') && next_is_digit;
        if !(is_name(byte) || byte.is_ascii_digit() || (byte == b'.' && next_is_digit) || (end > at && sign)) {
            break;
        }
        end += 1;
    }
    end
}

fn line_end(bytes: &[u8], at: usize) -> usize {
    find(bytes, at, b"\n").unwrap_or(bytes.len())
}

fn find(bytes: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    bytes.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| from + i)
}

/// A quote that is never closed ends with its line, or with the text where strings may have several lines.
fn quoted_end(bytes: &[u8], mut at: usize, quote: u8, escapes: bool, lines: bool) -> usize {
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\n' if !lines => return at,
            // Skips only ASCII, so that the end is never inside a character.
            b'\\' if escapes && bytes.get(at + 1).is_some_and(|b| b.is_ascii() && (lines || *b != b'\n')) => at += 1,
            b if b == quote => return at + 1,
            _ => {}
        }
        at += 1;
    }
    bytes.len()
}

fn triple_end(bytes: &[u8], mut at: usize, quote: u8) -> usize {
    while let Some(&byte) = bytes.get(at) {
        if byte == b'\\' && bytes.get(at + 1).is_some_and(u8::is_ascii) {
            at += 1;
        } else if bytes[at..].starts_with(&[quote; 3]) {
            return at + 3;
        }
        at += 1;
    }
    bytes.len()
}

/// `'a'` and `'\n'` are characters, `'a` is a lifetime.
fn char_end(bytes: &[u8], at: usize) -> Option<usize> {
    let end = match bytes.get(at + 1)? {
        b'\\' => at + 3 + bytes.get(at + 3..)?.iter().take(10).position(|b| *b == b'\'')?,
        b'\'' | b'\n' => return None,
        first => at + 1 + first.leading_ones().max(1) as usize,
    };
    (bytes.get(end) == Some(&b'\'')).then_some(end + 1)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Writes the coloured pieces as `k<if>`.
    fn marked(language: &str, code: &str) -> String {
        highlight(language, code)
            .iter()
            .map(|p| match p.colour {
                Colour::Keyword => format!("k<{}>", p.text),
                Colour::String => format!("s<{}>", p.text),
                Colour::Number => format!("n<{}>", p.text),
                Colour::Comment => format!("c<{}>", p.text),
                Colour::Plain => p.text.to_owned(),
            })
            .collect()
    }

    #[test]
    fn samples_of_the_documentation() {
        let cases = [
            (
                "bash",
                "export KEY=sk-blc-1x # your key\ncurl https://a.example/v1#top \\\n  -H \"x-api-key: $KEY\" \\\n  -d '{\"n\": 1}' --max-time 30\nif [ $# -gt 0 ]; then echo 'it'\\''s'; fi",
                "k<export> KEY=sk-blc-1x c<# your key>\ncurl https://a.example/v1#top \\\n  -H s<\"x-api-key: $KEY\"> \\\n  -d s<'{\"n\": 1}'> --max-time n<30>\nk<if> [ $# -gt n<0> ]; k<then> k<echo> s<'it'>\\'s<'s'>; k<fi>",
            ),
            (
                "json",
                "{\"a\\\"b\": [1, -2.5e-3, true, null], \"c\": \"d\"}",
                "{s<\"a\\\"b\">: [n<1>, -n<2.5e-3>, k<true>, k<null>], s<\"c\">: s<\"d\">}",
            ),
            (
                "python",
                "from x import y\n# note\ns = f\"a {b}\" + '''two\nlines'''\nfor i in range(10): print(i, None)",
                "k<from> x k<import> y\nc<# note>\ns = s<f\"a {b}\"> + s<'''two\nlines'''>\nk<for> i k<in> range(n<10>): print(i, k<None>)",
            ),
            (
                "ts",
                "const a: string = `x ${y}\nz`; // end\n/* two\nlines */ await b.default(0x1F, 'q\\'r');",
                "k<const> a: string = s<`x ${y}\nz`>; c<// end>\nc</* two\nlines */> k<await> b.default(n<0x1F>, s<'q\\'r'>);",
            ),
            (
                "rust",
                "fn f<'a>(x: &'a str) -> char { let r = r#\"a \"b\" c\"#; for i in 0..10 {} '\\n' } // é",
                "k<fn> f<'a>(x: &'a str) -> char { k<let> r = s<r#\"a \"b\" c\"#>; k<for> i k<in> n<0>..n<10> {} s<'\\n'> } c<// é>",
            ),
            (
                "toml",
                "# c\n[a.\"b\"] # d\nk = \"v\"\nn = 1_000\nok = true\nl = [1]",
                "c<# c>\nk<[a.\"b\"]> c<# d>\nk = s<\"v\">\nn = n<1_000>\nok = k<true>\nl = [n<1>]",
            ),
            (
                "http",
                "HTTP/1.1 402 Payment Required\ncontent-type: application/json\n\n{\"a\": 1}",
                "k<HTTP/1.1> n<402> Payment Required\nk<content-type>: application/json\n\n{s<\"a\">: n<1>}",
            ),
            (
                "http",
                "POST /v1/messages HTTP/1.1\nHost: a.example",
                "k<POST> /v1/messages HTTP/1.1\nk<Host>: a.example",
            ),
            ("cobol", "IF 1 \"x\"", "IF 1 \"x\""),
        ];
        for (language, code, want) in cases {
            assert_eq!(marked(language, code), want, "{language}");
        }
    }

    #[test]
    fn word_lists_are_sorted() {
        for kind in [Kind::Bash, Kind::Json, Kind::Python, Kind::Script, Kind::Rust, Kind::Toml] {
            assert!(kind.words().is_sorted());
        }
    }

    proptest! {
        #[test]
        fn no_character_is_lost(
            language in prop::sample::select(vec!["bash", "json", "python", "js", "rust", "toml", "http", "x"]),
            bits in prop::collection::vec(prop_oneof![
                prop::sample::select(vec!["'", "\"", "\"\"\"", "`", "\\", "\n", "#", "r#", "r", "b'", "/*", "*/", "//", "[", "]", "1", "e", "-",
                    ".", "é", "語", ":", " ", "HTTP/1.1 ", "0x", "{", "if"]).prop_map(str::to_owned),
                any::<String>(),
            ], 0..30),
        ) {
            let code = bits.concat();
            let back: String = highlight(language, &code).iter().map(|p| p.text).collect();
            prop_assert_eq!(back, code);
        }
    }
}
