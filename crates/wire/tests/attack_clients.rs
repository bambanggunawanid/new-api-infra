//! Real clients whose requests must pass.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_wire::Endpoint::{self, Chat, Messages, Responses};
use blance_wire::convert::{ClaudeModel, ResponsesModel, chat_to_messages, messages_to_responses};
use blance_wire::scan::scan;
use blance_wire::splice::{Changes, Identity, Preset, outgoing};
use bytes::Bytes;
use proptest::prelude::*;
use serde_json::Value;

const WHO: Identity<'static> = Identity { end_user: "u", cache_key: "k" };
const CLAUDE: ClaudeModel<'static> = ClaudeModel {
    name: "claude-sonnet-5-6",
    forced_tools: false,
    mid_system: true,
    sampling: false,
    thinking_off: false,
    chat_cache: true,
};

#[test]
fn second_turns_pass() {
    for (endpoint, body) in [
        (
            Responses,
            r#"{"model":"m","max_output_tokens":null,"stream":null,"store":null,"previous_response_id":null,"input":[
            {"role":"user","content":"hi"},
            {"id":"rs_1","type":"reasoning","summary":[{"type":"summary_text","text":"a"}],"content":null,"encrypted_content":"gAAA","status":null},
            {"id":"msg_1","type":"message","role":"assistant","status":"completed","phase":null,"content":[{"type":"output_text","text":"a","annotations":[],"logprobs":[]}]},
            {"id":"fc_1","type":"function_call","call_id":"c","name":"f","arguments":"{\"file_id\":1}","status":"completed"},
            {"type":"function_call_output","call_id":"c","output":[{"type":"input_text","text":"x"},{"type":"input_image","image_url":"data:image/png;base64,QUJD","file_id":null,"detail":"auto"}]}]}"#,
        ),
        (
            Messages,
            r#"{"model":"m","max_tokens":9,"new_field":{"a":["tool_reference","x"]},"messages":[
            {"role":"user","content":"hi"},
            {"role":"assistant","content":[{"type":"thinking","thinking":"","signature":"EqQB"},{"type":"redacted_thinking","data":"x"},
              {"type":"text","text":"a","citations":[{"type":"char_location","file_id":null,"cited_text":"b"}]},
              {"type":"tool_use","id":"t","name":"n","input":{"file_id":"x","tools":[{"type":"web_search"}]},"caller":{"type":"direct"}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":[{"type":"tool_reference","tool_name":"x"}]},{"type":"new_block","anything":1}]}]}"#,
        ),
        (
            Chat,
            r#"{"model":"m","max_tokens":null,"max_completion_tokens":null,"stream":null,"n":null,"messages":[
            {"role":"user","content":"hi"},
            {"role":"assistant","content":null,"refusal":null,"annotations":[],"audio":null,"function_call":null,"tool_calls":[{"id":"c","index":0,"type":"function","function":{"name":"f","arguments":"{}"}}]},
            {"role":"tool","tool_call_id":"c","content":"x"}]}"#,
        ),
    ] {
        if let Err(error) = scan(endpoint, body.as_bytes()) {
            panic!("{endpoint:?}: {error}");
        }
    }
}

fn keep(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/requests/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

#[test]
fn recorded_bodies_convert_and_leave_whole() {
    for name in ["messages-claude-code-auto", "messages-claude-code-gpt"] {
        let body = Bytes::from(keep(name));
        let found = scan(Messages, &body).unwrap();
        let model = ResponsesModel { name: "gpt", effort_none: false };
        messages_to_responses(&body, &found, &model, &WHO).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
}

#[test]
fn a_chat_tool_loop_converts() {
    let body = Bytes::from_static(
        br#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"hi"},
        {"role":"assistant","content":"","refusal":null,"annotations":[],"tool_calls":[{"id":"c","type":"function","function":{"name":"f","arguments":"{}","parsed_arguments":null}}]},
        {"role":"tool","tool_call_id":"c","content":[{"type":"text","text":"x"}]},{"role":"assistant","content":null},{"role":"user","content":"go on"}]}"#,
    );
    let found = scan(Chat, &body).unwrap();
    chat_to_messages(&body, &found, &CLAUDE, "u").unwrap();
}

