//! The tap against recorded and written streams.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use std::fmt::Write as _;

use blance_money::Usage;
use blance_wire::Endpoint;
use blance_wire::tap::{Seen, Tap, Written};
use proptest::prelude::*;

const SHORT: Usage = Usage { input: 86, write_5m: 0, write_1h: 0, read: 1920, output: 300, thinking: 192 };

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/answers/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn endpoint(name: &str) -> Endpoint {
    match &name[..3] {
        "msg" => Endpoint::Messages,
        "cha" => Endpoint::Chat,
        "emb" => Endpoint::Embeddings,
        _ => Endpoint::Responses,
    }
}

fn read(name: &str, bytes: &[u8], cuts: &[usize]) -> Tap {
    let mut tap = Tap::new(endpoint(name), !name.ends_with(".json"));
    let mut from = 0;
    for cut in cuts {
        let cut = (*cut).clamp(from, bytes.len());
        tap.feed(&bytes[from..cut]);
        from = cut;
    }
    tap.feed(&bytes[from..]);
    tap.finish();
    tap
}

fn tapped(name: &str) -> (Seen, Usage) {
    let tap = read(name, &file(name), &[]);
    (tap.seen().clone(), tap.used().map(|u| u.usage).unwrap_or_default())
}

#[test]
fn complete_messages_streams() {
    for name in ["msgstream.sse", "msgstreamcrlf.sse", "msgstreamcomment.sse"] {
        let (seen, usage) = tapped(name);
        assert_eq!(usage, SHORT, "{name}");
        assert!(seen.ended && seen.usage_is_final && seen.delivered() && seen.error.is_none());
        assert_eq!(seen.stop_reason.as_deref(), Some("tool_use"));
        let wanted = Written { text: 17, tool_json: 19, signature: 7, tool_calls: 1, ..Written::default() };
        assert_eq!(seen.written, wanted, "{name}");
    }
}

#[test]
fn broken_messages_streams() {
    let (seen, usage) = tapped("msgstreamcut.sse");
    assert!(!seen.ended && !seen.usage_is_final && seen.input_reported() && seen.delivered());
    assert_eq!((usage.input, usage.read, usage.output), (86, 1920, 1));
    let (seen, _) = tapped("msgstreamerr.sse");
    let error = seen.error.unwrap();
    assert_eq!((error.kind.as_str(), error.message.as_str()), ("overloaded_error", "Overloaded"));
    assert!(!seen.ended);
}

#[test]
fn chat_streams() {
    for name in ["chatstream.sse", "chatstreamcrlf.sse", "chatstreamping.sse", "chatstreamnotail.sse"] {
        let (seen, usage) = tapped(name);
        assert!(seen.ended && seen.usage_is_final, "{name}");
        assert_eq!((usage.input, usage.output, seen.written.text), (19, 10, 17), "{name}");
        assert_eq!(seen.stop_reason.as_deref(), Some("stop"));
    }
    let (seen, _) = tapped("chatstreamnodone.sse");
    assert!(!seen.ended && seen.complete(true) && !seen.complete(false));
    let (seen, usage) = tapped("chatstreamtools.sse");
    assert_eq!((seen.written.tool_calls, seen.written.tool_json), (2, 36));
    assert_eq!((usage.input, usage.output), (19, 10));
    let (seen, _) = tapped("chatstreamcut.sse");
    assert!(!seen.complete(true) && seen.delivered() && !seen.input_reported() && !seen.output_reported());
    for name in ["chatstreamerr.sse", "chatstreamerr2.sse"] {
        let (seen, _) = tapped(name);
        assert_eq!(seen.error.as_ref().unwrap().code, "server_is_overloaded");
        assert!(!seen.complete(true));
    }
}

#[test]
fn responses_streams() {
    let long = Usage { input: 1000, write_5m: 3000, write_1h: 4000, read: 4000, output: 86, thinking: 64 };
    let (seen, usage) = tapped("respstream.sse");
    assert_eq!(usage, long);
    assert_eq!(seen.written, Written { text: 4, ..Written::default() }, "the last event repeats the text");
    assert!(seen.ended);
    let tap = read("respstream.sse", &file("respstream.sse"), &[]);
    let last = tap.last_response();
    assert_eq!((last.id.as_str(), last.sequence, last.created_at), ("resp_1", 8, 1_790_000_000));
    assert_eq!((last.model.as_str(), last.usage), ("gpt-6.2-sol", long));
    for name in ["respstreamfailed.sse", "respstreamerr.sse"] {
        let (seen, _) = tapped(name);
        let error = seen.error.unwrap();
        assert_eq!((error.code.as_str(), error.message.as_str()), ("server_error", "boom"), "{name}");
        assert!(!seen.ended && !seen.usage_is_final);
    }
}

