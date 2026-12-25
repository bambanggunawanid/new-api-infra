//! Answers in the other family's format, streamed and complete.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_money::Usage;
use blance_wire::convert::{AnswerConverter, ChatOptions, chat_answer, messages_answer};
use blance_wire::sse::Reader;
use blance_wire::tap::Tap;
use blance_wire::{Endpoint, convert};
use proptest::prelude::*;
use serde_json::{Value, json};

fn file(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/answers/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn to_chat(stream: bool) -> AnswerConverter {
    let model = "claude-sonnet-5-6".to_owned();
    AnswerConverter::messages_to_chat(ChatOptions { model, created: 1_790_000_000, stream, include_usage: true })
}

fn to_messages(stream: bool) -> AnswerConverter {
    AnswerConverter::responses_to_messages("gpt-6.2-sol".to_owned(), stream)
}

fn run(converter: &mut AnswerConverter, bytes: &[u8], step: usize) -> String {
    let mut out = Vec::new();
    for piece in bytes.chunks(step.max(1)) {
        out.extend_from_slice(&converter.push(piece).unwrap());
    }
    out.extend_from_slice(&converter.finish().unwrap());
    String::from_utf8(out).unwrap()
}

fn events(stream: &str) -> Vec<(String, Value)> {
    let mut reader = Reader::new(1 << 24);
    reader.push(stream.as_bytes());
    reader.finish();
    std::iter::from_fn(|| reader.next())
        .map(|e| (e.name, serde_json::from_str(&e.data).unwrap_or(Value::String(e.data))))
        .collect()
}

/// What a client puts together from a Chat stream: text, refusal, tool calls, finish reason, usage.
fn read_chat(stream: &str) -> Value {
    let (mut text, mut refusal, mut calls, mut finish, mut usage, mut done) =
        (String::new(), String::new(), Vec::<Value>::new(), Value::Null, Value::Null, false);
    for (name, chunk) in events(stream) {
        assert_eq!(name, "");
        assert!(!done, "nothing follows the end marker");
        if chunk == "[DONE]" {
            done = true;
            continue;
        }
        assert_eq!((&chunk["object"], &chunk["created"]), (&json!("chat.completion.chunk"), &json!(1_790_000_000)));
        assert!(chunk["id"].as_str().unwrap().starts_with("chatcmpl-"));
        if !chunk["usage"].is_null() {
            usage = chunk["usage"].clone();
        }
        for choice in chunk["choices"].as_array().unwrap() {
            text += choice["delta"]["content"].as_str().unwrap_or_default();
            refusal += choice["delta"]["refusal"].as_str().unwrap_or_default();
            for call in choice["delta"]["tool_calls"].as_array().into_iter().flatten() {
                let index = usize::try_from(call["index"].as_u64().unwrap()).unwrap();
                if index == calls.len() {
                    calls.push(json!([call["id"], call["function"]["name"], ""]));
                }
                let more = call["function"]["arguments"].as_str().unwrap();
                let whole = calls[index][2].as_str().unwrap().to_owned() + more;
                calls[index][2] = whole.into();
            }
            if !choice["finish_reason"].is_null() {
                finish = choice["finish_reason"].clone();
            }
        }
    }
    json!({"text": text, "refusal": refusal, "calls": calls, "finish": finish, "usage": usage, "done": done})
}

/// What a client puts together from a Messages stream. It checks the order of the events on the way.
fn read_messages(stream: &str) -> Value {
    let (mut blocks, mut open, mut message) = (Vec::<Value>::new(), None::<(Value, String)>, Value::Null);
    let mut stopped = false;
    for (name, event) in events(stream) {
        assert_eq!(event["type"], name.as_str(), "clients read only named events");
        assert!(!stopped);
        match name.as_str() {
            "message_start" => {
                assert!(message.is_null());
                message = event["message"].clone();
            }
            "content_block_start" => {
                assert!(open.is_none() && event["index"] == blocks.len());
                open = Some((event["content_block"].clone(), String::new()));
            }
            "content_block_delta" => {
                assert_eq!(event["index"], blocks.len());
                let (block, input) = open.as_mut().unwrap();
                let delta = &event["delta"];
                match delta["type"].as_str().unwrap() {
                    "input_json_delta" => input.push_str(delta["partial_json"].as_str().unwrap()),
                    kind => {
                        let key = kind.trim_end_matches("_delta");
                        let whole = block[key].as_str().unwrap().to_owned() + delta[key].as_str().unwrap();
                        block[key] = whole.into();
                    }
                }
            }
            "content_block_stop" => {
                let (mut block, input) = open.take().unwrap();
                if !input.is_empty() {
                    block["input"] = serde_json::from_str(&input).unwrap();
                }
                blocks.push(block);
            }
            "message_delta" => {
                for key in ["stop_reason", "stop_details"] {
                    message[key] = event["delta"][key].clone();
                }
                message["usage"] = event["usage"].clone();
            }
            "message_stop" => stopped = true,
            other => panic!("{other}"),
        }
    }
    assert!(open.is_none() && stopped);
    message["content"] = blocks.into();
    message
}

#[test]
fn a_messages_stream_becomes_a_chat_stream() {
    let mut converter = to_chat(true);
    let out = run(&mut converter, &file("msgstream.sse"), 7);
    let usage = json!({"prompt_tokens":2006,"completion_tokens":300,"total_tokens":2306,
        "prompt_tokens_details":{"cached_tokens":1920,"cache_write_tokens":0,"audio_tokens":0},
        "completion_tokens_details":{"reasoning_tokens":192,"audio_tokens":0,"accepted_prediction_tokens":0,"rejected_prediction_tokens":0}});
    assert_eq!(
        read_chat(&out),
        json!({"text":"Halo dunia é🙂","refusal":"","calls":[["toolu_01A","get_weather","{\"city\": \"Jakarta\"}"]],
            "finish":"tool_calls","usage":usage,"done":true})
    );
    assert!(out.contains(": thinking\n\n"), "thinking keeps the connection awake");
    assert!(converter.seen().ended && converter.take_body().is_none());
    assert_eq!(converter.used().unwrap().usage.read, 1920);
    let quiet = ChatOptions { model: "m".into(), created: 1, stream: true, include_usage: false };
    let out = run(&mut AnswerConverter::messages_to_chat(quiet), &file("msgstream.sse"), 9_999);
    assert!(!out.contains("\"usage\"") && out.ends_with("data: [DONE]\n\n"));
}

#[test]
fn a_responses_stream_becomes_a_messages_stream() {
    let mut converter = to_messages(true);
    let out = run(&mut converter, &file("respstream.sse"), 5);
    let message = read_messages(&out);
    assert_eq!(message["content"], json!([{"type":"text","text":"Halo"}]));
    assert_eq!(
        (&message["stop_reason"], &message["model"], &message["id"]),
        (&json!("end_turn"), &json!("gpt-6.2-sol"), &json!("msg_1"))
    );
    let usage = &message["usage"];
    assert_eq!(
        (&usage["input_tokens"], &usage["cache_read_input_tokens"], &usage["cache_creation_input_tokens"]),
        (&json!(1000), &json!(4000), &json!(7000))
    );
    assert_eq!(usage["output_tokens"], 86);
}

/// An event of a Responses stream.
fn frame(event: &Value) -> String {
    format!("event: {}\ndata: {event}\n\n", event["type"].as_str().unwrap())
}

#[test]
fn reasoning_and_calls_survive_the_way_through() {
    let stream: String = [
        json!({"type":"response.created","response":{"id":"resp_9"}}),
        json!({"type":"response.output_item.added","item":{"type":"reasoning","id":"rs_1"}}),
        json!({"type":"response.reasoning_summary_part.added"}),
        json!({"type":"response.reasoning_summary_text.delta","delta":"one"}),
        json!({"type":"response.reasoning_summary_part.added"}),
        json!({"type":"response.reasoning_summary_text.delta","delta":"two"}),
        json!({"type":"response.output_item.done","item":{"type":"reasoning","id":"rs_1","encrypted_content":"ENC=="}}),
        // This maker sends no pieces, only the finished items.
        json!({"type":"response.output_item.added","item":{"type":"function_call","call_id":"call_1","name":"w"}}),
        json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"call_1","name":"w","arguments":"{\"z\":1,\"a\":2}"}}),
        json!({"type":"response.output_item.added","item":{"type":"message"}}),
        json!({"type":"response.output_item.done","item":{"type":"message","content":[{"type":"output_text","text":"x"}]}}),
        json!({"type":"response.completed","response":{"usage":{"input_tokens":10,"output_tokens":5}}}),
    ]
    .iter()
    .map(frame)
    .collect();
    let streamed = read_messages(&run(&mut to_messages(true), stream.as_bytes(), 11));
    assert_eq!(
        streamed["content"],
        json!([{"type":"thinking","thinking":"one\n\ntwo","signature":"bl1.72735f31.ENC=="},
            {"type":"tool_use","id":"call_1","name":"w","input":{"z":1,"a":2}},{"type":"text","text":"x"}])
    );
    assert_eq!(streamed["stop_reason"], "tool_use");
    let mut whole = to_messages(false);
    assert_eq!(run(&mut whole, stream.as_bytes(), 40), "", "a client without a stream waits");
    let body = whole.take_body().unwrap();
    assert!(std::str::from_utf8(&body).unwrap().contains(r#""input":{"z":1,"a":2}"#));
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), streamed);
    assert_eq!(whole.take_body(), None);
}

