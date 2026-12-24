//! Attacks of a customer who wants more than he pays for.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_money::CacheAsk;
use blance_wire::Endpoint::{self, Chat, Embeddings, Messages, Responses};
use blance_wire::bound::{ModelSize, from_bytes, own_input};
use blance_wire::convert::{ResponsesModel, messages_to_responses};
use blance_wire::ending::{Doubt, Ending, FREE_REFUSALS, Facts, State, Verdict, settle};
use blance_wire::scan::scan;
use blance_wire::splice::Identity;
use blance_wire::tap::Tap;
use blance_wire::usage::Used;
use bytes::Bytes;

const SIZE: ModelSize = ModelSize { context_tokens: 1_000_000, image_tokens: 3_000, tool_overhead: 1_000 };

fn settled(ending: Ending, tap: &Tap) -> Verdict {
    settle(&Facts {
        ending,
        sent: true,
        seen: tap.seen(),
        reported: tap.used(),
        own_input: 100,
        may_think: false,
        seconds: 60,
        min_tokens_per_s: 30,
        context_tokens: 1_000_000,
        limit_sent: 128_000,
        free_refusals: &FREE_REFUSALS,
    })
}

fn read(endpoint: Endpoint, stream: bool, answer: &str) -> Tap {
    let mut tap = Tap::new(endpoint, stream);
    tap.feed(answer.as_bytes());
    tap.finish();
    tap
}

