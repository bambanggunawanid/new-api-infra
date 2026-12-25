//! Every rule of what the scanner refuses, with what it must let through beside it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_money::CacheAsk;
use blance_wire::Endpoint::{Chat, CountTokens, Embeddings, Messages, Responses};
use blance_wire::error::{ApiError, Code};
use blance_wire::scan::{Limit, Reasoning, Scan, scan};
use blance_wire::{Endpoint, Kind};
use proptest::prelude::*;
use serde_json::{Value, json};

/// A small correct body with these members added.
fn body(endpoint: Endpoint, more: &str) -> String {
    let base = match endpoint {
        Messages => r#""model":"m","max_tokens":9,"messages":[]"#,
        CountTokens | Chat => r#""model":"m","messages":[]"#,
        Responses | Embeddings => r#""model":"m","input":"hi""#,
    };
    // The added members replace those of the same name.
    let added: Value = serde_json::from_str(&format!("{{{more}}}")).unwrap_or_default();
    let base: Value = serde_json::from_str(&format!("{{{base}}}")).unwrap();
    let kept = base.as_object().unwrap().iter().filter(|(name, _)| added.get(name).is_none());
    let mut parts: Vec<String> = kept.map(|(name, value)| format!("\"{name}\":{value}")).collect();
    parts.push(more.to_owned());
    parts.retain(|p| !p.is_empty());
    format!("{{{}}}", parts.join(","))
}

fn good(endpoint: Endpoint, more: &str) -> Scan {
    let body = body(endpoint, more);
    scan(endpoint, body.as_bytes()).unwrap_or_else(|e| panic!("{body}: {e}"))
}

fn bad(endpoint: Endpoint, more: &str) -> ApiError {
    let body = body(endpoint, more);
    match scan(endpoint, body.as_bytes()) {
        Ok(_) => panic!("{body} passed"),
        Err(error) => error,
    }
}

/// The refusal has this code, this path, and begins with these words.
fn refused(endpoint: Endpoint, more: &str, code: Code, param: &str, words: &str) {
    let error = bad(endpoint, more);
    assert_eq!((error.code, error.param.as_deref().unwrap_or_default()), (code, param), "{more}: {error}");
    assert!(error.message.starts_with(words), "{more}: {error}");
}

const WRONG: Code = Code::InvalidRequest;
const NO: Code = Code::FeatureNotOffered;

