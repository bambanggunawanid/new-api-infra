//! What a provider sends back.

use blance_wire::convert::{AnswerConverter, ChatOptions, chat_answer, messages_answer};
use blance_wire::error::clean_body;
use blance_wire::sse::{Event, Reader};
use blance_wire::tap::Tap;
use blance_wire::usage::read_count;
use blance_wire::{Endpoint, HideUsage};
use bytes::Bytes;

/// The first bytes say where the stream is cut into pieces.
fn pieces(data: &[u8]) -> (Vec<&[u8]>, &[u8]) {
    let Some((cuts, rest)) = data.split_at_checked(4) else { return (vec![data], data) };
    let (mut out, mut left) = (Vec::new(), rest);
    for cut in cuts.iter().cycle() {
        if left.is_empty() || out.len() > 500 {
            break;
        }
        let (piece, after) = left.split_at((usize::from(*cut) + 1).min(left.len()));
        out.push(piece);
        left = after;
    }
    out.push(left);
    (out, rest)
}

fn all_events(pieces: &[&[u8]]) -> (Vec<Event>, Option<u64>) {
    let mut reader = Reader::new(1_000);
    let mut out = Vec::new();
    for piece in pieces {
        reader.push(piece);
        while let Some(event) = reader.next() {
            assert!(event.data.len() <= 3_000, "larger than the limit");
            out.push(event);
        }
    }
    reader.finish();
    out.extend(std::iter::from_fn(|| reader.next()));
    (out, reader.retry())
}

/// The rules of the living standard for event streams, written down once more in the plainest way. Ours also takes a last
/// event that has no blank line, and leaves out one without data, as browsers do.
fn by_the_book(bytes: &[u8]) -> Vec<(String, String)> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let (mut lines, mut line, mut at) = (Vec::new(), Vec::new(), 0);
    while at < bytes.len() {
        match bytes[at] {
            b'\r' | b'\n' => {
                at += usize::from(bytes[at..].starts_with(b"\r\n"));
                lines.push(std::mem::take(&mut line));
            }
            byte => line.push(byte),
        }
        at += 1;
    }
    lines.extend([line, Vec::new()]);
    let (mut out, mut name, mut data) = (Vec::new(), Vec::new(), None::<Vec<u8>>);
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    for line in lines {
        if line.is_empty() {
            if let Some(data) = data.take() {
                out.push((text(&name), text(&data)));
            }
            name.clear();
            continue;
        }
        let colon = line.iter().position(|b| *b == b':').unwrap_or(line.len());
        let value = line.get(colon + 1..).unwrap_or_default();
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match &line[..colon] {
            b"event" => name = value.to_vec(),
            b"data" => match &mut data {
                Some(data) => {
                    data.push(b'\n');
                    data.extend_from_slice(value);
                }
                None => data = Some(value.to_vec()),
            },
            _ => {}
        }
    }
    out
}

/// The same events, however the bytes are cut.
pub fn events(data: &[u8]) {
    let (pieces, whole) = pieces(data);
    let ours = all_events(&pieces);
    assert_eq!(ours, all_events(&[whole]));
    let book = by_the_book(whole);
    // A mark that stops in the middle is no mark, and we drop it all the same: text before the first line means nothing.
    if !whole.starts_with(b"\xEF") || whole.starts_with(b"\xEF\xBB\xBF") {
        assert_eq!(ours.0.len(), book.len(), "{:?} {book:?}", ours.0);
        for (event, (name, data)) in ours.0.iter().zip(book) {
            assert!(event.too_large || event.data == data, "{event:?} {data:?}");
            assert!(name.len() > 200 || event.name == name, "{event:?} {name:?}");
        }
    }
}

const ENDPOINTS: [Endpoint; 5] =
    [Endpoint::Messages, Endpoint::Chat, Endpoint::Responses, Endpoint::Embeddings, Endpoint::CountTokens];

/// The count of an answer, and what a converted one becomes, do not depend on the cuts either.
pub fn answers(data: &[u8]) {
    let Some((how, data)) = data.split_first() else { return };
    let (pieces, whole) = pieces(data);
    let endpoint = ENDPOINTS[usize::from(how & 7) % 5];
    for stream in [true, false] {
        let read = |pieces: &[&[u8]]| {
            let mut tap = Tap::new(endpoint, stream);
            pieces.iter().for_each(|piece| tap.feed(piece));
            tap.finish();
            format!("{:?} {:?}", tap.used(), tap.seen())
        };
        assert_eq!(read(&pieces), read(&[whole]));
    }
    let options = || ChatOptions { model: "m".into(), created: 1, stream: how & 8 != 0, include_usage: how & 16 != 0 };
    let new = || match how & 32 {
        0 => AnswerConverter::messages_to_chat(options()),
        _ => AnswerConverter::responses_to_messages("m".into(), how & 8 != 0),
    };
    let convert = |pieces: &[&[u8]]| {
        let (mut converter, mut out) = (new(), Vec::new());
        for piece in pieces {
            match converter.push(piece) {
                Ok(piece) => out.extend_from_slice(&piece),
                Err(_) => return None,
            }
        }
        out.extend_from_slice(&converter.finish().ok()?);
        Some((String::from_utf8(out).unwrap(), converter.take_body(), format!("{:?}", converter.used())))
    };
    let (cut, one) = (convert(&pieces), convert(&[whole]));
    // With two ends the numbers of the second one may already be known at the first, when both came in one piece.
    let ends = |text: &(String, String)| {
        let kind = serde_json::from_str::<serde_json::Value>(&text.1).ok();
        let kind = kind.as_ref().and_then(|data| data["type"].as_str()).unwrap_or_default();
        [kind, &text.0].iter().any(|kind| ["message_stop", "response.completed", "response.incomplete"].contains(kind))
    };
    if by_the_book(whole).iter().filter(|event| ends(event)).count() < 2 {
        assert_eq!(cut, one);
    }
    if let Some((out, body, _)) = one {
        // Each line that carries something is JSON for the client.
        for line in out.lines().filter_map(|line| line.strip_prefix("data: ")) {
            assert!(line == "[DONE]" || serde_json::from_str::<serde::de::IgnoredAny>(line).is_ok(), "{line}");
        }
        assert!(body.is_none_or(|body| serde_json::from_slice::<serde::de::IgnoredAny>(&body).is_ok()));
    }
    let mut hide = HideUsage::default();
    for piece in pieces {
        hide.push(&Bytes::copy_from_slice(piece));
    }
    hide.finish();
}

/// Answers in one piece, and bodies of errors.
pub fn bodies(data: &[u8]) {
    for body in [chat_answer(data, "m".into(), 1), messages_answer(data, "m".into())].into_iter().flatten() {
        assert!(serde_json::from_slice::<serde::de::IgnoredAny>(&body).is_ok());
    }
    let _ = read_count(data);
    let cleaned = clean_body(data, "req_1");
    if serde_json::from_slice::<serde::de::IgnoredAny>(data).is_ok() {
        assert!(serde_json::from_slice::<serde::de::IgnoredAny>(&cleaned).is_ok(), "cleaning breaks the body");
    }
    let text = String::from_utf8_lossy(&cleaned);
    // Where a word begins.
    for ours in ["\"org-0123456789abcdefghijklmn", " sk-blc-0123456789012345678901234567890123456789"] {
        assert!(!text.contains(ours), "{text}");
    }
}
