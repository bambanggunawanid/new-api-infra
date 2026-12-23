use std::borrow::Cow;

/// The text of a JSON string, given the bytes between its quotes. Halves of a broken surrogate pair become U+FFFD.
pub(crate) fn unescape(raw: &[u8]) -> Cow<'_, str> {
    if memchr::memchr(b'\\', raw).is_none() {
        return String::from_utf8_lossy(raw);
    }
    let mut out = Vec::with_capacity(raw.len());
    decode(raw, |part| out.extend_from_slice(part));
    Cow::Owned(String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// Calls `read` with the text of a JSON string as bytes. Short ones need no memory: a body can hold millions of them.
#[inline]
pub(crate) fn with_unescaped<R>(raw: &[u8], read: impl FnOnce(&[u8]) -> R) -> R {
    const SHORT: usize = 128;
    if raw.len() > SHORT {
        return read(unescape(raw).as_bytes());
    }
    // No escape is shorter than the character it stands for. Only a lone backslash at the end is, by two bytes.
    let (mut out, mut len) = ([0; SHORT + 2], 0);
    let mut rest = raw;
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'\\' {
            rest = one_escape(rest, |part| {
                out[len..len + part.len()].copy_from_slice(part);
                len += part.len();
            });
        } else {
            out[len] = byte;
            len += 1;
            rest = tail;
        }
    }
    read(&out[..len])
}

fn decode(raw: &[u8], mut put: impl FnMut(&[u8])) {
    let mut rest = raw;
    while let Some(at) = memchr::memchr(b'\\', rest) {
        let (plain, tail) = rest.split_at(at);
        put(plain);
        rest = one_escape(tail, &mut put);
    }
    put(rest);
}

/// Decodes the escape `raw` starts with and gives back what follows it.
fn one_escape(raw: &[u8], mut put: impl FnMut(&[u8])) -> &[u8] {
    let plain = match raw.get(1) {
        Some(b'n') => b'\n',
        Some(b't') => b'\t',
        Some(b'r') => b'\r',
        Some(b'b') => 8,
        Some(b'f') => 12,
        Some(b'u') => {
            let (sign, taken) = unicode(raw);
            put(sign.unwrap_or(char::REPLACEMENT_CHARACTER).encode_utf8(&mut [0; 4]).as_bytes());
            return raw.get(taken..).unwrap_or_default();
        }
        Some(&other) => other,
        None => {
            put("\u{fffd}".as_bytes());
            return &[];
        }
    };
    put(&[plain]);
    raw.get(2..).unwrap_or_default()
}

fn unicode(raw: &[u8]) -> (Option<char>, usize) {
    let Some(high) = raw.get(2..6).and_then(hex4) else { return (None, 2) };
    if (0xD800..0xDC00).contains(&high)
        && raw.get(6..8) == Some(b"\\u")
        && let Some(low @ 0xDC00..0xE000) = raw.get(8..12).and_then(hex4)
    {
        return (char::from_u32(0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00)), 12);
    }
    (char::from_u32(high), 6)
}

/// Four hexadecimal digits as a number.
pub(crate) fn hex4(digits: &[u8]) -> Option<u32> {
    let mut value = 0;
    for digit in digits {
        value = value * 16 + char::from(*digit).to_digit(16)?;
    }
    (digits.len() == 4).then_some(value)
}

/// Writes `text` as the inside of a JSON string.
pub(crate) fn escape_into(out: &mut Vec<u8>, text: &str) {
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        let run = super::plain_run(rest, 0);
        let (plain, tail) = rest.split_at(run);
        out.extend_from_slice(plain);
        let Some((&byte, tail)) = tail.split_first() else { return };
        match byte {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            other => out.extend_from_slice(format!("\\u{other:04x}").as_bytes()),
        }
        rest = tail;
    }
}

/// `text` as a complete JSON string.
pub(crate) fn quote(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 2);
    out.push(b'"');
    escape_into(&mut out, text);
    out.push(b'"');
    out
}

/// A number written with digits only. `1e5`, `1.0` and `-1` are not.
pub(crate) fn plain_integer(raw: &[u8]) -> Option<u64> {
    if raw.is_empty() || !raw.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(raw).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn escapes_of_every_kind() {
        assert_eq!(unescape(br#"a\"b\\c\/d\n\t\r\b\f\u00e9\ud83d\ude42!"#), "a\"b\\c/d\n\t\r\u{8}\u{c}é🙂!");
        assert_eq!(unescape(br"\ud83d x"), "\u{fffd} x");
        assert_eq!(unescape(br"\ud83dA"), "\u{fffd}A");
        assert_eq!(unescape(br"\uZZZZ"), "\u{fffd}ZZZZ");
        assert_eq!(unescape(b"\\"), "\u{fffd}");
        let longest = [[b'x'; 127].as_slice(), b"\\"].concat();
        assert_eq!(with_unescaped(&longest, <[u8]>::len), 130);
    }

    #[test]
    fn only_digits_are_a_plain_integer() {
        assert_eq!(plain_integer(b"128000"), Some(128_000));
        assert_eq!(plain_integer(b"0"), Some(0));
        for other in ["", "-1", "1.0", "1e5", "\"1\"", "99999999999999999999999"] {
            assert_eq!(plain_integer(other.as_bytes()), None, "{other}");
        }
    }

    proptest! {
        #[test]
        fn quoted_text_reads_back_like_serde_reads_it(text in any::<String>()) {
            let quoted = quote(&text);
            prop_assert_eq!(&serde_json::from_slice::<String>(&quoted).unwrap(), &text);
            prop_assert_eq!(unescape(&quoted[1..quoted.len() - 1]), text);
        }

        #[test]
        fn text_written_by_serde_reads_back(text in any::<String>()) {
            let quoted = serde_json::to_string(&text).unwrap();
            let raw = &quoted.as_bytes()[1..quoted.len() - 1];
            prop_assert!(with_unescaped(raw, |read| read == text.as_bytes()));
            prop_assert_eq!(unescape(raw), text);
        }

        #[test]
        fn random_bytes_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..160)) {
            let whole = unescape(&raw).into_owned();
            if std::str::from_utf8(&raw).is_ok() {
                prop_assert!(with_unescaped(&raw, |read| read == whole.as_bytes()));
            }
        }
    }
}