/// `messages` with one user message that has this content block.
fn block(block: &str) -> String {
    format!(r#""messages":[{{"role":"user","content":[{{"type":"text","text":"a"}},{block}]}}]"#)
}

fn input(item: &str) -> String {
    format!(r#""input":[{item}]"#)
}

#[test]
fn limits_are_plain_whole_numbers() {
    for (endpoint, name) in [
        (Messages, "max_tokens"),
        (Chat, "max_tokens"),
        (Chat, "max_completion_tokens"),
        (Responses, "max_output_tokens"),
    ] {
        for (text, limit) in [("0", Some(0)), ("128000", Some(128_000)), ("null", None)] {
            let found = good(endpoint, &format!("\"{name}\":{text}"));
            assert_eq!(found.limit, limit);
            assert!(found.field(name).is_some());
            assert_eq!(found.limit_field().is_some(), limit.is_some());
        }
        for text in ["1e5", "100000.0", "\"100000\"", "-1", "true", "[]", "{}", "99999999999999999999999"] {
            let words =
                if endpoint == Messages { "max_tokens: Must be a whole number" } else { "Must be a whole number" };
            refused(endpoint, &format!("\"{name}\":{text}"), WRONG, name, words);
        }
    }
    assert_eq!(good(Chat, r#""max_tokens":5,"max_completion_tokens":5"#).limit, Some(5));
    assert_eq!(good(Chat, r#""max_tokens":5,"max_completion_tokens":null"#).limit, Some(5));
    refused(Chat, r#""max_tokens":5,"max_completion_tokens":6"#, WRONG, "max_tokens", "Send either");
    // The counter has no limit of its own.
    assert_eq!(good(CountTokens, r#""max_tokens":"x""#).limit, None);
}

#[test]
fn a_limit_above_the_model() {
    let of = |endpoint, more: &str| good(endpoint, more);
    let messages = of(Messages, r#""max_tokens":32000"#);
    assert_eq!(messages.limit_for(8_000, 64_000, false), Ok(Limit { asked: 32_000, changed: false }));
    assert_eq!(messages.limit_for(8_000, 16_000, true), Ok(Limit { asked: 16_000, changed: true }));
    let error = messages.limit_for(8_000, 16_000, false).unwrap_err();
    assert_eq!((error.code, error.param.as_deref()), (WRONG, Some("max_tokens")));
    assert!(error.message.starts_with("max_tokens: 32000 > 16000"));
    let missing = scan(Messages, br#"{"model":"m","messages":[]}"#).unwrap();
    assert_eq!(missing.limit_for(8_000, 16_000, true).unwrap_err().message, "max_tokens: Field required");
    let chat = of(Chat, r#""max_completion_tokens":32000"#);
    assert_eq!(chat.limit_for(1, 16_000, false).unwrap_err().param.as_deref(), Some("max_completion_tokens"));
    assert_eq!(of(Chat, "").limit_for(8_000, 4_000, false), Ok(Limit { asked: 4_000, changed: true }));
    assert_eq!(of(Responses, "").limit_for(8_000, 64_000, false), Ok(Limit { asked: 8_000, changed: true }));
}

#[test]
fn stream_is_true_false_or_null() {
    for endpoint in [Messages, Chat, Responses] {
        for (text, stream) in [("true", true), ("false", false), ("null", false)] {
            assert_eq!(good(endpoint, &format!("\"stream\":{text}")).stream, stream);
        }
        for text in ["\"true\"", "1", "[]"] {
            assert_eq!(bad(endpoint, &format!("\"stream\":{text}")).param.as_deref(), Some("stream"));
        }
    }
}

#[test]
fn the_model_has_a_short_name() {
    let longest = "ü".repeat(100);
    assert_eq!(good(Chat, &format!("\"model\":\"{longest}\"")).model, longest);
    assert_eq!(good(Chat, r#""model":"\u006da""#).model, "ma");
    refused(Chat, &format!("\"model\":\"{longest}x\""), WRONG, "model", "The name of the model must have");
    refused(Chat, r#""model":"""#, WRONG, "model", "The name of the model must have");
    refused(Messages, r#""model":7"#, WRONG, "model", "model: The name of the model must be a string");
    assert_eq!(bad(Messages, r#""model":null"#).param.as_deref(), Some("model"));
    let error = scan(Chat, b"{}").unwrap_err();
    assert_eq!((error.param.as_deref(), error.message.as_str()), (Some("model"), "The field 'model' is missing."));
    assert_eq!(scan(Messages, b"{}").unwrap_err().message, "model: Field required");
}

#[test]
fn only_a_json_object_is_a_body() {
    for bad in ["", "[]", "\"x\"", "{\"model\":\"m\"} x", "{\"model\":\"m\",}", "{\"model\":\"\x01\"}", "\u{feff}{}"] {
        let error = scan(Chat, bad.as_bytes()).unwrap_err();
        assert_eq!((error.code, error.param), (WRONG, None), "{bad}");
    }
    assert!(scan(Chat, b"{\"model\":\"\xff\"}").unwrap_err().message.contains("near byte 10"));
    let deep = format!("\"metadata\":{}{}", "[".repeat(127), "]".repeat(127));
    good(Chat, &deep);
    let deep = format!("\"metadata\":{}{}", "[".repeat(200), "]".repeat(200));
    assert!(scan(Chat, format!("{{\"model\":\"m\",{deep}}}").as_bytes()).unwrap_err().message.contains("128 levels"));
}

#[test]
fn sizes_have_an_end() {
    let keys = |n: usize| (0..n).map(|i| format!("\"k{i}\":1")).collect::<Vec<_>>().join(",");
    let found = good(Messages, &keys(97));
    assert_eq!(found.fields.len(), 100);
    assert!(bad(Messages, &keys(98)).message.contains("at most 100 keys"));

    let tools = |n: usize| format!("\"tools\":[{}]", vec!["{}"; n].join(","));
    assert_eq!(good(Messages, &tools(2_000)).tools, 2_000);
    refused(Messages, &tools(2_001), WRONG, "tools[2000]", "tools.2000: A request may have at most 2000 tools");

    let blocks = |n: usize| format!("\"messages\":[{{\"content\":[{}]}}]", vec!["{}"; n].join(","));
    assert_eq!(good(Messages, &blocks(200_000)).blocks, 200_000);
    refused(Messages, &blocks(200_001), WRONG, "messages[0].content[200000]", "messages.0.content.200000: A request");
    let messages = |n: usize| format!("\"messages\":[{}]", vec!["{\"content\":\"a\"}"; n].join(","));
    assert_eq!(good(Messages, &messages(200_000)).blocks, 200_000);
    bad(Messages, &messages(200_001));
    bad(Chat, &messages(200_001));
    let items = vec!["{\"role\":\"user\",\"content\":\"a\"}"; 200_001].join(",");
    bad(Responses, &input(&items));
}

#[test]
fn doubled_keys() {
    for (endpoint, more, param) in [
        (Messages, r#""a":1,"\u0061":2"#, "a"),
        (Chat, r#""stream":true,"stream":true"#, "stream"),
        (Messages, r#""Max_Tokens":1"#, "Max_Tokens"),
        (Messages, "\"mes\u{17f}ages\":1", "mes\u{17f}ages"),
        (Chat, "\"\u{212a}\":1,\"STORE\":true", "STORE"),
        (Messages, r#""tools":[{"name":"a","x":1,"x":2}]"#, "tools[0].x"),
        (Chat, r#""tools":[{"type":"function","type":"function"}]"#, "tools[0].type"),
        (Chat, r#""tools":[{"type":"function","function":{"name":"a","name":"b"}}]"#, "tools[0].function.name"),
        (Messages, r#""thinking":{"budget_tokens":1,"budget_tokens":2}"#, "thinking.budget_tokens"),
        (Responses, r#""reasoning":{"effort":"low","effort":"low"}"#, "reasoning.effort"),
    ] {
        let error = bad(endpoint, more);
        // The Kelvin sign alone is no key of ours, so the test above also shows that it passes the comparison.
        if !more.contains('\u{212a}') {
            assert_eq!((error.code, error.param.as_deref()), (WRONG, Some(param)), "{more}");
        }
    }
    for (inside, param) in [
        (r#"{"type":"image","source":{"type":"base64","type":"file"}}"#, "source.type"),
        (r#"{"type":"image","source":{"foo":1,"foo":2}}"#, "source.foo"),
        (r#"{"type":"text","cache_control":{"ttl":"5m","ttl":"1h"}}"#, "cache_control.ttl"),
        (r#"{"type":"text","type":"container_upload"}"#, "type"),
        (r#"{"type":"image","source":{},"source":{}}"#, "source"),
    ] {
        assert_eq!(bad(Messages, &block(inside)).param.unwrap(), format!("messages[0].content[1].{param}"));
    }
    good(Messages, r#""a":1,"b":2,"tools":[{"name":"a","x":1,"y":2}]"#);
    // What the customer's own tools contain is the customer's business.
    good(Messages, r#""tools":[{"name":"a","input_schema":{"x":1,"x":2}}]"#);
}

#[test]
fn tools_of_the_messages_format() {
    for kind in [
        r#""type":"custom","#,
        r#""type":null,"#,
        "",
        r#""type":"bash_20250124","#,
        r#""type":"text_editor_20250728","#,
        r#""type":"memory_20250818","#,
        r#""type":"computer_toolset_20260801","#,
        r#""type":"browser_toolset_20260801","#,
        r#""type":"wait_20261101","#,
    ] {
        good(Messages, &format!(r#""tools":[{{{kind}"name":"a"}}]"#));
        good(CountTokens, &format!(r#""tools":[{{{kind}"name":"a"}}]"#));
    }
    for kind in [
        "web_search_20250305",
        "web_fetch_20250910",
        "code_execution_20250825",
        "tool_search_tool_regex_20251119",
        "advisor_20260301",
        "mcp_toolset",
        "future_thing_1",
        "custom ",
        "",
    ] {
        let words = format!("tools.1: Input tag '{kind}' is not offered here.");
        let tools = format!(r#""tools":[{{"name":"a"}},{{"type":"{kind}","name":"b"}}]"#);
        refused(Messages, &tools, NO, "tools[1].type", words.trim_end());
        let addition = format!(
            r#"{{"type":"tool_addition","tool":{{"type":"tool_definition","definition":{{"type":"{kind}"}}}}}}"#
        );
        refused(
            Messages,
            &block(&addition),
            NO,
            "messages[0].content[1].tool.definition.type",
            "messages.0.content.1.tool.definition: Input tag",
        );
    }
    good(Messages, &block(r#"{"type":"tool_addition","tool":{"type":"tool_reference","name":"a"}}"#));
    good(Messages, &block(r#"{"type":"tool_addition","tool":{"type":"tool_definition","definition":{"name":"a"}}}"#));
    assert_eq!(bad(Messages, r#""tools":[7]"#).param.as_deref(), Some("tools[0]"));
    assert_eq!(bad(Messages, r#""tools":{}"#).param.as_deref(), Some("tools"));
    assert_eq!(bad(Messages, r#""tools":[{"type":7}]"#).param.as_deref(), Some("tools[0].type"));
    good(Messages, r#""tools":null"#);
}

#[test]
fn fields_of_the_messages_format() {
    for field in [
        r#""container":"container_x""#,
        r#""mcp_servers":[{}]"#,
        r#""fallbacks":[{"model":"x"}]"#,
        r#""fallback_credit_token":"x""#,
        r#""compaction":{}"#,
        r#""thread":{}"#,
        r#""resumption":{}"#,
        r#""billing_policy":{}"#,
        r#""context_management":{"edits":[{"type":"clear_thinking_20251015"},{"type":"compact_20260112"}]}"#,
    ] {
        let name = field.split('"').nth(1).unwrap();
        let words = format!("{name}: Extra inputs are not permitted.");
        refused(Messages, field, NO, name, &words);
        refused(CountTokens, field, NO, name, &words);
        good(Messages, &format!("\"{name}\":null"));
    }
    refused(Messages, r#""speed":"fast""#, NO, "speed", "speed: Only the standard");
    refused(Messages, r#""speed":1"#, NO, "speed", "speed: ");
    refused(Messages, r#""inference_geo":"us""#, NO, "inference_geo", "inference_geo: ");
    for field in [
        r#""speed":"standard""#,
        r#""inference_geo":"global""#,
        r#""speed":null"#,
        r#""mcp_servers":[]"#,
        r#""fallbacks":[]"#,
        r#""context_management":{"edits":[{"type":"clear_tool_uses_20250919"}]}"#,
        r#""context_management":[]"#,
    ] {
        good(Messages, field);
    }
}

#[test]
fn unknown_fields() {
    let ids = ["file_011CNha8iCJcU1wXNR6q4V8w", "skill_01AbCdEfGhIjKlMnOpQrStUv", "container_011CPR5CNjB747bTd36fQLFk"];
    for id in ids {
        refused(
            Messages,
            &format!(r#""new":{{"a":["{id}"]}}"#),
            NO,
            "new.a[0]",
            "new.a.0: Extra inputs are not permitted.",
        );
        good(
            Messages,
            &format!(r#""metadata":{{"user_id":"{id}"}},"diagnostics":{{"x":"{id}"}},"safeguards":["{id}"]"#),
        );
        good(Messages, &format!(r#""new":"see {id}""#));
    }
    for word in [
        "tool_reference",
        "data_exfiltration",
        "shell_commands",
        "file_0",
        "A_01AbCdEfGhIjKlMnOpQr",
        "file_1AbCdEfGhIjKlMnOpQrS",
    ] {
        good(Messages, &format!(r#""new":["{word}"]"#));
    }
    let text = body(Messages, r#""new_thing":1,"\u0062":[2]"#);
    assert_eq!(scan(Messages, text.as_bytes()).unwrap().unknown_fields(text.as_bytes()), ["new_thing", "b"]);
    for endpoint in [Chat, Responses, Embeddings] {
        refused(endpoint, r#""top_k":1"#, NO, "top_k", "The field 'top_k' is not offered here.");
        good(endpoint, r#""top_k":null"#);
    }
}

#[test]
fn files_and_addresses_of_the_messages_format() {
    let at = "messages[0].content[1]";
    for (inside, param) in [
        (r#"{"type":"image","source":{"type":"file","file_id":"f"}}"#, ".source.type"),
        (r#"{"type":"document","source":{"file_id":"f"}}"#, ".source.file_id"),
        (r#"{"type":"container_upload","file":"x"}"#, ""),
        (r#"{"type":"new","deep":{"file_id":"x"}}"#, ".deep.file_id"),
        (r#"{"type":"document","source":{"type":"url","url":"https://a"}}"#, ".source"),
        (
            r#"{"type":"tool_result","content":[{"source":{"type":"url","url":"u"},"type":"document"}]}"#,
            ".content[0].source",
        ),
        (
            r#"{"type":"document","source":{"type":"content","content":[{"type":"image","source":{"type":"file"}}]}}"#,
            ".source.content[0].source.type",
        ),
    ] {
        let error = bad(Messages, &block(inside));
        assert_eq!((error.code, error.param.unwrap()), (NO, format!("{at}{param}")), "{inside}");
    }
    let found = good(
        Messages,
        &block(
            r#"{"type":"image","source":{"data":"QUJD","type":"base64","media_type":"image/png"}},
               {"type":"image","source":{"type":"url","url":"https://a"}},
               {"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"QUJDRA=="}},
               {"type":"document","source":{"type":"text","data":"plain"},"title":"t"},
               {"type":"document","source":{"type":"content","content":"twelve bytes"}},
               {"type":"tool_result","content":[{"type":"image","source":{"type":"base64","data":"QQ=="}}]},
               {"type":"text","text":"xy","source":{"type":"base64","data":"this is no picture"}}"#,
        ),
    );
    assert_eq!(
        (found.media.images, found.media.images_by_address, found.media.files, found.media.base64_bytes),
        (3, 1, 1, 16)
    );
    assert_eq!(found.text_bytes, 1 + 5 + 1 + 12 + 2);
    // A key inside the model's own tool call means nothing.
    good(Messages, &block(r#"{"type":"tool_use","input":{"file_id":"x","type":"image","source":{"type":"file"}}}"#));
}

#[test]
fn a_signature_of_ours_stays_away_from_anthropic() {
    let messages = r#""messages":[{"role":"user","content":"a"},{"role":"assistant","content":[{"type":"thinking","thinking":"","signature":"bl1.7273.abc"}]}]"#;
    for text in [messages.to_owned(), messages.replace("bl1.", "\\u0062l1.")] {
        let text = body(Messages, &text);
        let found = scan(Messages, text.as_bytes()).unwrap();
        let error = found.check_unconverted(text.as_bytes()).unwrap_err();
        assert_eq!(error.message, "messages.1.content.0: Invalid `signature` in `thinking` block");
        assert_eq!(error.param.as_deref(), Some("messages[1].content[0].signature"));
        assert_eq!(error.code, WRONG);
        assert!(found.tied_to_provider);
    }
    let fine = body(Messages, &messages.replace("bl1.", "EqQB"));
    assert_eq!(scan(Messages, fine.as_bytes()).unwrap().check_unconverted(fine.as_bytes()), Ok(()));
}

#[test]
fn fields_of_responses() {
    let fine = r#""instructions":"i","tool_choice":"auto","parallel_tool_calls":true,"text":{"verbosity":"low","format":{"type":"json_schema","schema":{"file_id":1}}},
        "reasoning":{"effort":"low","summary":"auto","generate_summary":null,"context":"all_turns"},"include":["x"],
        "stream_options":{"include_obfuscation":true},"truncation":"auto","temperature":1,"top_p":1,"top_logprobs":0,
        "prompt_cache_key":"k","prompt_cache_options":{"mode":"explicit","ttl":"30m"},"prompt_cache_retention":"in_memory",
        "metadata":{"file_id":"x"},"store":false,"service_tier":"auto","user":"u","safety_identifier":"s",
        "client_metadata":{"a":"b"},"personality":"friendly","image":{},"max_tool_calls":3"#;
    let found = good(Responses, fine);
    assert_eq!((found.reasoning, found.cache, found.text_bytes), (Reasoning::On, CacheAsk::Minutes5, 3));
    good(Responses, r#""store":null,"service_tier":"default","reasoning":null,"previous_response_id":null"#);
    for (field, param) in [
        (r#""store":true"#, "store"),
        (r#""service_tier":"priority""#, "service_tier"),
        (r#""previous_response_id":"r""#, "previous_response_id"),
        (r#""conversation":"c""#, "conversation"),
        (r#""prompt":{"id":"p"}"#, "prompt"),
        (r#""background":true"#, "background"),
        (r#""context_management":[]"#, "context_management"),
        (r#""moderation":{}"#, "moderation"),
        (r#""access_programs":{}"#, "access_programs"),
        (r#""reasoning":{"mode":"pro"}"#, "reasoning.mode"),
        (r#""reasoning":{"experimental":{}}"#, "reasoning.experimental"),
        (r#""stream_options":{"include_usage":true}"#, "stream_options.include_usage"),
        (r#""prompt_cache_options":{"prewarm":true}"#, "prompt_cache_options.prewarm"),
        (r#""prompt_cache_options":{"comparison_response_id":"r"}"#, "prompt_cache_options.comparison_response_id"),
    ] {
        let error = bad(Responses, field);
        assert_eq!((error.code, error.param.as_deref()), (NO, Some(param)), "{field}");
    }
    assert_eq!(bad(Responses, r#""reasoning":7"#).code, WRONG);
}

#[test]
fn tools_of_responses_in_every_place() {
    let places = [
        (r#""tools":[@]"#, "tools[0]"),
        (
            r#""tools":[{"type":"function","name":"a"},{"type":"namespace","name":"n","tools":[@]}]"#,
            "tools[1].tools[0]",
        ),
        (r#""input":[{"type":"additional_tools","tools":[@]}]"#, "input[0].tools[0]"),
        (
            r#""input":[{"type":"additional_tools","tools":[{"type":"namespace","tools":[@]}]}]"#,
            "input[0].tools[0].tools[0]",
        ),
        (r#""input":[{"type":"tool_search_output","tools":[@]}]"#, "input[0].tools[0]"),
    ];
    for (place, path) in places {
        for tool in [
            r#"{"type":"function","name":"a","parameters":{"type":"web_search","file_id":"x"}}"#,
            r#"{"type":"custom","name":"a","format":{"type":"grammar","definition":"x"}}"#,
            r#"{"type":"namespace","name":"a","tools":[]}"#,
            r#"{"type":"tool_search","execution":"client"}"#,
            r#"{"execution":"client","type":"tool_search"}"#,
        ] {
            good(Responses, &place.replace('@', tool));
        }
        for kind in
            ["web_search", "file_search", "code_interpreter", "image_generation", "mcp", "computer_use", "shell"]
        {
            let error = bad(Responses, &place.replace('@', &format!("{{\"type\":\"{kind}\"}}")));
            assert_eq!((error.code, error.param.unwrap()), (NO, format!("{path}.type")), "{place}");
            assert_eq!(error.message, format!("Tools of the type '{kind}' are not offered here."));
        }
        for server in [r#"{"type":"tool_search"}"#, r#"{"type":"tool_search","execution":"server"}"#] {
            assert_eq!(bad(Responses, &place.replace('@', server)).param.unwrap(), format!("{path}.type"));
        }
        assert_eq!(bad(Responses, &place.replace('@', "{}")).code, WRONG);
    }
}

#[test]
fn items_of_responses() {
    for item in [
        r#"{"role":"user","content":"a"}"#,
        r#"{"type":null,"role":"user","content":"a"}"#,
        r#"{"type":"message","id":"msg_1","role":"assistant","content":[{"type":"output_text","text":"a","annotations":[]}]}"#,
        r#"{"type":"reasoning","summary":[{"type":"summary_text","text":"a"}],"content":[{"type":"reasoning_text","text":"b"}]}"#,
        r#"{"type":"function_call","call_id":"c","name":"n","arguments":"{\"file_id\":1}"}"#,
        r#"{"type":"function_call_output","call_id":"c","output":"x"}"#,
        r#"{"type":"function_call_output","call_id":"c","output":[{"type":"input_text","text":"x"}]}"#,
        r#"{"type":"custom_tool_call","input":"x"}"#,
        r#"{"type":"custom_tool_call_output","output":"x"}"#,
        r#"{"type":"additional_tools","tools":[]}"#,
        r#"{"type":"tool_search_call","execution":"client","arguments":{"file_id":"x"}}"#,
        r#"{"type":"tool_search_output","tools":[]}"#,
    ] {
        good(Responses, &input(item));
    }
    for (item, param) in [
        (r#"{"type":"item_reference","id":"x"}"#, "input[0].type"),
        (r#"{"id":"msg_1"}"#, "input[0]"),
        (r#"{"type":null,"id":"msg_1"}"#, "input[0]"),
        (r#"{"type":"web_search_call"}"#, "input[0].type"),
        (r#"{"type":"computer_call_output","output":{"file_id":"x"}}"#, "input[0].type"),
        (
            r#"{"type":"function_call_output","output":[{"type":"input_image","file_id":"x"}]}"#,
            "input[0].output[0].file_id",
        ),
    ] {
        let error = bad(Responses, &input(item));
        assert_eq!((error.code, error.param.as_deref()), (NO, Some(param)), "{item}");
    }
    assert_eq!(bad(Responses, &input("7")).param.as_deref(), Some("input[0]"));
    assert_eq!(bad(Responses, &input(r#"{"type":7}"#)).param.as_deref(), Some("input[0].type"));
    let found = good(Responses, &input(r#"{"type":"reasoning","encrypted_content":"abcd","summary":[]}"#));
    assert_eq!((found.tied_to_provider, found.sealed_bytes, found.blocks), (true, 4, 1));
    assert!(!good(Responses, &input(r#"{"type":"reasoning","encrypted_content":null}"#)).tied_to_provider);
}

#[test]
fn security_4_thinking_that_is_only_named_is_a_stored_item() {
    // As the SDKs give it back when nobody asked for the sealed text.
    for item in [
        r#"{"id":"rs_1","summary":[],"type":"reasoning","encrypted_content":null,"content":null,"status":null}"#,
        r#"{"type":"reas\u006fning","id":"rs_1","summary":[{"type":"summary_text","text":"a"}]}"#,
    ] {
        let error = bad(Responses, &input(item));
        assert_eq!((error.code, error.param.as_deref()), (NO, Some("input[0]")), "{item}");
        assert!(error.message.contains(r#""include": ["reasoning.encrypted_content"]"#), "{}", error.message);
    }
    for item in [
        r#"{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"gAAA"}"#,
        r#"{"type":"reasoning","id":"rs_1","summary":[],"content":[{"type":"reasoning_text","text":"b"}]}"#,
        r#"{"type":"reasoning","id":null,"summary":[{"type":"summary_text","text":"a"}]}"#,
        r#"{"type":"function_call","id":"fc_1","call_id":"c","name":"n","arguments":"{}"}"#,
    ] {
        good(Responses, &input(item));
    }
}

#[test]
fn content_parts_of_chat_and_responses() {
    let chat = |part: &str| format!(r#""messages":[{{"role":"user","content":[{part}]}}]"#);
    let responses = |part: &str| input(&format!(r#"{{"role":"user","content":[{part}]}}"#));
    for part in [
        r#"{"type":"text","text":"a"}"#,
        r#"{"type":"refusal","refusal":"a"}"#,
        r#"{"type":"input_text","text":"a"}"#,
        r#"{"type":"output_text","text":"a"}"#,
        r#"{"type":"image_url","image_url":{"url":"data:image/png;base64,QUJD","detail":"low"}}"#,
        r#"{"type":"input_image","image_url":"HTTPS://example.com/a.png"}"#,
        r#"{"type":"file","file":{"filename":"a.pdf","file_data":"data:application/pdf;base64,QUJD"}}"#,
        r#"{"type":"input_file","filename":"a.pdf","file_data":"data:application/pdf;base64,QUJD","file_id":null}"#,
    ] {
        good(Chat, &chat(part));
        good(Responses, &responses(part));
    }
    for (part, param) in [
        (r#"{"type":"input_audio","input_audio":{"data":"x"}}"#, "type"),
        (r#"{"type":"text","input_audio":{"data":"x"}}"#, "input_audio"),
        (r#"{"type":"file","file":{"file_id":"f"}}"#, "file.file_id"),
        (r#"{"type":"input_file","file_id":"f"}"#, "file_id"),
        (r#"{"type":"input_file","file_url":"https://a"}"#, "file_url"),
        (r#"{"type":"input_file","file_data":"https://a"}"#, "file_data"),
        (r#"{"type":"input_image","file_id":"f"}"#, "file_id"),
        (r#"{"type":"text","text":"a","x":[{"y":{"file_id":"f"}}]}"#, "x[0].y.file_id"),
        (r#"{"type":"text","text":"a","x":{"prewarm":true}}"#, "x.prewarm"),
        (r#"{"type":"text","text":"a","x":{"comparison_response_id":"r"}}"#, "x.comparison_response_id"),
        (r#"{"type":"video","video":"x"}"#, "type"),
    ] {
        for (endpoint, more, at) in
            [(Chat, chat(part), "messages[0].content[0]"), (Responses, responses(part), "input[0].content[0]")]
        {
            let error = bad(endpoint, &more);
            assert_eq!((error.code, error.param.unwrap()), (NO, format!("{at}.{param}")), "{part}");
        }
    }
    for part in [r#"{"text":"a"}"#, r#""a""#, r#"{"type":"image_url","image_url":{"url":"ftp://a"}}"#, r#"{"type":1}"#]
    {
        assert_eq!(bad(Chat, &chat(part)).code, WRONG, "{part}");
    }
    let found = good(
        Chat,
        &chat(
            r#"{"type":"image_url","image_url":{"url":"data:image/png;base64,QUJDRA=="}},{"type":"image_url","image_url":{"url":"data:image/svg+xml,<svg>"}},
               {"type":"image_url","image_url":{"url":"http://a"}},{"type":"file","file":{"file_data":"data:application/pdf;base64,QQ=="}}"#,
        ),
    );
    assert_eq!(
        (found.media.images, found.media.images_by_address, found.media.files, found.media.base64_bytes),
        (3, 1, 1, 12)
    );
}

#[test]
fn fields_of_chat() {
    let found = good(
        Chat,
        r#""n":1,"modalities":["text"],"service_tier":"default","stream_options":{"include_usage":true},"store":true,
        "logit_bias":{"1":2},"prompt_cache_options":{"mode":"explicit","ttl":"30m"},"reasoning_effort":"none",
        "response_format":{"type":"json_schema","json_schema":{"schema":{"file_id":{}}}}"#,
    );
    assert!(found.include_usage && found.reasoning == Reasoning::Off);
    good(Chat, r#""n":null,"audio":null,"functions":null,"service_tier":null,"modalities":null"#);
    for (field, param) in [
        (r#""n":2"#, "n"),
        (r#""n":1.0"#, "n"),
        (r#""modalities":["text","audio"]"#, "modalities"),
        (r#""modalities":"text""#, "modalities"),
        (r#""audio":{"voice":"x"}"#, "audio"),
        (r#""prediction":{}"#, "prediction"),
        (r#""moderation":{}"#, "moderation"),
        (r#""web_search_options":{}"#, "web_search_options"),
        (r#""functions":[]"#, "functions"),
        (r#""function_call":"auto""#, "function_call"),
        (r#""service_tier":"flex""#, "service_tier"),
        (r#""prompt_cache_options":{"prewarm":1}"#, "prompt_cache_options.prewarm"),
        (r#""tools":[{"type":"web_search"}]"#, "tools[0].type"),
        (r#""tools":[{"type":"namespace","tools":[]}]"#, "tools[0].type"),
        (r#""tools":[{"type":"mcp"}]"#, "tools[0].type"),
    ] {
        let error = bad(Chat, field);
        assert_eq!((error.code, error.param.as_deref()), (NO, Some(param)), "{field}");
    }
    good(
        Chat,
        r#""tools":[{"type":"function","function":{"name":"a","parameters":{"file_id":1}}},{"type":"custom","custom":{"name":"b"}}]"#,
    );
    let sound = body(Chat, r#""messages":[{"role":"assistant","audio":{"id":"audio_1"}}]"#);
    let found = scan(Chat, sound.as_bytes()).unwrap();
    assert_eq!(found.check_unconverted(sound.as_bytes()).unwrap_err().param.as_deref(), Some("messages[0].audio"));
}

#[test]
fn cache_lifetimes() {
    let asks = |endpoint, more: &str| good(endpoint, more).cache;
    let on = |control: &str| block(&format!(r#"{{"type":"text","text":"a","cache_control":{control}}}"#));
    assert_eq!(asks(Messages, ""), CacheAsk::None);
    assert_eq!(asks(Messages, &on("null")), CacheAsk::None);
    assert_eq!(asks(Messages, &on(r#"{"type":"ephemeral"}"#)), CacheAsk::Minutes5);
    assert_eq!(asks(Messages, &on(r#"{"type":"ephemeral","ttl":null}"#)), CacheAsk::Minutes5);
    assert_eq!(asks(Messages, &on(r#"{"type":"ephemeral","ttl":"5m"}"#)), CacheAsk::Minutes5);
    for long in [r#"{"ttl":"1h"}"#, r#"{"ttl":"24h"}"#, r#"{"ttl":300}"#, r#"{"ttl":"\u0035m"}"#, "true"] {
        assert_eq!(asks(Messages, &on(long)), CacheAsk::Hour1, "{long}");
    }
    assert_eq!(asks(Messages, r#""cache_control":{"type":"ephemeral"}"#), CacheAsk::Minutes5);
    assert_eq!(
        asks(Messages, r#""system":[{"type":"text","text":"a","cache_control":{"ttl":"1h"}}]"#),
        CacheAsk::Hour1
    );
    assert_eq!(asks(Messages, r#""tools":[{"name":"a","cache_control":{}}]"#), CacheAsk::Minutes5);
    assert_eq!(asks(Messages, r#""tools":[{"name":"a","input_schema":{"cache_control":{}}}]"#), CacheAsk::None);
    let nested = r#"{"type":"tool_result","content":[{"type":"text","text":"a","cache_control":{"ttl":"1h"}}]}"#;
    assert_eq!(asks(Messages, &block(nested)), CacheAsk::Hour1);
    let point = |ttl: &str| {
        input(&format!(
            r#"{{"role":"user","content":[{{"type":"input_text","text":"a","prompt_cache_breakpoint":{{"mode":"explicit"{ttl}}}}}]}}"#
        ))
    };
    assert_eq!(asks(Responses, &point("")), CacheAsk::Minutes5);
    assert_eq!(asks(Responses, &point(r#","ttl":"30m""#)), CacheAsk::Minutes5);
    assert_eq!(asks(Responses, &point(r#","ttl":"12h""#)), CacheAsk::Hour1);
    assert_eq!(asks(Chat, r#""prompt_cache_options":{"ttl":"12h"}"#), CacheAsk::Hour1);
    assert_eq!(asks(Chat, r#""prompt_cache_retention":"24h""#), CacheAsk::Hour1);
    assert_eq!(asks(Chat, r#""prompt_cache_retention":"in_memory""#), CacheAsk::None);
}

#[test]
fn thinking() {
    let of = |more: &str| {
        let found = good(Messages, more);
        (found.reasoning, found.thinking_budget)
    };
    assert_eq!(of(""), (Reasoning::Unsaid, None));
    assert_eq!(of(r#""thinking":null"#), (Reasoning::Unsaid, None));
    assert_eq!(of(r#""thinking":{"budget_tokens":4096,"type":"enabled"}"#), (Reasoning::On, Some(4_096)));
    assert_eq!(of(r#""thinking":{"type":"adaptive"}"#), (Reasoning::On, None));
    assert_eq!(of(r#""thinking":{"type":"disabled"}"#), (Reasoning::Off, None));
    refused(
        Messages,
        r#""thinking":{"budget_tokens":1e5}"#,
        WRONG,
        "thinking.budget_tokens",
        "thinking.budget_tokens: Must",
    );
    assert_eq!(good(Chat, r#""reasoning_effort":"high""#).reasoning, Reasoning::On);
    assert_eq!(good(Responses, r#""reasoning":{"effort":"none"}"#).reasoning, Reasoning::Off);
}

#[test]
fn what_is_measured() {
    let found = good(
        Messages,
        r#""system":"\u00e9","tools":[{"name":"a"}],"messages":[{"role":"user","content":"four"},{"role":"assistant","content":[
           {"type":"thinking","thinking":"ab","signature":"1234"},{"type":"redacted_thinking","data":"123"},
           {"type":"tool_use","input":{"a": 1}},{"type":"web_search_tool_result","content":[{"encrypted_content":"12"}]}]}]"#,
    );
    assert_eq!((found.text_bytes, found.tool_bytes, found.sealed_bytes), (2 + 4 + 2, 12 + 8, 9));
    assert!(found.tied_to_provider);
    let found = good(
        Chat,
        r#""messages":[{"role":"assistant","content":null,"refusal":"no","reasoning_content":"abc","tool_calls":[
           {"index":0,"id":"c","type":"function","function":{"name":"n","arguments":"{\"a\":1}"}},{"custom":{"input":"xy"}}],
           "function_call":{"arguments":"{}"}},{"role":"tool","content":"31C"}]"#,
    );
    assert_eq!((found.text_bytes, found.tool_bytes, found.blocks), (8, 7 + 2 + 2, 3));
    assert_eq!(good(Embeddings, r#""input":["ab","c"]"#).text_bytes, 3);
    let ids = good(Embeddings, r#""input":[[1,2],[3]]"#);
    assert_eq!((ids.token_ids, ids.text_bytes), (3, 0));
    let text = body(Chat, r#""prompt_cache_key":"a\"b""#);
    let found = scan(Chat, text.as_bytes()).unwrap();
    assert_eq!(found.text(text.as_bytes(), "prompt_cache_key").unwrap(), "a\"b");
    assert_eq!(found.text(text.as_bytes(), "messages"), None);
    assert_eq!(found.field("messages").unwrap().kind, Kind::Array);
}

/// The bodies real clients send.
#[test]
fn recorded_requests_pass() {
    let mut count = 0;
    for file in std::fs::read_dir(format!("{}/tests/fixtures/requests", env!("CARGO_MANIFEST_DIR"))).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        let endpoint = match name.split('-').next().unwrap() {
            "messages" => Messages,
            "count_tokens" => CountTokens,
            "chat" => Chat,
            "responses" => Responses,
            _ => Embeddings,
        };
        let body = std::fs::read(&path).unwrap();
        let found = scan(endpoint, &body).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(found.check_unconverted(&body), Ok(()), "{name}");
        assert_eq!(found.unknown_fields(&body), Vec::<String>::new(), "{name}");
        let tree: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json!(found.model), tree["model"], "{name}");
        assert_eq!(found.stream, tree["stream"] == true, "{name}");
        for field in &found.fields {
            let value: Value = serde_json::from_slice(field.value.of(&body)).unwrap();
            assert_eq!(value, tree[field.name.unwrap()], "{name}");
        }
        count += 1;
    }
    assert_eq!(count, 19);
    let codex =
        std::fs::read(format!("{}/tests/fixtures/requests/responses-codex-sol.json", env!("CARGO_MANIFEST_DIR")));
    assert!(scan(Responses, &codex.unwrap()).unwrap().tools > 10);
}

proptest! {
    #[test]
    fn random_bytes_do_no_harm(raw in proptest::collection::vec(any::<u8>(), 0..200), which in 0_usize..5) {
        let endpoint = [Messages, CountTokens, Chat, Responses, Embeddings][which];
        let _ = scan(endpoint, &raw);
    }

    /// Real bodies with a few bytes changed: whatever happens, it is an answer and not a panic.
    #[test]
    fn damaged_bodies_do_no_harm(
        changes in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..6), cut in any::<prop::sample::Index>(),
    ) {
        for (endpoint, name) in [(Messages, "messages-python-full"), (Chat, "chat-python-full"), (Responses, "responses-python")] {
            let mut body = std::fs::read(format!("{}/tests/fixtures/requests/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
            for (place, byte) in &changes {
                let at = place.index(body.len());
                body[at] = b"{}[]\",:\\0u"[usize::from(*byte) % 10];
            }
            if let Err(error) = scan(endpoint, &body) {
                prop_assert!(error.message.len() < 700 && error.param.unwrap_or_default().len() <= 400);
            }
            let _ = scan(endpoint, &body[..cut.index(body.len())]);
        }
    }
}
