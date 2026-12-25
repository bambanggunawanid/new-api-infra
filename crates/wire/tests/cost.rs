//! What a hostile body costs. The time counts only in release mode, the memory always:
//! `cargo nextest run --release -p blance-wire --test cost --no-capture` prints both.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

#[path = "clock/mod.rs"]
mod clock;

use clock::Work;

use blance_wire::Endpoint::{self, Chat, Embeddings, Messages, Responses};
use blance_wire::convert::{ClaudeModel, ResponsesModel, chat_to_messages, messages_to_responses};
use blance_wire::scan::scan;
use blance_wire::splice::Identity;
use bytes::Bytes;

const RELEASE: bool = !cfg!(debug_assertions);
/// Test builds are thirty times slower.
const SIZE: usize = if RELEASE { 32 << 20 } else { 2 << 20 };

/// Peak memory of this process in KB; 0 where the system does not tell.
fn peak() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap_or_default();
    line.split_whitespace().nth(1).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// `before`, then `part` as often as it fits, then `after`.
fn fill(before: &str, part: &str, after: &str) -> Vec<u8> {
    let times = (SIZE - before.len() - after.len()) / (part.len() + 1);
    let mut body = Vec::with_capacity(SIZE);
    body.extend_from_slice(before.as_bytes());
    for index in 0..times {
        if index > 0 {
            body.push(b',');
        }
        body.extend_from_slice(part.as_bytes());
    }
    body.extend_from_slice(after.as_bytes());
    body
}

/// Keys `"0":1`, `"1":1` … all different.
fn keys() -> String {
    let mut out = String::with_capacity(SIZE);
    for index in 0_u32.. {
        let member = format!("\"{index:x}\":1,");
        if out.len() + member.len() + 100 > SIZE {
            break;
        }
        out.push_str(&member);
    }
    out.pop();
    out
}

fn measure(name: &str, endpoint: Endpoint, body: &[u8], passes: bool) {
    // 5 resets the peak to what is in use now.
    let _ = std::fs::write("/proc/self/clear_refs", "5");
    let before = peak();
    // The fastest of a few runs: the others were slowed down by something else on the machine.
    let mut millis = u128::MAX;
    let mut result = Ok(());
    for _ in 0..if RELEASE { 5 } else { 1 } {
        let start = Work::start();
        result = scan(endpoint, body).map(|_| ());
        millis = millis.min(start.millis());
    }
    let grown = peak().saturating_sub(before);
    println!("{name:>32}: {millis:>4} ms, {grown:>5} KB, {} bytes", body.len());
    assert_eq!(result.is_ok(), passes, "{name}: {:?}", result.err());
    if let Err(error) = result {
        assert!(error.message.len() < 600);
    }
    assert!(grown < 10_240, "{name} took {grown} KB");
    assert!(!RELEASE || millis < 200, "{name} took {millis} ms");
}