/// The bound of a converted request, and how many bytes of it are not the picture.
fn converted_bound(content: &str, picture: &str) -> (u64, u64) {
    let body =
        Bytes::from(format!(r#"{{"model":"m","max_tokens":9,"messages":[{{"role":"user","content":[{content}]}}]}}"#));
    let found = scan(Messages, &body).unwrap();
    let model = ResponsesModel { name: "gpt-6.1-sol", effort_none: false };
    let sent = messages_to_responses(&body, &found, &model, &Identity { end_user: "u", cache_key: "k" }).unwrap();
    let text = String::from_utf8(sent.body(16).to_bytes().to_vec()).unwrap();
    assert_eq!(sent.media.base64_bytes, (text.matches(picture).count() * picture.len()) as u64);
    (sent.input_bound(&SIZE), text.replace(picture, "").len() as u64)
}

/// The scan takes the picture off the length, and the conversion does not send it.
#[test]
fn a_dropped_picture_inside_a_text_block_hides_the_text_from_the_bound() {
    let text = "Halo dunia. ".repeat(80_000);
    let picture = "QUJD".repeat(300_000);
    let (bound, plain) = converted_bound(
        &format!(
            r#"{{"type":"text","text":"{text}","content":[{{"type":"image","source":{{"type":"base64","media_type":"image/png","data":"{picture}"}}}}]}}"#
        ),
        &picture,
    );
    assert!(plain > 960_000 && bound >= plain, "{plain} bytes of plain text go out, the bound is {bound} tokens");
}

#[test]
fn a_dropped_picture_in_a_tool_result_hides_the_text_from_the_bound() {
    let text = "Halo dunia. ".repeat(80_000);
    let picture = "QUJD".repeat(300_000);
    let image = |more: &str| {
        format!(r#"{{"type":"image"{more},"source":{{"type":"base64","media_type":"image/png","data":"{picture}"}}}}"#)
    };
    for content in [
        image(&format!(r#","text":"{text}""#)),
        format!(r#"{{"type":"text","text":"{text}","content":[{}]}}"#, image("")),
        format!(r#"{{"type":"text","text":"{text}"}},{}"#, image("")),
    ] {
        let result = format!(r#"{{"type":"tool_result","tool_use_id":"a","content":[{content}]}}"#);
        let (bound, plain) = converted_bound(&result, &picture);
        assert!(bound >= plain, "{plain} bytes of plain text go out, the bound is {bound} tokens");
    }
}

/// The model writes the input of a tool, so the customer decides how deep it is.
#[test]
fn a_deep_tool_input_in_a_complete_answer_makes_everything_free() {
    for levels in [600, 100_000] {
        let deep = format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels));
        let text = "Halo dunia. ".repeat(10_000);
        let answer = format!(
            r#"{{"id":"msg_1","type":"message","role":"assistant","content":[{{"type":"text","text":"{text}"}},{{"type":"tool_use","id":"t","name":"n","input":{deep}}}],"stop_reason":"tool_use","usage":{{"input_tokens":50000,"output_tokens":42000}}}}"#
        );
        let tap = read(Messages, false, &answer);
        let verdict = settled(Ending::Complete, &tap);
        assert_eq!((verdict.used.usage.input, verdict.used.usage.output), (50_000, 42_000), "{:?}", tap.seen());
        assert_eq!(tap.seen().written.tool_json, deep.len() as u64);
    }
}

/// What came before the break is charged when the customer is the one who left, and never when the provider failed.
#[test]
fn a_broken_complete_answer_is_worth_what_was_read() {
    let answer = format!(r#"{{"type":"message","content":[{{"type":"text","text":"{}"}},"#, "x".repeat(4_000));
    let tap = read(Messages, false, &answer);
    assert!(!tap.seen().ended && !tap.seen().delivered());
    let left = settled(Ending::CustomerLeft, &tap);
    assert_eq!((left.used.usage.input, left.used.usage.output, left.estimated), (100, 1_000, true));
    let failed = settled(Ending::ProviderFailed, &tap);
    assert_eq!((failed.state, failed.used), (State::Failed, Used::default()));
}

/// The arguments of a client-side `tool_search_call` are an object, and the last event repeats them.
#[test]
fn deep_tool_search_arguments_hide_the_numbers_of_responses() {
    let deep = format!("{}1{}", r#"{"a":"#.repeat(600), "}".repeat(600));
    // Arguments in one piece are counted, too, when no numbers follow.
    let done = r#"data: {"type":"response.output_item.done","item":{"type":"tool_search_call","arguments":{"q":"x"}}}"#;
    assert_eq!(read(Responses, true, &format!("{done}\n\n")).seen().written.tool_json, 9);
    let stream = format!(
        "event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"r\",\"status\":\"completed\",\"output\":[{{\"type\":\"tool_search_call\",\"execution\":\"client\",\"arguments\":{deep}}}],\"usage\":{{\"input_tokens\":50000,\"output_tokens\":42000,\"total_tokens\":92000}}}}}}\n\n"
    );
    let tap = read(Responses, true, &stream);
    assert_eq!(settled(Ending::Complete, &tap).used.usage.output, 42_000, "{:?}", tap.seen());
}

/// Some makers of the Chat format send `usage` in every chunk, the first one with 0 output.
#[test]
fn early_numbers_of_a_chat_stream_are_not_the_last_word() {
    let text = "Halo dunia. ".repeat(10_000);
    let stream = format!(
        "data: {{\"choices\":[{{\"index\":0,\"delta\":{{\"role\":\"assistant\",\"content\":\"\"}}}}],\"usage\":{{\"prompt_tokens\":500,\"completion_tokens\":0,\"total_tokens\":500}}}}\n\ndata: {{\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"{text}\"}}}}]}}\n\n"
    );
    let tap = read(Chat, true, &stream);
    let verdict = settled(Ending::CustomerLeft, &tap);
    assert!(verdict.estimated, "an answer that was left early has estimated numbers");
    assert_eq!(verdict.used.usage.output, 30_000);
    // An end without new numbers does not make the old ones true.
    let verdict = settled(Ending::Complete, &read(Chat, true, &format!("{stream}data: [DONE]\n\n")));
    assert_eq!((verdict.used.usage.output, verdict.estimated, verdict.doubt), (30_000, true, Some(Doubt::Missing)));
}

#[test]
fn chat_numbers_are_final_when_the_answer_has_stopped() {
    let text = |usage: &str| format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"abcd\"}}}}]{usage}}}\n\n");
    let stop =
        |usage: &str| format!("data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]{usage}}}\n\n");
    let usage = r#","usage":{"prompt_tokens":5,"completion_tokens":7}"#;
    let only = format!("data: {{\"choices\":[]{usage}}}\n\n");
    let done = "data: [DONE]\n\n";
    for (stream, is_final) in [
        (text("") + &stop(usage), true),
        (text("") + &stop("") + &only, true),
        (text(usage) + &stop(""), true),
        (text(usage) + done, true),
        (text(usage), false),
        (text("") + &only, false),
        (text(usage) + &text("") + &stop(""), false),
        (stop(usage) + &text(""), false),
    ] {
        assert_eq!(read(Chat, true, &stream).seen().usage_is_final, is_final, "{stream}");
    }
}

/// A schema is text the provider reads and bills. Who leaves before the numbers arrive pays the own count.
#[test]
fn the_own_count_forgets_schemas() {
    let long = "Halo dunia. ".repeat(40_000);
    let schema = format!(r#"{{"type":"object","properties":{{"a":{{"type":"string","description":"{long}"}}}}}}"#);
    for (endpoint, body) in [
        (
            Responses,
            format!(
                r#"{{"model":"m","input":"hi","text":{{"format":{{"type":"json_schema","name":"n","schema":{schema}}}}}}}"#
            ),
        ),
        (
            Chat,
            format!(
                r#"{{"model":"m","messages":[{{"role":"user","content":"hi"}}],"response_format":{{"type":"json_schema","json_schema":{{"name":"n","schema":{schema}}}}}}}"#
            ),
        ),
        (
            Messages,
            format!(
                r#"{{"model":"m","messages":[],"output_config":{{"effort":"low","format":{{"type":"json_schema","schema":{schema}}}}}}}"#
            ),
        ),
        (
            Messages,
            format!(r#"{{"model":"m","messages":[],"output_format":{{"type":"json_schema","schema":{schema}}}}}"#),
        ),
    ] {
        let own = own_input(&scan(endpoint, body.as_bytes()).unwrap(), &SIZE);
        assert!(own > 100_000, "{endpoint:?}: {} bytes count as {own} tokens", body.len());
    }
}

/// 10-money 3.2: `ask` is `Hour1` if any lifetime other than `5m` is asked for, unknown values included.
#[test]
fn an_unknown_cache_lifetime_reserves_the_dear_price() {
    for ttl in ["30m", "1h", "7d"] {
        let body = format!(
            r#"{{"model":"m","max_tokens":9,"messages":[],"cache_control":{{"type":"ephemeral","ttl":"{ttl}"}}}}"#
        );
        assert_eq!(scan(Messages, body.as_bytes()).unwrap().cache, CacheAsk::Hour1, "{ttl}");
    }
    // At OpenAI half an hour is the short lifetime.
    let body = r#"{"model":"m","input":[{"role":"user","content":[{"type":"input_text","text":"a","prompt_cache_breakpoint":{"ttl":"30m"}}]}]}"#;
    assert_eq!(scan(Responses, body.as_bytes()).unwrap().cache, CacheAsk::Minutes5);
}

/// Values of a kind the scanner does not expect are stepped over without a look.
#[test]
fn nothing_passes_unread_because_it_has_an_odd_kind() {
    let mut passed = Vec::new();
    for (endpoint, body) in [
        (
            Responses,
            r#"{"model":"m","input":"hi","instructions":[{"type":"additional_tools","tools":[{"type":"web_search"}]}]}"#,
        ),
        (Responses, r#"{"model":"m","input":{"type":"additional_tools","tools":[{"type":"web_search"}]}}"#),
        (
            Responses,
            r#"{"model":"m","input":[{"role":"user","content":[{"type":"input_text","text":{"file_id":"file-1"}}]}]}"#,
        ),
        (Chat, r#"{"model":"m","messages":{"0":{"role":"user","content":[{"type":"input_audio","input_audio":{}}]}}}"#),
        (Responses, r#"{"model":"m","input":7}"#),
        (Responses, r#"{"model":"m","input":[{"role":"user","content":7}]}"#),
        (Chat, r#"{"model":"m","messages":[7]}"#),
        (Chat, r#"{"model":"m","messages":[{"role":"user","content":[{"type":"refusal","refusal":["a"]}]}]}"#),
        (Chat, r#"{"model":"m","messages":[{"role":"assistant","tool_calls":{"a":1}}]}"#),
        (Embeddings, r#"{"model":"m","input":[[true]]}"#),
        (Messages, r#"{"model":"m","messages":{"a":{"file_id":"x"}}}"#),
        (Messages, r#"{"model":"m","messages":[[{"file_id":"x"}]]}"#),
        (
            Messages,
            r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":{"source":{"type":"file"}}}]}]}"#,
        ),
        (Messages, r#"{"model":"m","messages":[],"system":[{"type":"text","source":[{"file_id":"x"}]}]}"#),
        (Embeddings, r#"{"model":"m","input":[{"image":"https://example.com/large.png"}]}"#),
    ] {
        if scan(endpoint, body.as_bytes()).is_ok() {
            passed.push(body);
        }
    }
    assert!(passed.is_empty(), "these pass: {passed:#?}");
}

/// "Contains a string like …": a key is a string too.
#[test]
fn a_stored_id_as_a_key_is_found() {
    let body = r#"{"model":"m","max_tokens":9,"messages":[],"mounts":{"file_011CNha8iCJcU1wXNR6q4V8w":{"path":"/a"}}}"#;
    assert!(scan(Messages, body.as_bytes()).is_err());
}

/// 05-names: the overhead is one per type of tool (browser toolset 6.610 to 6.670 tokens), not one number for all.
#[test]
fn a_toolset_costs_more_than_the_bound() {
    let body = r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":"hi"}],"tools":[{"type":"browser_toolset_20260801","name":"b"},{"type":"computer_toolset_20260801","name":"c"},{"type":"text_editor_20250728","name":"t"},{"type":"bash_20250124","name":"s"}]}"#;
    let found = scan(Messages, body.as_bytes()).unwrap();
    let bound = from_bytes(&found, body.len() as u64, &SIZE);
    let least = 285 + 6_610 + 4_520 + 974 + 325;
    assert!(bound >= least, "the bound is {bound}, the maker adds at least {least}");
}

/// The first event always says `output_tokens: 1`. That is no report of the thinking that follows.
#[test]
fn ten_minutes_of_silent_thinking_cost_one_token() {
    let stream = "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":500,\"output_tokens\":1}}}\n\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n";
    let tap = read(Messages, true, stream);
    let verdict = settle(&Facts {
        ending: Ending::CustomerLeft,
        sent: true,
        seen: tap.seen(),
        reported: tap.used(),
        own_input: 100,
        may_think: true,
        seconds: 600,
        min_tokens_per_s: 30,
        context_tokens: 1_000_000,
        limit_sent: 128_000,
        free_refusals: &FREE_REFUSALS,
    });
    assert_eq!(verdict.used.usage.output, 18_000);
}