#[test]
fn relay_5_6_a_collected_answer_that_breaks_was_never_given() {
    let start = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"usage\":{\"input_tokens\":25,\"output_tokens\":1}}}\n\n";
    let text = "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"halo\"}}\n\n";
    let stop = "data: {\"type\":\"message_stop\"}\n\n";
    for stream in [true, false] {
        let mut answer = to_chat(stream);
        run(&mut answer, [start, text].concat().as_bytes(), 50);
        assert!(answer.seen().written.any());
        assert_eq!(answer.seen().delivered(), stream, "whoever waits for one piece has nothing yet");
        run(&mut answer, stop.as_bytes(), 50);
        assert!(answer.seen().delivered());
    }
}

#[test]
fn every_way_to_stop() {
    let chat = |stop: &str, details: &str| {
        let stream = format!(
            "data: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_1\"}}}}\n\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\",\"stop_details\":{details}}},\"usage\":{{\"output_tokens\":1}}}}\n\ndata: {{\"type\":\"message_stop\"}}\n\n"
        );
        let streamed = read_chat(&run(&mut to_chat(true), stream.as_bytes(), 100));
        let mut whole = to_chat(false);
        run(&mut whole, stream.as_bytes(), 100);
        let body: Value = serde_json::from_slice(&whole.take_body().unwrap()).unwrap();
        assert_eq!(body["choices"][0]["finish_reason"], streamed["finish"]);
        assert_eq!(body["choices"][0]["message"]["refusal"].as_str().unwrap_or_default(), streamed["refusal"]);
        (streamed["finish"].as_str().unwrap().to_owned(), streamed["refusal"].as_str().unwrap().to_owned())
    };
    for (stop, finish) in [
        ("end_turn", "stop"),
        ("stop_sequence", "stop"),
        ("pause_turn", "stop"),
        ("something_new", "stop"),
        ("tool_use", "tool_calls"),
        ("max_tokens", "length"),
        ("model_context_window_exceeded", "length"),
        ("schema_enforcement_failed", "length"),
    ] {
        assert_eq!(chat(stop, "null"), (finish.to_owned(), String::new()));
    }
    assert_eq!(chat("refusal", r#"{"explanation":"Not this."}"#), ("content_filter".into(), "Not this.".into()));
    assert_eq!(chat("refusal", "null").1, "The model declined this request.");

    let messages = |event: Value| {
        let stream = frame(&json!({"type":"response.created","response":{"id":"resp_1"}})) + &frame(&event);
        read_messages(&run(&mut to_messages(true), stream.as_bytes(), 100))
    };
    let cut = |reason: &str| json!({"type":"response.incomplete","response":{"incomplete_details":{"reason":reason}}});
    assert_eq!(messages(cut("max_output_tokens"))["stop_reason"], "max_tokens");
    assert_eq!(messages(cut("content_filter"))["stop_reason"], "refusal");
    assert_eq!(messages(cut("content_filter"))["stop_details"]["type"], "refusal");
    let declined = [
        json!({"type":"response.output_item.added","item":{"type":"message"}}),
        json!({"type":"response.refusal.delta","delta":"No."}),
        json!({"type":"response.completed","response":{}}),
    ];
    let declined: String = declined.iter().map(frame).collect();
    let message = read_messages(&run(&mut to_messages(true), declined.as_bytes(), 3));
    assert_eq!((&message["stop_reason"], &message["content"][0]["text"]), (&json!("refusal"), &json!("No.")));
}

#[test]
fn a_call_without_input_is_still_json() {
    let stream = "data: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"n\",\"input\":{}}}\n\ndata: {\"type\":\"content_block_stop\"}\n\ndata: {\"type\":\"message_stop\"}\n\n";
    let mut converter = to_chat(true);
    assert!(run(&mut converter, stream.as_bytes(), 50).contains(r#""arguments":"{}""#));
    let mut whole = to_chat(false);
    run(&mut whole, stream.as_bytes(), 50);
    let body: Value = serde_json::from_slice(&whole.take_body().unwrap()).unwrap();
    assert_eq!(body["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"], "{}");
}

/// The caller writes the error, so the converter must not write anything that looks like an end.
#[test]
fn a_broken_stream_gets_no_end_marker() {
    let mut chat = to_chat(true);
    let out = run(&mut chat, &file("msgstreamerr.sse"), 20);
    assert!(!out.contains("[DONE]") && !out.contains("Overloaded") && out.contains("Halo"));
    assert_eq!(chat.seen().error.as_ref().unwrap().kind, "overloaded_error");
    for name in ["respstreamfailed.sse", "respstreamerr.sse"] {
        let mut messages = to_messages(true);
        let out = run(&mut messages, &file(name), 20);
        assert!(out.contains("message_start") && !out.contains("message_stop") && !out.contains("boom"), "{name}");
        assert_eq!(messages.seen().error.as_ref().unwrap().message, "boom");
        let mut whole = to_messages(false);
        run(&mut whole, &file(name), 20);
        assert_eq!(whole.take_body(), None);
    }
    let mut cut = to_chat(true);
    assert!(!run(&mut cut, &file("msgstreamcut.sse"), 20).contains("finish_reason\":\"stop"));
    assert!(!cut.seen().ended);
}

#[test]
fn complete_answers_convert_too() {
    let chat: Value = serde_json::from_slice(&chat_answer(&file("msg.json"), "m".into(), 7).unwrap()).unwrap();
    assert_eq!(
        (&chat["object"], &chat["created"], &chat["id"]),
        (&json!("chat.completion"), &json!(7), &json!("chatcmpl-1"))
    );
    assert_eq!(chat["choices"][0]["message"]["content"], "Halo");
    assert_eq!((&chat["choices"][0]["finish_reason"], &chat["usage"]["total_tokens"]), (&json!("stop"), &json!(2306)));
    let body = messages_answer(&file("responses.json"), "m".into()).unwrap();
    let message: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(message["content"], json!([{"type":"text","text":"Halo"}]));
    assert_eq!((&message["type"], &message["usage"]["output_tokens"]), (&json!("message"), &json!(86)));
    let mut tap = Tap::new(Endpoint::Messages, false);
    tap.feed(&body);
    tap.finish();
    assert_eq!(tap.used().unwrap().usage.write_1h, 4000);

    assert_eq!(chat_answer(b"{", "m".into(), 7), None);
    assert_eq!(chat_answer(br#"{"type":"error","error":{}}"#, "m".into(), 7), None);
    assert_eq!(messages_answer(br#"{"status":"failed","error":{"code":"x"}}"#, "m".into()), None);
    let cut = br#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"function_call","call_id":"c","name":"\"content\":[]","arguments":"{\"a"}]}"#;
    let message: Value = serde_json::from_slice(&messages_answer(cut, "\"content\":[]".into()).unwrap()).unwrap();
    assert_eq!((&message["stop_reason"], &message["content"][0]["input"]), (&json!("max_tokens"), &json!({})));
}

#[test]
fn sizes_have_an_end() {
    // The last event may be as large as it likes.
    let mut converter = to_messages(true);
    let start = frame(&json!({"type":"response.created","response":{"id":"resp_1"}}));
    converter.push(start.as_bytes()).unwrap();
    converter
        .push(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"tools\":\"")
        .unwrap();
    for _ in 0..10 {
        converter.push(&[b'x'; 1 << 20]).unwrap();
    }
    let end = converter.push(b"\",\"usage\":{\"input_tokens\":3,\"output_tokens\":4}}}\n\n").unwrap();
    let end = String::from_utf8(end.to_vec()).unwrap();
    assert!(end.contains("message_stop") && end.contains("\"output_tokens\":4"));
    assert_eq!(converter.used().unwrap().usage, Usage { input: 3, output: 4, ..Usage::default() });

    // Any other event may not.
    let mut converter = to_messages(true);
    converter.push(b"event: response.output_item.done\ndata: {\"x\":\"").unwrap();
    for _ in 0..10 {
        converter.push(&[b'x'; 1 << 20]).unwrap();
    }
    assert!(converter.push(b"\"}\n\n").is_err() && converter.push(b"data: {}\n\n").is_err());

    // A collected answer stops growing at 64 MB.
    let mut converter = to_chat(false);
    let text = format!(
        "data: {{\"type\":\"content_block_delta\",\"delta\":{{\"type\":\"text_delta\",\"text\":\"{}\"}}}}\n\n",
        "x".repeat(4 << 20)
    );
    let results: Vec<bool> = (0..17).map(|_| converter.push(text.as_bytes()).is_ok()).collect();
    assert_eq!(results.iter().filter(|ok| **ok).count(), 16);
}

/// A part of an answer, for made up streams.
#[derive(Clone, Debug)]
enum Part {
    Text(String),
    Thinking(String, String),
    Tool(String, Value),
}

fn parts() -> impl Strategy<Value = Vec<Part>> {
    let input = proptest::collection::vec(("[a-z]{1,5}", any::<i32>()), 0..4)
        .prop_map(|m| Value::Object(m.into_iter().map(|(k, v)| (k, v.into())).collect()));
    let part = prop_oneof![
        any::<String>().prop_map(Part::Text),
        ("[a-zé \"]{0,20}", "[A-Za-z0-9+/=]{1,20}").prop_map(|(a, b)| Part::Thinking(a, b)),
        ("[a-z_]{1,10}", input).prop_map(|(a, b)| Part::Tool(a, b)),
    ];
    proptest::collection::vec(part, 0..6)
}

/// Cuts a text into pieces of a few characters.
fn pieces(text: &str, size: usize) -> Vec<String> {
    text.chars().collect::<Vec<_>>().chunks(size).map(|c| c.iter().collect()).collect()
}

fn as_messages(parts: &[Part], size: usize) -> String {
    let mut events =
        vec![json!({"type":"message_start","message":{"id":"msg_1","usage":{"input_tokens":7,"output_tokens":1}}})];
    for (index, part) in parts.iter().enumerate() {
        let (block, deltas) = match part {
            Part::Text(text) => (
                json!({"type":"text","text":""}),
                pieces(text, size).iter().map(|p| json!({"type":"text_delta","text":p})).collect(),
            ),
            Part::Thinking(text, sealed) => {
                let mut deltas: Vec<Value> =
                    pieces(text, size).iter().map(|p| json!({"type":"thinking_delta","thinking":p})).collect();
                deltas.push(json!({"type":"signature_delta","signature":sealed}));
                (json!({"type":"thinking","thinking":"","signature":""}), deltas)
            }
            Part::Tool(name, input) => (
                json!({"type":"tool_use","id":format!("t{index}"),"name":name,"input":{}}),
                pieces(&input.to_string(), size)
                    .iter()
                    .map(|p| json!({"type":"input_json_delta","partial_json":p}))
                    .collect::<Vec<_>>(),
            ),
        };
        events.push(json!({"type":"content_block_start","index":index,"content_block":block}));
        events.extend(deltas.iter().map(|d| json!({"type":"content_block_delta","index":index,"delta":d})));
        events.push(json!({"type":"content_block_stop","index":index}));
    }
    events.push(json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}));
    events.push(json!({"type":"message_stop"}));
    events.iter().map(frame).collect()
}

fn as_responses(parts: &[Part], size: usize) -> String {
    let mut events = vec![json!({"type":"response.created","response":{"id":"resp_1"}})];
    for (index, part) in parts.iter().enumerate() {
        let (item, kind, text) = match part {
            Part::Text(text) => (json!({"type":"message"}), "response.output_text.delta", text.clone()),
            Part::Thinking(text, sealed) => (
                json!({"type":"reasoning","id":"rs_1","encrypted_content":sealed}),
                "response.reasoning_summary_text.delta",
                text.clone(),
            ),
            Part::Tool(name, input) => (
                json!({"type":"function_call","call_id":format!("t{index}"),"name":name}),
                "response.function_call_arguments.delta",
                input.to_string(),
            ),
        };
        events.push(json!({"type":"response.output_item.added","item":item}));
        events.extend(pieces(&text, size).iter().map(|p| json!({"type":kind,"delta":p})));
        events.push(json!({"type":"response.output_item.done","item":item}));
    }
    events.push(json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":7,"output_tokens":9}}}));
    events.iter().map(frame).collect()
}

proptest! {
    /// Text, calls and numbers arrive whole, streamed or collected, however the bytes are cut.
    #[test]
    fn messages_answers_keep_their_meaning(parts in parts(), size in 1_usize..9, step in 1_usize..300) {
        let stream = as_messages(&parts, size);
        let chat = read_chat(&run(&mut to_chat(true), stream.as_bytes(), step));
        let text: String = parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect();
        prop_assert_eq!(&chat["text"], &json!(text));
        let calls: Vec<Value> = parts.iter().enumerate().filter_map(|(i, p)| match p {
            Part::Tool(name, input) => Some(json!([format!("t{i}"), name, input.to_string()])),
            _ => None,
        }).collect();
        prop_assert_eq!(&chat["calls"], &json!(calls));
        prop_assert_eq!(&chat["usage"]["total_tokens"], &json!(16));

        let mut whole = to_chat(false);
        run(&mut whole, stream.as_bytes(), step);
        let body: Value = serde_json::from_slice(&whole.take_body().unwrap()).unwrap();
        let message = &body["choices"][0]["message"];
        prop_assert_eq!(message["content"].as_str().unwrap_or_default(), text.as_str());
        prop_assert_eq!(message["tool_calls"].as_array().map_or(0, Vec::len), calls.len());
        prop_assert_eq!(&body["usage"], &chat["usage"]);
    }

    #[test]
    fn responses_answers_keep_their_meaning(parts in parts(), size in 1_usize..9, step in 1_usize..300) {
        let stream = as_responses(&parts, size);
        let message = read_messages(&run(&mut to_messages(true), stream.as_bytes(), step));
        let wanted: Vec<Value> = parts.iter().enumerate().map(|(i, p)| match p {
            Part::Text(text) => json!({"type":"text","text":text}),
            Part::Thinking(text, sealed) => json!({"type":"thinking","thinking":text,"signature":format!("bl1.72735f31.{sealed}")}),
            Part::Tool(name, input) => json!({"type":"tool_use","id":format!("t{i}"),"name":name,"input":input}),
        }).collect();
        prop_assert_eq!(&message["content"], &json!(wanted));

        let mut whole = to_messages(false);
        run(&mut whole, stream.as_bytes(), step);
        let body = whole.take_body().unwrap();
        prop_assert_eq!(&serde_json::from_slice::<Value>(&body).unwrap(), &message);
        // And on to the third format: a Chat client reads the same text.
        let chat: Value = serde_json::from_slice(&convert::chat_answer(&body, "m".into(), 1).unwrap()).unwrap();
        let text: String = parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect();
        prop_assert_eq!(chat["choices"][0]["message"]["content"].as_str().unwrap_or_default(), text.as_str());
        prop_assert_eq!(&chat["usage"]["total_tokens"], &json!(16));
    }

    #[test]
    fn random_events_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..300), step in 1_usize..40) {
        for name in ["msgstream.sse", "respstream.sse"] {
            let mut bytes = file(name);
            for (at, byte) in raw.iter().enumerate() {
                let place = (at * 7919 + usize::from(*byte)) % bytes.len();
                bytes[place] = *byte;
            }
            for stream in [true, false] {
                run(&mut to_chat(stream), &bytes, step);
                run(&mut to_messages(stream), &bytes, step);
            }
        }
    }
}

/// Found by fuzz/run.sh answers.
#[test]
fn an_answer_ends_once_whatever_the_provider_sends_after_its_end() {
    let responses = "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":6}}}\n\n";
    let messages =
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n";
    for step in [7, 10_000] {
        let once = run(&mut to_messages(true), responses.as_bytes(), step);
        assert_eq!(once.matches("event: message_stop").count(), 1);
        assert_eq!(run(&mut to_messages(true), responses.repeat(2).as_bytes(), step), once);
        let once = run(&mut to_chat(true), messages.as_bytes(), step);
        assert_eq!(once.matches("[DONE]").count(), 1);
        assert_eq!(run(&mut to_chat(true), messages.repeat(2).as_bytes(), step), once);
    }
}
