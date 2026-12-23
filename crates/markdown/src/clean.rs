//! Makes text of strangers and models safe to show.

/// Removes everything that could steer a terminal or hide words: escape sequences, control characters except line break and
/// tab, direction marks, invisible characters and tag characters. A carriage return becomes a line break.
pub fn clean(text: &str) -> String {
    let mut cleaner = Cleaner::new();
    let mut out = String::with_capacity(text.len());
    cleaner.push(text, &mut out);
    out
}

/// [`clean`] for text that arrives in pieces. An escape sequence cut in two is still removed.
#[derive(Debug, Clone, Default)]
pub struct Cleaner {
    state: State,
    /// The last character given out.
    last: Option<char>,
    /// A joiner that waits for the character after it.
    joiner: Option<char>,
    /// The last character read was a carriage return.
    after_return: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Text,
    /// After ESC.
    Escape,
    /// After ESC and an intermediate character, as in `ESC ( B`.
    Intermediate,
    /// `ESC [ ...` up to its final letter.
    Control,
    /// A string such as a window title or a clipboard write, up to its end mark.
    String,
    /// ESC inside a string: the end mark if a backslash follows.
    StringEscape,
}

impl Cleaner {
    /// A cleaner at the start of a text.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the clean form of `text` to `out`.
    pub fn push(&mut self, text: &str, out: &mut String) {
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            if self.state == State::Text && self.joiner.is_none() && !self.after_return {
                // Most text is plain: copy it in one go.
                let plain = rest.bytes().take_while(|b| matches!(b, b' '..=b'~' | b'\n' | b'\t')).count();
                if plain > 0 {
                    out.push_str(&rest[..plain]);
                    self.last = rest.as_bytes().get(plain - 1).map(|b| char::from(*b));
                    rest = &rest[plain..];
                    continue;
                }
            }
            self.step(c, out);
            rest = &rest[c.len_utf8()..];
        }
    }

    fn step(&mut self, c: char, out: &mut String) {
        self.state = match (self.state, c) {
            (State::Text, _) => return self.text(c, out),
            // These begin or end a sequence wherever they stand.
            (State::String, '\x1b') => State::StringEscape,
            (State::String | State::StringEscape, '\u{9c}' | '\x07') | (State::StringEscape, '\\') => State::Text,
            // A real title has no line break. Stopping here keeps a string without an end from hiding the whole answer.
            (State::String | State::StringEscape, '\n' | '\r') => return self.abort(c, out),
            (State::String, '\x18' | '\x1a') => State::Text,
            (State::String, _) => State::String,
            (State::StringEscape, _) => {
                self.state = State::Escape;
                return self.step(c, out);
            }
            (_, '\x1b') => State::Escape,
            (State::Escape, '[') => State::Control,
            (State::Escape, ']' | 'P' | 'X' | '^' | '_') => State::String,
            (State::Escape | State::Intermediate, ' '..='/') => State::Intermediate,
            (State::Escape | State::Intermediate, '0'..='~') => State::Text,
            (State::Control, ' '..='?') => State::Control,
            (State::Control, '@'..='~') => State::Text,
            // Not a sequence after all: the character counts as text.
            _ => return self.abort(c, out),
        };
    }

    fn abort(&mut self, c: char, out: &mut String) {
        self.state = State::Text;
        self.text(c, out);
    }

    fn text(&mut self, c: char, out: &mut String) {
        let after_return = std::mem::take(&mut self.after_return);
        match c {
            '\n' if after_return => {}
            '\n' | '\u{2028}' | '\u{2029}' => self.give('\n', out),
            '\r' => {
                self.after_return = true;
                self.give('\n', out);
            }
            '\x1b' => self.state = State::Escape,
            '\u{9b}' => self.state = State::Control,
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => self.state = State::String,
            // Two joiners in a row join nothing; they are a way to hide bits.
            '\u{200c}' | '\u{200d}' => self.joiner = self.joiner.is_none().then_some(c),
            // Text or picture form of the character before it. A second one, or one after a space, is hidden data.
            '\u{fe0e}' | '\u{fe0f}' => {
                if self.last.is_some_and(|l| !l.is_whitespace() && !matches!(l, '\u{fe0e}' | '\u{fe0f}')) {
                    self.give(c, out);
                }
            }
            c if is_unsafe(c) => {}
            c => self.give(c, out),
        }
    }

    fn give(&mut self, c: char, out: &mut String) {
        if let Some(joiner) = self.joiner.take()
            && self.last.is_some_and(is_joined)
            && is_joined(c)
        {
            out.push(joiner);
        }
        out.push(c);
        self.last = Some(c);
    }
}