#[test]
fn complete_answers() {
    for name in ["msg.json", "msgws.json", "chat.json", "chatws.json"] {
        let (seen, usage) = tapped(name);
        assert!(seen.ended && seen.usage_is_final, "{name}");
        assert_eq!((usage, seen.written.text), (SHORT, 4), "{name}");
    }
    let (seen, usage) = tapped("responses.json");
    assert_eq!((seen.written.text, usage.output, seen.ended), (4, 86, true));
    for name in ["embed.json", "embedfloat.json"] {
        let (seen, usage) = tapped(name);
        assert_eq!((usage, seen.ended), (Usage { input: 2, ..Usage::default() }, true));
    }
    let half = file("msg.json");
    let tap = read("msg.json", &half[..half.len() - 9], &[]);
    let seen = tap.seen();
    assert!(!seen.ended && !seen.usage_is_final && !seen.delivered(), "a cut answer is not an answer");
    assert_eq!(seen.written.text, 4, "but what was read of it is kept for our own count");
}

#[test]
fn everything_the_model_writes_is_measured() {
    let whole = r#"{"type":"message","content":[{"type":"thinking","thinking":"abc","signature":"12345"},
        {"type":"redacted_thinking","data":"1234567"},{"type":"text","text":"hé"},
        {"type":"tool_use","id":"t","name":"n","input":{"a": [1, 2]}}],
        "stop_reason":"refusal","stop_details":{"category":"cyber"},"usage":{"output_tokens":9}}"#;
    let tap = read("msg.json", whole.as_bytes(), &[40]);
    let wanted = Written { text: 3, tool_json: 13, thinking: 3, signature: 12, tool_calls: 1, ..Written::default() };
    assert_eq!(tap.seen().written, wanted);
    assert_eq!(tap.seen().refusal_category.as_deref(), Some("cyber"));

    let mut stream = String::new();
    for delta in [
        r#"{"type":"thinking_delta","thinking":"","estimated_tokens":50}"#,
        r#"{"type":"thinking_delta","thinking":"","estimated_tokens":null}"#,
        r#"{"estimated_tokens":100,"type":"thinking_delta","thinking":""}"#,
    ] {
        write!(stream, "data: {{\"delta\":{delta},\"type\":\"content_block_delta\",\"index\":0}}\n\n").unwrap();
    }
    assert_eq!(read("msg.sse", stream.as_bytes(), &[]).seen().written.estimated_tokens, 150);

    let stream = [
        r#"{"type":"response.output_item.added","item":{"type":"function_call","arguments":""}}"#,
        r#"{"delta":"{\"a\":1}","type":"response.function_call_arguments.delta"}"#,
        r#"{"delta":"raw","type":"response.custom_tool_call_input.delta"}"#,
        r#"{"delta":"why","type":"response.reasoning_summary_text.delta"}"#,
        r#"{"delta":"no","type":"response.refusal.delta"}"#,
        r#"{"item":{"type":"reasoning","encrypted_content":"1234"},"type":"response.output_item.added"}"#,
        r#"{"item":{"type":"reasoning","encrypted_content":"123456789"},"type":"response.output_item.done"}"#,
        r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","content":[{"text":"again"}]}]}}"#,
    ]
    .map(|event| format!("data: {event}\n\n"))
    .concat();
    let tap = read("resp.sse", stream.as_bytes(), &[]);
    let wanted = Written { text: 2, tool_json: 10, thinking: 3, encrypted: 9, tool_calls: 1, ..Written::default() };
    assert_eq!(tap.seen().written, wanted);
    assert_eq!(tap.seen().stop_reason.as_deref(), Some("max_output_tokens"));
    assert!(tap.seen().ended && tap.used().is_none());

    let whole = r#"{"status":"completed","output":[{"type":"reasoning","summary":[{"text":"abc"}],"encrypted_content":"12"},
        {"type":"function_call","arguments":"{}"},{"type":"message","content":[{"type":"refusal","refusal":"no"}]}]}"#;
    let wanted = Written { text: 2, tool_json: 2, thinking: 3, encrypted: 2, tool_calls: 1, ..Written::default() };
    assert_eq!(read("resp.json", whole.as_bytes(), &[]).seen().written, wanted);

    let chat = r#"data: {"choices":[{"delta":{"reasoning_content":"abc","refusal":"no","tool_calls":[{"custom":{"input":"xy"}}]}}],"x_groq":{"usage":{"prompt_tokens":3,"completion_tokens":1}}}

"#;
    let tap = read("chat.sse", chat.as_bytes(), &[]);
    assert_eq!(tap.seen().written, Written { text: 2, tool_json: 2, thinking: 3, ..Written::default() });
    assert_eq!(tap.used().unwrap().usage.input, 3);
}