const FIELDS: [&str; 16] = [
    r#""model" : "m""#,
    r#""messages":[{"role":"user","content":"hi"}]"#,
    r#""n":1"#,
    r#""n" : null"#,
    r#""max_tokens":5"#,
    r#""max_tokens":null"#,
    r#""max_completion_tokens":null"#,
    r#""max_completion_tokens": 5"#,
    r#""store":true"#,
    r#""store":null"#,
    r#""service_tier":"auto""#,
    r#""stream":true"#,
    r#""stream_options":{"include_usage":true}"#,
    r#""safety_identifier":"x""#,
    r#""prompt_cache_key":null"#,
    r#""tem\u0070erature":1"#,
];

proptest! {
    #[test]
    fn any_mix_of_fields_leaves_as_one_correct_object(
        order in Just((0..FIELDS.len()).collect::<Vec<_>>()).prop_shuffle(),
        used in proptest::collection::vec(any::<bool>(), FIELDS.len()),
        compatible in any::<bool>(),
        gap in prop_oneof![Just(""), Just(" "), Just("\n  ")],
        limit in 1u64..100_000,
    ) {
        let mut names = std::collections::HashSet::new();
        let fields: Vec<&str> = order.into_iter().filter(|i| used[*i] || *i < 2).map(|i| FIELDS[i])
            .filter(|f| names.insert(f.split(':').next().unwrap().trim())).collect();
        let body = Bytes::from(format!("{gap}{{{gap}{}{gap}}}{gap}", fields.join(&format!("{gap},{gap}"))));
        let found = scan(Chat, &body).unwrap();
        let preset = if compatible { Preset::Compatible } else { Preset::OpenAi };
        let out = outgoing(&body, &found, &Changes { model: Some("p"), limit: Some(limit), identity: WHO, preset });
        let out = out.to_bytes();
        let tree: Value = serde_json::from_slice(&out).unwrap_or_else(|e| panic!("{out:?} {e}"));
        let again = scan(Endpoint::Chat, &out).unwrap();
        prop_assert_eq!(again.limit, Some(limit));
        prop_assert_eq!(&tree["model"], "p");
        prop_assert_eq!(tree.get("n"), None);
        let (own, other) = if compatible { ("max_tokens", "max_completion_tokens") } else { ("max_completion_tokens", "max_tokens") };
        prop_assert_eq!(&tree[own], limit);
        prop_assert_eq!(tree.get(other), None);
        prop_assert_eq!(tree.get("store"), if compatible { None } else { Some(&Value::from(false)) });
    }
}

/// A model may write deeper JSON than the 128 levels of a request.
#[test]
fn a_deep_tool_input_is_not_replaced_by_nothing() {
    use blance_wire::convert::AnswerConverter;
    let deep = format!("{}1{}", r#"{\"a\":"#.repeat(140), "}".repeat(140));
    let stream = format!(
        "event: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"item\":{{\"type\":\"function_call\",\"call_id\":\"c\",\"name\":\"f\"}}}}\n\nevent: response.function_call_arguments.delta\ndata: {{\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{deep}\"}}\n\nevent: response.output_item.done\ndata: {{\"type\":\"response.output_item.done\",\"item\":{{\"type\":\"function_call\"}}}}\n\nevent: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\",\"usage\":{{\"input_tokens\":5,\"output_tokens\":9}}}}}}\n\n"
    );
    let mut converter = AnswerConverter::responses_to_messages("m".into(), false);
    converter.push(stream.as_bytes()).unwrap();
    let body = String::from_utf8(converter.take_body().unwrap().to_vec()).unwrap();
    assert!(!body.contains("\"input\":{}"), "{body}");
}

/// 20-relay 5.8: the marker comes at an estimate of 4.096 tokens or more.
#[test]
fn a_short_chat_gets_no_cache_marker() {
    for (bytes, wanted) in [(16_100, false), (16_376, false), (16_384, true)] {
        let body = Bytes::from(format!(
            r#"{{"model":"m","messages":[{{"role":"user","content":"{}"}},{{"role":"assistant","content":"a"}},{{"role":"user","content":"b"}}]}}"#,
            "x".repeat(bytes)
        ));
        let found = scan(Chat, &body).unwrap();
        let sent = chat_to_messages(&body, &found, &CLAUDE, "u").unwrap().body(9).to_bytes();
        let marked = String::from_utf8_lossy(&sent).contains("cache_control");
        assert_eq!(marked, wanted, "{bytes} bytes of text");
    }
}
