use std::fmt;

use data_encoding::BASE64_MIME_PERMISSIVE;
use tokio::time::Instant;

/// A mail as it was delivered.
#[derive(Clone)]
pub struct Mail {
    /// The address in `MAIL FROM`.
    pub from: String,
    /// The addresses in `RCPT TO`.
    pub to: Vec<String>,
    /// Headers and body, byte for byte.
    pub raw: Vec<u8>,
    /// When it was complete.
    pub at: Instant,
}

impl fmt::Debug for Mail {
    /// Without the text: it can hold codes and links.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mail(to {:?}, {:?})", self.to, self.subject())
    }
}

/// One part of a mail.
struct Part {
    headers: Vec<(String, String)>,
    body: String,
}

impl Mail {
    pub(super) fn new(from: String, to: Vec<String>, raw: Vec<u8>) -> Self {
        Self { from, to, raw, at: Instant::now() }
    }

    fn whole(&self) -> Part {
        Part::read(&String::from_utf8_lossy(&self.raw))
    }

    /// A header with its encoding undone.
    pub fn header(&self, name: &str) -> Option<String> {
        self.whole().header(name).map(decode_words)
    }

    /// The subject; empty when it has none.
    pub fn subject(&self) -> String {
        self.header("subject").unwrap_or_default()
    }

    /// The plain text; empty when it has none.
    pub fn text(&self) -> String {
        self.whole().find("text/plain").unwrap_or_default()
    }

    /// The HTML; empty when it has none.
    pub fn html(&self) -> String {
        self.whole().find("text/html").unwrap_or_default()
    }

    /// Every web address in the plain text.
    pub fn links(&self) -> Vec<String> {
        let ends = |c: char| c.is_whitespace() || "<>\"'()".contains(c);
        let text = self.text();
        let starts = text.match_indices("http").map(|(at, _)| at);
        starts
            .map(|at| text[at..].split(ends).next().unwrap_or_default().trim_end_matches(['.', ',']).to_owned())
            .filter(|link| link.starts_with("http://") || link.starts_with("https://"))
            .collect()
    }

    /// The first number of exactly this many digits in the plain text, for codes.
    pub fn code(&self, digits: usize) -> Option<String> {
        let text = self.text();
        let mut numbers = text.split(|c: char| !c.is_ascii_digit());
        numbers.find(|number| number.len() == digits).map(str::to_owned)
    }
}

impl Part {
    fn read(text: &str) -> Self {
        let text = text.replace("\r\n", "\n");
        let (head, body) = text.split_once("\n\n").unwrap_or((&text, ""));
        let mut headers: Vec<(String, String)> = Vec::new();
        for line in head.lines() {
            if line.starts_with([' ', '\t']) {
                if let Some((_, value)) = headers.last_mut() {
                    value.push(' ');
                    value.push_str(line.trim_start());
                }
            } else if let Some((name, value)) = line.split_once(':') {
                headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
            }
        }
        Self { headers, body: body.to_owned() }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    /// The decoded body of the first part of this kind, however deep it stands.
    fn find(&self, kind: &str) -> Option<String> {
        let own = self.header("content-type").unwrap_or("text/plain");
        if let Some(boundary) = own.to_ascii_lowercase().contains("multipart/").then(|| boundary(own)).flatten() {
            let mark = format!("\n--{boundary}");
            let body = format!("\n{}", self.body);
            let parts = body.split(&mark).skip(1).filter(|part| !part.starts_with("--"));
            return parts.map(|part| Self::read(part.trim_start_matches('\n'))).find_map(|part| part.find(kind));
        }
        own.to_ascii_lowercase().starts_with(kind).then(|| self.decoded())
    }

    fn decoded(&self) -> String {
        match self.header("content-transfer-encoding").unwrap_or_default().to_ascii_lowercase().as_str() {
            "quoted-printable" => quoted_printable(&self.body.replace("=\n", ""), false),
            "base64" => base64(&self.body),
            _ => self.body.clone(),
        }
    }
}

fn boundary(content_type: &str) -> Option<String> {
    let at = content_type.to_ascii_lowercase().find("boundary=")? + "boundary=".len();
    let rest = &content_type[at..];
    let name = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => rest.split(';').next(),
    };
    name.map(|name| name.trim().to_owned())
}

fn base64(text: &str) -> String {
    let bytes = BASE64_MIME_PERMISSIVE.decode(text.trim().as_bytes()).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `=C3=A9` is é. In headers an underscore is a space.
fn quoted_printable(text: &str, header: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let pair = text.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (byte, pair) {
            (b'=', Some(value)) => {
                out.push(value);
                at += 3;
                continue;
            }
            (b'_', _) if header => out.push(b' '),
            _ => out.push(byte),
        }
        at += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Undoes `=?utf-8?b?…?=` and `=?utf-8?q?…?=`. Spaces between two such words do not count.
fn decode_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    let mut after_word = false;
    while let Some(start) = rest.find("=?") {
        let before = &rest[..start];
        let mut parts = rest[start + 2..].splitn(4, '?');
        let (_, kind, body, tail) = (parts.next(), parts.next(), parts.next(), parts.next());
        let (Some(kind), Some(body), Some(tail)) = (kind, body, tail.and_then(|tail| tail.strip_prefix('='))) else {
            break;
        };
        if !(after_word && before.trim().is_empty()) {
            out.push_str(before);
        }
        out.push_str(&if kind.eq_ignore_ascii_case("b") { base64(body) } else { quoted_printable(body, true) });
        after_word = true;
        rest = tail;
    }
    out.push_str(rest);
    out
}