#[test]
fn later_numbers_replace_earlier_ones() {
    let stream = r#"data: {"type":"message_start","message":{"usage":{"input_tokens":25,"cache_creation_input_tokens":300,"cache_read_input_tokens":900,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200},"output_tokens":1}}}

data: {"type":"message_delta","delta":{"stop_reason":null},"usage":{"output_tokens":7}}

data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":null,"output_tokens":15,"iterations":[{"type":"message","input_tokens":25},{"type":"advisor_message","input_tokens":5}]}}

data: {"type":"message_stop"}

"#;
    let used = read("msg.sse", stream.as_bytes(), &[]).used().unwrap();
    assert_eq!(used.usage, Usage { input: 25, write_5m: 100, write_1h: 200, read: 900, output: 15, thinking: 0 });
    assert_eq!(used.parts.len(), 2);
    let tap = Tap::new(Endpoint::Chat, false).thinking_apart(true);
    let mut tap = tap;
    tap.feed(
        br#"{"usage":{"prompt_tokens":1,"completion_tokens":2,"completion_tokens_details":{"reasoning_tokens":3}}}"#,
    );
    tap.finish();
    assert_eq!(tap.used().unwrap().usage.output, 5);
}

#[test]
fn what_cannot_be_read_is_counted_and_passed_over() {
    let stream = "data: {oops\n\ndata: {\"type\":\"message_stop\"\n\ndata: 7\n\nevent: x\n\ndata: {\"type\":\"message_stop\"}\n\n";
    let tap = read("msg.sse", stream.as_bytes(), &[]);
    assert_eq!((tap.seen().unreadable, tap.seen().ended), (2, true));
    let tap = read("chat.json", br#"{"error":"no such thing"}"#, &[]);
    assert_eq!(tap.seen().error.as_ref().unwrap().message, "no such thing");
    let tap = read("msg.json", br#"{"type":"error","error":{"type":"api_error","details":{"error_code":"c"}}}"#, &[]);
    assert_eq!(tap.seen().error.as_ref().unwrap().code, "c");
}

/// The last event of `/v1/responses` repeats the request and the answer.
#[test]
fn a_last_line_of_five_megabytes_gives_exact_numbers() {
    let mut tap = Tap::new(Endpoint::Responses, true);
    assert!(std::mem::size_of::<Tap>() < 4_096);
    tap.feed(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"instructions\":\"");
    let part = "words \\n\\u00e9 ".repeat(1 << 10);
    let before = memory();
    for _ in 0..5 << 6 {
        tap.feed(part.as_bytes());
    }
    let grown = memory().saturating_sub(before);
    tap.feed(b"\",\"status\":\"completed\",\"usage\":{\"input_tokens\":2000000,\"input_tokens_details\":");
    tap.feed(
        b"{\"cached_tokens\":5},\"output_tokens\":50000,\"output_tokens_details\":{\"reasoning_tokens\":49000}}}}\n\n",
    );
    assert!(part.len() * (5 << 6) > 4 << 20);
    let usage = tap.used().unwrap().usage;
    assert_eq!(usage, Usage { input: 1_999_995, read: 5, output: 50_000, thinking: 49_000, ..Usage::default() });
    assert!(tap.seen().ended);
    assert!(grown < 512, "the process grew by {grown} KB");
}

/// Resident memory in KB; 0 where the system does not tell.
fn memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with("VmRSS")).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|n| n.parse().ok()).unwrap_or(0)
}

proptest! {
    #[test]
    fn any_split_of_any_recording_gives_the_same(
        which in 0_usize..25, mut cuts in proptest::collection::vec(0_usize..3500, 0..60),
    ) {
        let mut names: Vec<String> = std::fs::read_dir(format!("{}/tests/fixtures/answers", env!("CARGO_MANIFEST_DIR")))
            .unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        let name = &names[which % names.len()];
        let bytes = file(name);
        cuts.sort_unstable();
        let (whole, cut) = (read(name, &bytes, &[]), read(name, &bytes, &cuts));
        prop_assert_eq!(whole.seen(), cut.seen());
        prop_assert_eq!(whole.used(), cut.used());
        prop_assert_eq!(whole.last_response(), cut.last_response());
    }

    #[test]
    fn random_bytes_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..400), pick in 0_usize..6) {
        let name = ["msg.sse", "msg.json", "chat.sse", "chat.json", "resp.sse", "resp.json"][pick];
        read(name, &raw, &[3, 90]);
        // The same with bytes that look more like the real thing.
        let mut mixed = file("respstream.sse");
        for (at, byte) in raw.iter().enumerate() {
            let place = (at * 7919 + usize::from(*byte)) % mixed.len();
            mixed[place] = *byte;
        }
        read(name, &mixed, &[]);
    }
}