#[test]
fn hostile_bodies_are_cheap() {
    let small = r#"{"role":"user","content":"a"}"#;
    let message = format!(r#"{{"role":"user","content":"{}"}}"#, "word ".repeat(27));
    let open = r#"{"model":"m","max_tokens":1,"messages":["#;
    let few = r#"{"model":"m","max_tokens":1,"messages":[],"#;
    let block = |part: &str| fill(r#"{"model":"m","messages":[{"role":"user","content":["#, part, "]}]}");
    let keys = keys();
    let hundred: Vec<String> = (0..99).map(|i| format!("\"{i:02}\":1")).collect();
    let hundred = hundred.join(",");

    measure("small messages, too many", Messages, &fill(open, small, "]}"), !RELEASE);
    measure("messages of 160 bytes", Messages, &fill(open, &message, "]}"), !RELEASE || SIZE / message.len() < 200_000);
    measure("keys at the top", Messages, format!("{{{keys}}}").as_bytes(), false);
    measure(
        "keys in a schema",
        Messages,
        format!("{few}\"tools\":[{{\"input_schema\":{{{keys}}}}}]}}").as_bytes(),
        true,
    );
    measure("keys in a tool", Messages, format!("{few}\"tools\":[{{{keys}}}]}}").as_bytes(), false);
    measure("keys in an unknown field", Messages, format!("{few}\"new\":{{{keys}}}}}").as_bytes(), true);
    measure("keys in a message", Messages, format!("{{\"model\":\"m\",\"messages\":[{{{keys}}}]}}").as_bytes(), true);
    measure("keys in a chat message", Chat, format!("{{\"model\":\"m\",\"messages\":[{{{keys}}}]}}").as_bytes(), true);
    let escaped = |field: &str| fill(&format!(r#"{{"model":"m","messages":[],"{field}":{{"#), r#""\n":1"#, "}}");
    measure("escaped keys, unknown field", Messages, &escaped("new"), true);
    measure("escaped keys, known field", Messages, &escaped("context_management"), true);
    measure("escaped texts, unknown field", Messages, &fill(r#"{"model":"m","new":["#, r#""\n""#, "]}"), true);
    measure("empty tools", Messages, &fill(r#"{"model":"m","tools":["#, "{}", "]}"), false);
    measure("empty blocks", Messages, &block("{}"), false);
    measure("sources with 100 keys", Messages, &block(&format!(r#"{{"source":{{{hundred}}}}}"#)), true);
    measure(
        "cache controls",
        Messages,
        &block(
            r#"{"cache_control":{"ttl":"1h"},"type":"text","text":"0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789 0123456789"}"#,
        ),
        true,
    );
    measure("empty arrays", Responses, &fill(r#"{"model":"m","metadata":["#, "[]", "]}"), true);
    measure("token ids", Embeddings, &fill(r#"{"model":"m","input":["#, "1", "]}"), true);

    let text = |part: &str| {
        let times = (SIZE - 100) / part.len();
        format!(r#"{{"model":"m","messages":[{{"role":"user","content":"{}"}}]}}"#, part.repeat(times))
    };
    measure("one plain text", Messages, text("Halo dunia, apa kabar? ").as_bytes(), true);
    measure("one text of escapes", Messages, text(r"\n\u00e9\\").as_bytes(), true);
    measure("one text without ASCII", Messages, text("é🙂漢字").as_bytes(), true);
    measure("spaces", Messages, format!("{{\"model\":\"m\"{}}}", " ".repeat(SIZE - 100)).as_bytes(), true);

    // Finding the path to a mistake must not read a deep body once for each level.
    let deep = format!(
        r#"{{"model":"m","messages":[{{"content":{}[{}{{"type":"text","source":{{"type":"file"}}}}]{}}}]}}"#,
        r#"[{"content":"#.repeat(60),
        "{},".repeat(199_000.min(SIZE / 4)),
        "}]".repeat(60),
    );
    measure("a mistake deep down", Messages, deep.as_bytes(), false);
    let long = format!(
        r#"{{"model":"m","messages":[{{"content":{}[{{"type":"text","text":"{}"}},{{"source":{{"type":"file"}}}}]{}}}]}}"#,
        r#"[{"content":"#.repeat(60),
        "x".repeat(SIZE - 1500),
        "}]".repeat(60),
    );
    measure("a mistake behind a long text", Messages, long.as_bytes(), false);
}

/// The conversion of an accepted body, or the refusal, in milliseconds. Nothing is reserved while it runs.
fn convert(name: &str, endpoint: Endpoint, body: Vec<u8>, passes: bool) {
    let body = Bytes::from(body);
    let found = scan(endpoint, &body).unwrap_or_else(|e| panic!("{name}: {e}"));
    let start = Work::start();
    let converted = if endpoint == Chat {
        let model = ClaudeModel {
            name: "c",
            forced_tools: true,
            mid_system: true,
            sampling: true,
            thinking_off: true,
            chat_cache: true,
        };
        chat_to_messages(&body, &found, &model, "u")
    } else {
        let model = ResponsesModel { name: "g", effort_none: true };
        messages_to_responses(&body, &found, &model, &Identity { end_user: "u", cache_key: "k" })
    };
    let millis = start.millis();
    let sent = converted.as_ref().map_or(0, |c| c.body(9).len());
    println!("{name:>32}: {millis:>4} ms, {} bytes in, {sent} bytes out", body.len());
    assert_eq!(converted.is_ok(), passes, "{name}: {:?}", converted.err());
    assert!(!RELEASE || millis < 1_000, "{name} took {millis} ms");
}

#[test]
fn conversions_are_cheap() {
    // Few enough for the limit of 200.000 blocks.
    let long = |part: &str| part.replace('~', &"word ".repeat(30));
    let one =
        |block: &str| fill(r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":["#, block, "]}]}");
    let turns = |part: &str| {
        fill(
            r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":"a"},"#,
            part,
            r#",{"role":"user","content":"a"}]}"#,
        )
    };
    let around = |before: &str, middle: String, after: &str| [before, middle.as_str(), after].concat().into_bytes();
    convert("text blocks", Messages, one(&long(r#"{"type":"text","text":"~"}"#)), true);
    convert(
        "tool results",
        Messages,
        one(&long(r#"{"type":"tool_result","tool_use_id":"a","content":[{"type":"text","text":"~~"}]}"#)),
        true,
    );
    convert("answers", Messages, turns(&long(r#"{"role":"assistant","content":"~"}"#)), true);
    convert(
        "tool calls",
        Messages,
        turns(&long(r#"{"role":"assistant","content":[{"type":"tool_use","id":"a","name":"n","input":{"a":"~"}}]}"#)),
        true,
    );
    convert(
        "numbers in a tool input",
        Messages,
        fill(
            r#"{"model":"m","max_tokens":9,"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"a","name":"n","input":{"a":["#,
            "0",
            r#"]}}]},{"role":"user","content":"a"}]}"#,
        ),
        true,
    );
    convert(
        "quotes in a tool input",
        Messages,
        fill(
            r#"{"model":"m","max_tokens":9,"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"a","name":"n","input":{"a":["#,
            r#""""#,
            r#"]}}]},{"role":"user","content":"a"}]}"#,
        ),
        true,
    );
    convert(
        "keys in a block",
        Messages,
        around(
            r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":[{"type":"text","text":"a","#,
            keys(),
            "}]}]}",
        ),
        true,
    );
    convert(
        "keys in a turn",
        Messages,
        around(r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":"a","#, keys(), "}]}"),
        true,
    );
    convert(
        "names of tools",
        Messages,
        fill(
            r#"{"model":"m","max_tokens":9,"tools":[{"name":"a","input_schema":{"enum":["#,
            "0",
            r#"]}}],"messages":[{"role":"user","content":"a"}]}"#,
        ),
        true,
    );

    convert("chat messages", Chat, turns(&long(r#"{"role":"assistant","content":"~"}"#)), true);
    convert("chat parts", Chat, one(&long(r#"{"type":"text","text":"~"}"#)).to_vec(), true);
    convert(
        "chat calls",
        Chat,
        turns(&long(
            r#"{"role":"assistant","tool_calls":[{"id":"a","type":"function","function":{"name":"n","arguments":"{\"a\":\"~\"}"}}]}"#,
        )),
        true,
    );
    convert(
        "chat keys",
        Chat,
        around(r#"{"model":"m","messages":[{"role":"user","content":"a","#, keys(), "}]}"),
        false,
    );
    convert(
        "chat schema",
        Chat,
        fill(
            r#"{"model":"m","messages":[{"role":"user","content":"a"}],"tools":[{"type":"function","function":{"name":"a","parameters":{"enum":["#,
            "0",
            "]}}}]}",
        ),
        true,
    );
}