/// Characters that never reach a reader: they steer, reorder or are invisible. Joiners and the two common variation marks
/// are listed too; [`Cleaner`] keeps them where a script or a picture character needs them.
pub(crate) fn is_unsafe(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// Scripts and picture characters whose shape depends on a joiner.
fn is_joined(c: char) -> bool {
    matches!(c,
        '\u{600}'..='\u{8ff}' | '\u{900}'..='\u{dff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{18af}'
        | '\u{2190}'..='\u{2bff}' | '\u{fe0f}' | '\u{1f000}'..='\u{1faff}')
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn attacks_on_a_terminal_are_removed() {
        let cases = [
            ("window title", "a\x1b]0;root@bank\x07b", "ab"),
            ("title with string end", "a\x1b]2;x\x1b\\b", "ab"),
            ("write the clipboard", "\x1b]52;c;cm0gLXJmIH4=\x07ok", "ok"),
            ("link that lies", "\x1b]8;;https://evil.example\x1b\\bank.example\x1b]8;;\x1b\\", "bank.example"),
            ("colour black on black", "\x1b[30;40mrm -rf ~\x1b[0m", "rm -rf ~"),
            ("move up and overwrite", "real\x1b[1A\x1b[2Kfake", "realfake"),
            ("clear the screen", "\x1b[2J\x1b[3J\x1b[Hx", "x"),
            ("ask for the cursor", "\x1b[6nx", "x"),
            ("ask for the title", "\x1b[21tx", "x"),
            ("other screen", "\x1b[?1049hx\x1b[?1049l", "x"),
            ("bracketed paste end", "\x1b[201~rm\n", "rm\n"),
            ("reset", "\x1bcx", "x"),
            ("character set", "\x1b(0qqq", "qqq"),
            ("screen test", "\x1b#8x", "x"),
            ("device string", "\x1bP$q\"p\x1b\\x", "x"),
            ("tmux passthrough", "\x1bPtmux;\x1b\x1b]52;c;eA==\x07\x1b\\x", "x"),
            ("sixel, kitty picture", "\x1b_Gf=100;AAAA\x1b\\x", "x"),
            ("one-character forms", "\u{9b}31mx\u{9d}0;t\u{9c}y\u{90}q\u{9c}z", "xyz"),
            ("escape in escape", "\x1b[3\x1b[31mx", "x"),
            ("cut off", "x\x1b[31", "x"),
            ("string without end", "x\x1b]0;hidden\nshown", "x\nshown"),
            ("control stops at other text", "\x1b[31é", "é"),
            ("return overwrites the line", "safe\rrm -rf", "safe\nrm -rf"),
            ("windows lines", "a\r\nb\r\n", "a\nb\n"),
            ("backspace", "ls\x08\x08rm", "lsrm"),
            ("bell, null, delete", "a\x07\0\x7fb", "ab"),
        ];
        for (name, input, want) in cases {
            assert_eq!(clean(input), want, "{name}");
        }
    }

    #[test]
    fn hidden_and_reordered_text_is_removed() {
        let cases = [
            ("file name reversed", "invoice\u{202e}gpj.exe", "invoicegpj.exe"),
            (
                "isolates in source code",
                "/*\u{202e} } \u{2066}if (admin)\u{2069} \u{2066} begin */",
                "/* } if (admin)  begin */",
            ),
            ("marks", "a\u{200e}b\u{200f}c\u{61c}d", "abcd"),
            ("zero width", "pay\u{200b}pal\u{feff}\u{2060}.com", "paypal.com"),
            ("tag characters", "hi\u{e0001}\u{e0069}\u{e0067}\u{e006e}\u{e007f}", "hi"),
            ("bytes in variation marks", "x\u{fe00}\u{fe01}\u{e0100}\u{e01ef}", "x"),
            ("bits in joiners", "a\u{200d}\u{200c}\u{200d}b", "ab"),
            ("blank letters", "a\u{3164}\u{115f}\u{ffa0}b", "ab"),
            ("soft hyphen", "to\u{ad}ken", "token"),
            ("line separator", "a\u{2028}b", "a\nb"),
        ];
        for (name, input, want) in cases {
            assert_eq!(clean(input), want, "{name}");
        }
    }

    #[test]
    fn honest_text_stays() {
        for text in [
            "Rp 162.500\n\tselesai — “ya”",
            "👩\u{200d}💻 ❤\u{fe0f} 👍🏽 🏳\u{fe0f}\u{200d}🌈",
            "می\u{200c}خواهم",
            "क\u{094d}\u{200d}ष",
            "日本語 العربية עברית ไทย",
            "e\u{301}",
        ] {
            assert_eq!(clean(text), text);
        }
    }

    fn nasty() -> impl Strategy<Value = String> {
        let bits = prop::sample::select(vec![
            "\x1b",
            "[",
            "]",
            "P",
            "\\",
            "\x07",
            "\u{9c}",
            "\u{9b}",
            "\r",
            "\n",
            "31m",
            ";",
            "a",
            "é",
            "👩",
            "\u{200d}",
            "\u{fe0f}",
            "\u{202e}",
            "\u{e0041}",
            "\x18",
            " ",
            "(",
            "م",
            "\u{200c}",
        ]);
        prop_oneof![prop::collection::vec(bits, 0..40).prop_map(|v| v.concat()), any::<String>()]
    }

    proptest! {
        #[test]
        fn nothing_harmful_is_left_and_twice_changes_nothing(text in nasty()) {
            let once = clean(&text);
            for c in once.chars() {
                prop_assert!(!is_unsafe(c) || matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}'), "{:?}", c);
            }
            prop_assert_eq!(clean(&once), once);
        }

        #[test]
        fn pieces_give_the_same_text(text in nasty()) {
            let mut cleaner = Cleaner::new();
            let mut out = String::new();
            for c in text.chars() {
                cleaner.push(c.encode_utf8(&mut [0; 4]), &mut out);
            }
            prop_assert_eq!(out, clean(&text));
        }
    }
}
