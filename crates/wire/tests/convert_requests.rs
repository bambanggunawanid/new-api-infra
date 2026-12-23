//! Requests in the other family's format.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_money::CacheAsk;
use blance_wire::Endpoint::{Chat, Messages};
use blance_wire::bound::{Media, ModelSize};
use blance_wire::convert::{ClaudeModel, Converted, ResponsesModel, chat_to_messages, messages_to_responses};
use blance_wire::error::{ApiError, Code};
use blance_wire::scan::scan;
use blance_wire::splice::Identity;
use blance_wire::{Endpoint, scan};
use bytes::Bytes;
use proptest::prelude::*;
use serde_json::{Value, json};

const SONNET: ClaudeModel<'static> = ClaudeModel {
    name: "claude-sonnet-5-6",
    forced_tools: false,
    mid_system: true,
    sampling: false,
    thinking_off: false,
    chat_cache: false,
};
const OLDER: ClaudeModel<'static> = ClaudeModel {
    forced_tools: true,
    mid_system: false,
    sampling: true,
    thinking_off: true,
    chat_cache: true,
    ..SONNET
};
const SOL: ResponsesModel<'static> = ResponsesModel { name: "gpt-6.1-sol", effort_none: false };
const WHO: Identity<'static> = Identity { end_user: "u1", cache_key: "k1" };

fn chat_with(body: &str, model: &ClaudeModel<'_>) -> Result<Converted, ApiError> {
    let body = Bytes::copy_from_slice(body.as_bytes());
    let found = scan(Chat, &body).unwrap_or_else(|e| panic!("{body:?}: {e}"));
    chat_to_messages(&body, &found, model, "u1")
}

fn messages_with(body: &str, model: &ResponsesModel<'_>) -> Result<Converted, ApiError> {
    let body = Bytes::copy_from_slice(body.as_bytes());
    let found = scan(Messages, &body).unwrap_or_else(|e| panic!("{body:?}: {e}"));
    messages_to_responses(&body, &found, model, &WHO)
}

/// The converted body as a tree. Core's own scanner has to accept it too.
fn tree(converted: &Converted, limit: u64, endpoint: Endpoint) -> Value {
    let body = converted.body(limit).to_bytes();
    scan::scan(endpoint, &body).unwrap_or_else(|e| panic!("{body:?}: {e}"));
    let count = converted.count_body().to_bytes();
    let count: Value = serde_json::from_slice(&count).unwrap();
    for name in ["stream", "metadata", "store", "max_tokens", "max_output_tokens", "include", "stop_sequences"] {
        assert_eq!(count.get(name), None);
    }
    serde_json::from_slice(&body).unwrap()
}

/// `messages` around one member of a Chat request.
fn chat(more: &str) -> Result<Converted, ApiError> {
    chat_with(&format!(r#"{{"model":"m","messages":[{{"role":"user","content":"hi"}}],{more}}}"#), &SONNET)
}

fn chat_messages(messages: &str) -> Result<Converted, ApiError> {
    chat_with(&format!(r#"{{"model":"m","messages":[{messages}]}}"#), &SONNET)
}

fn messages(more: &str) -> Result<Converted, ApiError> {
    messages_with(
        &format!(r#"{{"model":"m","max_tokens":9,"messages":[{{"role":"user","content":"hi"}}],{more}}}"#),
        &SOL,
    )
}

fn turns(messages: &str) -> Result<Converted, ApiError> {
    messages_with(&format!(r#"{{"model":"m","max_tokens":9,"messages":[{messages}]}}"#), &SOL)
}

fn recorded(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/requests/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn param(result: Result<Converted, ApiError>) -> String {
    let error = result.expect_err("must be refused");
    assert!(matches!(error.code, Code::FeatureNotOffered | Code::InvalidRequest));
    error.param.unwrap_or_default()
}

#[test]
fn a_real_chat_request_becomes_messages() {
    let mut body: Value = serde_json::from_str(&recorded("chat-python-full")).unwrap();
    for name in ["seed", "logprobs", "top_logprobs"] {
        let error = chat_with(&body.to_string(), &SONNET).unwrap_err();
        assert!(["seed", "logprobs", "top_logprobs"].contains(&error.param.as_deref().unwrap()));
        body.as_object_mut().unwrap().remove(name);
    }
    let converted = chat_with(&body.to_string(), &SONNET).unwrap();
    let picture = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    assert_eq!(
        tree(&converted, 256, Messages),
        json!({
            "model": "claude-sonnet-5-6",
            "max_tokens": 256,
            "stream": true,
            "metadata": {"user_id": "u1"},
            "stop_sequences": ["END"],
            "tools": [{"name": "get_weather", "description": "Weather", "strict": true, "input_schema":
                {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"], "additionalProperties": false}}],
            "output_config": {"effort": "low", "format": {"type": "json_schema", "schema":
                {"type": "object", "properties": {"x": {"type": "string"}}, "required": ["x"], "additionalProperties": false}}},
            "system": [{"type": "text", "text": "Be brief."}, {"type": "text", "text": "Answer in Indonesian."}],
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "Apa ini?"},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": picture}},
                    {"type": "image", "source": {"type": "url", "url": "https://example.com/a.png"}},
                    {"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": "JVBERi0xLjQK"}, "title": "a.pdf"},
                ]},
                {"role": "assistant", "content": [
                    {"type": "tool_use", "id": "call_A", "name": "get_weather", "input": {"city": "Jakarta"}},
                    {"type": "tool_use", "id": "call_B", "name": "get_weather", "input": {"city": "Bandung"}},
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "call_A", "content": [{"type": "text", "text": "31C"}]},
                    {"type": "tool_result", "tool_use_id": "call_B", "content": [{"type": "text", "text": "24C"}]},
                ]},
            ],
        })
    );
    assert_eq!(converted.ignored, ["metadata", "prompt_cache_key", "safety_identifier", "image_url.detail"]);
    assert_eq!((converted.cache, converted.anthropic_version), (CacheAsk::None, None));
}

#[test]
fn chat_fields_without_a_counterpart_are_refused() {
    for (field, name) in [
        (r#""seed":7"#, "seed"),
        (r#""logprobs":true"#, "logprobs"),
        (r#""top_logprobs":2"#, "top_logprobs"),
        (r#""logit_bias":{"1":2}"#, "logit_bias"),
        (r#""frequency_penalty":0.5"#, "frequency_penalty"),
        (r#""presence_penalty":1"#, "presence_penalty"),
        (r#""verbosity":"low""#, "verbosity"),
        (r#""temperature":0.2"#, "temperature"),
        (r#""top_p":0.2"#, "top_p"),
        (r#""stop":" ""#, "stop"),
        (r#""stop":["a",""]"#, "stop"),
        (r#""stop":7"#, "stop"),
        (r#""reasoning_effort":"none""#, "reasoning_effort"),
        (r#""reasoning_effort":"minimal""#, "reasoning_effort"),
        (r#""response_format":{"type":"json_object"}"#, "response_format"),
        (r#""response_format":{"type":"json_schema","json_schema":{"schema":{}}}"#, "response_format"),
        (r#""response_format":{"type":"json_schema","json_schema":{"strict":true}}"#, "response_format"),
        (r#""tool_choice":"required""#, "tool_choice"),
        (r#""tools":[{"type":"custom","custom":{"name":"a"}}]"#, "tools[0].type"),
        (r#""tools":[{"type":"function"}]"#, "tools[0].function"),
        (r#""tools":[{"type":"function","function":{"name":7}}]"#, "tools[0].function.name"),
        (r#""tools":[{"type":"function","function":{"name":"a","new":1}}]"#, "tools[0].function.new"),
        (r#""tools":[{"type":"function","function":{"name":"a"}}],"tool_choice":"required""#, "tool_choice"),
        (
            r#""tools":[{"type":"function","function":{"name":"a"}}],"tool_choice":{"type":"allowed_tools"}"#,
            "tool_choice",
        ),
        (r#""max_tokens":0"#, "max_completion_tokens"),
    ] {
        assert_eq!(param(chat(field)), name, "{field}");
    }
    for field in [
        r#""logprobs":false,"logit_bias":{},"frequency_penalty":0,"presence_penalty":0.0,"temperature":1,"top_p":1.0,"seed":null"#,
        r#""stop":[],"tools":[],"tool_choice":"auto","store":false,"n":1,"service_tier":"auto","response_format":{"type":"text"}"#,
    ] {
        let converted = chat(field).unwrap();
        let body = tree(&converted, 1, Messages);
        assert_eq!(body.as_object().unwrap().len(), 5, "{body}");
        assert!(converted.ignored.is_empty());
    }
}

#[test]
fn chat_messages_that_cannot_be_carried_over() {
    let last = r#"{"role":"user","content":"x"}"#;
    for (message, name) in [
        (r#"{"role":"function","content":"a"}"#, "messages[0].role"),
        (r#"{"role":"user","content":"a","new":1}"#, "messages[0].new"),
        (
            r#"{"role":"user","content":[{"type":"text","text":"a","image_url":{"url":"http://a"}}]}"#,
            "messages[0].content[0].image_url",
        ),
        (
            r#"{"role":"assistant","content":[{"type":"refusal","refusal":"a","text":"b"}]}"#,
            "messages[0].content[0].text",
        ),
        (
            r#"{"role":"system","content":[{"type":"image_url","image_url":{"url":"http://a"}}]}"#,
            "messages[0].content[0].type",
        ),
        (r#"{"role":"user","content":[{"type":"text","text":"a","new":1}]}"#, "messages[0].content[0].new"),
        (
            r#"{"role":"user","content":[{"type":"image_url","image_url":{"url":"data:image/bmp;base64,QQ=="}}]}"#,
            "messages[0].content[0].image_url.url",
        ),
        (r#"{"role":"user","content":[{"type":"image_url"}]}"#, "messages[0].content[0].image_url.url"),
        (
            r#"{"role":"user","content":[{"type":"file","file":{"file_data":"data:text/plain;base64,QQ=="}}]}"#,
            "messages[0].content[0].file",
        ),
        (r#"{"role":"user","content":[{"type":"refusal","refusal":"a"}]}"#, "messages[0].content[0].type"),
        (r#"{"role":"tool","content":"a"}"#, "messages[0].tool_call_id"),
        (
            r#"{"role":"assistant","tool_calls":[{"id":"c","type":"custom","custom":{"name":"a"}}]}"#,
            "messages[0].tool_calls[0].type",
        ),
        (r#"{"role":"assistant","tool_calls":[{"id":"c","type":"function"}]}"#, "messages[0].tool_calls[0]"),
        (
            r#"{"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{}}]}"#,
            "messages[0].tool_calls[0].function.name",
        ),
        (
            r#"{"role":"assistant","tool_calls":[{"id":"c","type":"function","function":{"name":"a","arguments":"[1]"}}]}"#,
            "messages[0].tool_calls[0].function.arguments",
        ),
    ] {
        assert_eq!(param(chat_messages(&format!("{message},{last}"))), name, "{message}");
    }
    assert_eq!(param(chat_messages("")), "messages");
    assert_eq!(param(chat_messages(r#"{"role":"user","content":""}"#)), "messages");
    let prefill = chat_messages(&format!(r#"{last},{{"role":"assistant","content":"a"}}"#));
    assert_eq!(param(prefill), "messages");
    assert_eq!(param(chat_with(r#"{"model":"m"}"#, &SONNET)), "messages");
}

/// openai-python sends the earlier answer back with all its empty fields.
#[test]
fn an_answer_that_comes_back_is_accepted() {
    let converted = chat_messages(
        r#"{"role":"user","content":[{"type":"text","text":""},{"type":"text","text":"a","prompt_cache_breakpoint":{"mode":"explicit"}}],"name":"ann"},
        {"content":null,"refusal":null,"role":"assistant","annotations":[],"audio":null,"function_call":null,"reasoning_content":"why","tool_calls":[
           {"index":0,"id":"call 1/x","type":"function","function":{"name":"n\u0061","arguments":""}},
           {"index":1,"id":"c2","type":"function","function":{"name":"b","arguments":" {\"z\": 1.0, \"a\":\"\\n\"}\n"}}]},
        {"role":"user","content":"later"},{"role":"tool","tool_call_id":"call 1/x","content":""},{"role":"tool","tool_call_id":"c2","content":"r"}"#,
    )
    .unwrap();
    let body = String::from_utf8(converted.body(5).to_bytes().to_vec()).unwrap();
    assert!(body.contains(r#""input":{"z": 1.0, "a":"\n"}"#), "the input is the model's own text: {body}");
    let body = tree(&converted, 5, Messages);
    let id = body["messages"][1]["content"][0]["id"].clone();
    assert!(id.as_str().unwrap().starts_with("callx_"));
    assert_eq!(body["messages"][1]["content"][0]["input"], json!({}));
    assert_eq!(body["messages"][1]["content"][0]["name"], "na");
    // Results stand first, whatever the client's order was.
    assert_eq!(
        body["messages"][2]["content"],
        json!([{"type":"tool_result","tool_use_id":id},
            {"type":"tool_result","tool_use_id":"c2","content":[{"type":"text","text":"r"}]},
            {"type":"text","text":"later"}])
    );
    assert_eq!(converted.ignored, ["messages.name", "prompt_cache_breakpoint"]);
}

#[test]
fn system_messages_find_their_place() {
    let talk = r#"{"role":"system","content":"s1"},{"role":"user","content":"a"},{"role":"developer","content":"s2"},
        {"role":"system","content":"s3"},{"role":"assistant","content":"b"},{"role":"system","content":"s4"},{"role":"user","content":"c"},{"role":"system","content":"s5"}"#;
    let shape = |converted: &Converted| {
        let body = tree(converted, 1, Messages);
        let system: Vec<String> =
            body["system"].as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect();
        let roles: Vec<String> =
            body["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap().to_owned()).collect();
        (system.join(","), roles.join(","))
    };
    let new = chat_messages(talk).unwrap();
    assert_eq!(shape(&new), ("s1,s4".into(), "user,system,assistant,user,system".into()));
    assert_eq!(new.ignored, ["messages.system_position"]);
    let old = chat_with(&format!(r#"{{"model":"m","messages":[{talk}]}}"#), &OLDER).unwrap();
    assert_eq!(shape(&old), ("s1,s2,s3,s4,s5".into(), "user,assistant,user".into()));
}

#[test]
fn what_older_models_can_do() {
    let tool = r#""tools":[{"type":"function","function":{"name":"a","parameters":{}}}]"#;
    let of = |more: &str| {
        let body = format!(r#"{{"model":"m","messages":[{{"role":"user","content":"hi"}}],{more}}}"#);
        chat_with(&body, &OLDER)
    };
    let converted = of(r#""temperature":0.20,"top_p":1,"reasoning_effort":"none""#).unwrap();
    assert_eq!(converted.anthropic_version, Some("2023-06-01"));
    let body = tree(&converted, 1, Messages);
    assert_eq!((&body["temperature"], &body["thinking"]), (&json!(0.2), &json!({"type":"disabled"})));
    assert_eq!(param(of(r#""temperature":1.5"#)), "temperature");
    for (choice, wanted) in [
        (r#""auto""#, Value::Null),
        (r#""none""#, json!({"type":"none"})),
        (r#""required""#, json!({"type":"any"})),
        (r#"{"type":"function","function":{"name":"a"}}"#, json!({"type":"tool","name":"a"})),
    ] {
        let body = tree(&of(&format!("{tool},\"tool_choice\":{choice}")).unwrap(), 1, Messages);
        assert_eq!(body["tool_choice"], wanted);
        assert_eq!(body["tools"][0]["input_schema"], json!({"type":"object","properties":{}}));
        let serial = format!("{tool},\"tool_choice\":{choice},\"parallel_tool_calls\":false");
        let body = tree(&of(&serial).unwrap(), 1, Messages);
        let flag = &body["tool_choice"]["disable_parallel_tool_use"];
        assert_eq!(flag, &if choice == r#""none""# { Value::Null } else { json!(true) });
    }
    assert_eq!(param(of(&format!("{tool},\"tool_choice\":{{\"type\":\"function\"}}"))), "tool_choice.function.name");
    assert_eq!(param(of(r#""tool_choice":"required""#)), "tool_choice");
}

#[test]
fn long_conversations_are_cached_when_the_model_has_it() {
    let talk = |words: usize, model: &ClaudeModel<'_>| {
        let text = "word ".repeat(words);
        let body = format!(
            r#"{{"model":"m","messages":[{{"role":"user","content":"{text}"}},{{"role":"assistant","content":"b"}},{{"role":"user","content":"c"}}]}}"#
        );
        chat_with(&body, model).unwrap()
    };
    let cached = talk(4_000, &OLDER);
    assert_eq!(cached.cache, CacheAsk::Minutes5);
    assert_eq!(tree(&cached, 1, Messages)["cache_control"], json!({"type":"ephemeral"}));
    for plain in [talk(100, &OLDER), talk(4_000, &SONNET)] {
        assert_eq!(plain.cache, CacheAsk::None);
        assert_eq!(tree(&plain, 1, Messages).get("cache_control"), None);
    }
}

#[test]
fn claude_code_can_use_an_openai_model() {
    for name in ["messages-claude-code-gpt", "messages-claude-code-auto"] {
        let text = recorded(name);
        let sent: Value = serde_json::from_str(&text).unwrap();
        let converted = messages_with(&text, &SOL).unwrap_or_else(|e| panic!("{name}: {e}"));
        let body = tree(&converted, 32_000, Endpoint::Responses);
        for (field, value) in [
            ("model", json!("gpt-6.1-sol")),
            ("max_output_tokens", json!(32_000)),
            ("store", json!(false)),
            ("stream", json!(true)),
            ("include", json!(["reasoning.encrypted_content"])),
            ("service_tier", json!("default")),
            ("safety_identifier", json!("u1")),
            ("prompt_cache_key", json!("k1")),
            ("stream_options", json!({"include_obfuscation": false})),
            ("tool_choice", json!("auto")),
        ] {
            assert_eq!(body[field], value, "{name} {field}");
        }
        assert_eq!(body["reasoning"]["effort"], sent["output_config"]["effort"]);
        let shown = sent["tools"].as_array().unwrap().iter().filter(|t| t["defer_loading"] != true);
        let names: Vec<_> = shown.map(|t| &t["name"]).collect();
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.iter().map(|t| &t["name"]).collect::<Vec<_>>(), names);
        assert!(tools.iter().all(|t| t["strict"] == false && t["type"] == "function"));
        let roles: Vec<_> = body["input"].as_array().unwrap().iter().map(|i| i["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["developer", "user", "developer"]);
        for hint in ["metadata", "cache_control", "context_management"] {
            assert!(converted.ignored.iter().any(|n| n == hint), "{name}: {hint}");
        }
    }
    let auto = messages_with(&recorded("messages-claude-code-auto"), &SOL).unwrap();
    assert!(auto.ignored.iter().any(|n| n == "safeguards"));
}

#[test]
fn a_whole_conversation_becomes_responses() {
    let converted = messages_with(
        r#"{"model":"m","max_tokens":3,"system":"Be brief.","tool_choice":{"type":"any","disable_parallel_tool_use":true},
        "tools":[{"name":"w","description":"d","input_schema":{"type":"object","properties":{"z":{},"a":{}}},"strict":true},{"name":"later","defer_loading":true},
                 {"name":"never","defer_loading":true},{"name":"gone"}],
        "thinking":{"type":"adaptive","display":"summarized"},"output_config":{"format":{"type":"json_schema","schema":{"type":"object","properties":{"why":{},"answer":{}}}},"task_budget":{"x":1}},
        "new_field":{"a":1},"temperature":1,"stop_sequences":[],
        "messages":[
          {"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}},{"type":"image","source":{"type":"url","url":"https://a/b"}},
             {"type":"document","title":"t.pdf","source":{"type":"base64","media_type":"application/pdf","data":"JVBE"}},{"type":"document","source":{"type":"text","media_type":"text/plain","data":"plain"}},
             {"type":"document","source":{"type":"content","content":[{"type":"text","text":"inner"}]}},{"type":"text","text":"","cache_control":{"type":"ephemeral"}},{"type":"text","text":"Apa?"}]},
          {"role":"assistant","content":[{"type":"thinking","thinking":"","signature":"bl1.72735f31.ENC=="},{"type":"thinking","thinking":"x","signature":"EqQB"},{"type":"redacted_thinking","data":"x"},
             {"type":"text","text":"Sebentar."},{"type":"tool_use","id":"toolu_1","name":"w","input":{"z": 1, "a": "\n"}},{"type":"tool_use","id":"toolu 2","name":"w","input":{}}]},
          {"role":"user","content":[{"type":"text","text":"and"},{"type":"tool_result","tool_use_id":"toolu_1","content":"31C"},
             {"type":"tool_result","tool_use_id":"toolu 2","is_error":true,"content":[{"type":"text","text":"no"},{"type":"tool_reference","tool_name":"later"}]},{"type":"tool_result","tool_use_id":"t3"}]},
          {"role":"system","content":[{"type":"tool_removal","tool":{"type":"tool_reference","name":"gone"}},{"type":"tool_addition","tool":{"type":"tool_definition","definition":{"name":"inline"}}}]},
          {"role":"system","content":"new rule","clear_at":"x"},
          {"role":"assistant","content":"ok"},{"role":"user","content":"go"}]}"#,
        &SOL,
    )
    .unwrap();
    let text = String::from_utf8(converted.body(3).to_bytes().to_vec()).unwrap();
    for kept in [r#"{"z":{},"a":{}}"#, r#"{"why":{},"answer":{}}"#, r#""{\"z\": 1, \"a\": \"\\n\"}""#] {
        assert!(text.contains(kept), "{kept} in {text}");
    }
    let body = tree(&converted, 3, Endpoint::Responses);
    let odd = body["input"][7]["call_id"].clone();
    assert!(odd.as_str().unwrap().starts_with("callx_"));
    assert_eq!(body["max_output_tokens"], 16, "the smallest limit Responses takes");
    assert_eq!(converted.least_limit, 16);
    assert_eq!(
        body["input"],
        json!([
            {"role":"developer","content":[{"type":"input_text","text":"Be brief."}]},
            {"role":"user","content":[
                {"type":"input_image","detail":"high","image_url":"data:image/png;base64,QUJD"},
                {"type":"input_image","detail":"high","image_url":"https://a/b"},
                {"type":"input_file","filename":"t.pdf","file_data":"data:application/pdf;base64,JVBE"},
                {"type":"input_text","text":"plain"},{"type":"input_text","text":"inner"},{"type":"input_text","text":"Apa?"}]},
            {"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"ENC=="},
            {"role":"assistant","content":"Sebentar."},
            {"type":"function_call","call_id":"toolu_1","name":"w","arguments":"{\"z\": 1, \"a\": \"\\n\"}"},
            {"type":"function_call","call_id":odd,"name":"w","arguments":"{}"},
            {"type":"function_call_output","call_id":"toolu_1","output":"31C"},
            {"type":"function_call_output","call_id":odd,"output":[{"type":"input_text","text":"[tool error]"},
                {"type":"input_text","text":"no"},{"type":"input_text","text":"The tool later is now available."}]},
            {"type":"function_call_output","call_id":"t3","output":""},
            {"role":"user","content":[{"type":"input_text","text":"and"}]},
            {"role":"developer","content":[{"type":"input_text","text":"new rule"}]},
            {"role":"assistant","content":"ok"},
            {"role":"user","content":[{"type":"input_text","text":"go"}]},
        ])
    );
    let names: Vec<_> = body["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["w", "later", "inline"]);
    assert_eq!((&body["tools"][0]["strict"], &body["tools"][1]["strict"]), (&json!(true), &json!(false)));
    assert_eq!(body["tools"][1]["parameters"], json!({"type":"object","properties":{}}));
    assert_eq!((&body["tool_choice"], &body["parallel_tool_calls"]), (&json!("required"), &json!(false)));
    assert_eq!(body["reasoning"], json!({"summary":"auto"}));
    assert_eq!(body["text"]["format"]["name"], "output");
    let ignored = [
        "output_config.task_budget",
        "new_field",
        "cache_control",
        "thinking",
        "redacted_thinking",
        "messages.clear_at",
    ];
    assert_eq!(converted.ignored, ignored);
}

/// What has no place in the other format is left out, named, and neither counted as a picture nor as a file.
#[test]
fn members_of_other_blocks_are_named() {
    let picture = r#"{"type":"image","source":{"type":"base64","media_type":"image/png","data":"QUJD"}}"#;
    let pdf = r#"{"type":"base64","media_type":"application/pdf","data":"JVBERi0x"}"#;
    let converted = turns(&format!(
        r#"{{"role":"user","content":[{{"type":"text","text":"a","content":[{picture}],"source":{pdf},"caller":{{"a":1}},"new":1,"new2":null}},
        {picture},{{"type":"image","source":{{"type":"url","url":"https://a/b"}}}},{{"type":"document","source":{pdf}}}]}}"#
    ))
    .unwrap();
    assert_eq!(converted.ignored, ["content.new", "content.source", "content.content"]);
    assert_eq!(converted.media, Media { images: 2, images_by_address: 1, files: 1, base64_bytes: 12 });
    let size = ModelSize { context_tokens: 100_000, image_tokens: 500, tool_overhead: 70 };
    // The limit is not known yet, so the bound leaves room for the longest number.
    let sent = converted.body(u64::MAX).len() as u64;
    assert_eq!(converted.input_bound(&size), sent - 12 + 2 * 500 + 1_024);
    let tools = messages(r#""tools":[{"name":"a"}]"#).unwrap();
    assert_eq!(tools.input_bound(&size), tools.body(u64::MAX).len() as u64 + 70 + 1_024);

    let chat = chat_messages(
        r#"{"role":"user","content":[{"type":"image_url","image_url":{"url":"data:image/png;base64,QUJD"}},{"type":"image_url","image_url":{"url":"https://a/b"}},{"type":"file","file":{"file_data":"data:application/pdf;base64,JVBERi0x"}}]}"#,
    )
    .unwrap();
    assert_eq!(chat.media, converted.media);
}

#[test]
fn messages_fields_without_a_counterpart_are_refused() {
    for (field, name) in [
        (r#""stop_sequences":["a"]"#, "stop_sequences"),
        (r#""temperature":0.3"#, "temperature"),
        (r#""top_p":0.3"#, "top_p"),
        (r#""top_k":3"#, "top_k"),
        (r#""thinking":{"type":"enabled","budget_tokens":2000}"#, "thinking.type"),
        (r#""thinking":{"type":"disabled"}"#, "thinking.type"),
        (r#""context_management":{"edits":[{"type":"clear_tool_uses_20250919"}]}"#, "context_management"),
        (r#""output_config":{"format":{"type":"text"}}"#, "output_config.format"),
        (r#""tools":[{"type":"bash_20250124","name":"bash"}]"#, "tools[0].type"),
        (r#""tools":[{"description":"no name"}]"#, "tools[0].name"),
        (r#""tools":[{"name":"a"}],"tool_choice":{"type":"tool"}"#, "tool_choice.name"),
        (r#""tools":[{"name":"a"}],"tool_choice":{"type":"new"}"#, "tool_choice.type"),
        (r#""max_tokens":0"#, "max_tokens"),
    ] {
        let body = format!(r#"{{"model":"m","messages":[{{"role":"user","content":"hi"}}],{field}}}"#);
        let error = messages_with(&body, &SOL).unwrap_err();
        assert_eq!(error.param.as_deref(), Some(name), "{field}");
        assert!(error.message.starts_with(name.split('[').next().unwrap()), "{error}");
    }
    let bash = messages(r#""tools":[{"type":"bash_20250124","name":"bash"}]"#).unwrap_err();
    assert!(bash.message.starts_with("tools.0: Input tag 'bash_20250124'"));
    let off = ResponsesModel { effort_none: true, ..SOL };
    let body =
        r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":"hi"}],"thinking":{"type":"disabled"}}"#;
    assert_eq!(
        tree(&messages_with(body, &off).unwrap(), 20, Endpoint::Responses)["reasoning"],
        json!({"effort":"none"})
    );
    let only = messages(r#""tools":[{"name":"a"}],"tool_choice":{"type":"tool","name":"a"}"#).unwrap();
    assert_eq!(tree(&only, 20, Endpoint::Responses)["tool_choice"], json!({"type":"function","name":"a"}));
    let none = messages(r#""tools":[{"name":"a"}],"tool_choice":{"type":"none"}"#).unwrap();
    assert_eq!(tree(&none, 20, Endpoint::Responses)["tool_choice"], "none");
}

#[test]
fn messages_that_cannot_be_carried_over() {
    for (message, name) in [
        (r#"{"role":"tool","content":"a"}"#, "messages[0].role"),
        (r#"{"role":"user","content":[{"type":"search_result","content":[]}]}"#, "messages[0].content[0].type"),
        (
            r#"{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/bmp","data":""}}]}"#,
            "messages[0].content[0].source.media_type",
        ),
        (r#"{"role":"user","content":[{"type":"image"}]}"#, "messages[0].content[0].source"),
        (r#"{"role":"user","content":[{"type":"document","source":{}}]}"#, "messages[0].content[0].source"),
        (
            r#"{"role":"user","content":[{"type":"document","source":{"type":"content","content":[{"type":"document","source":{"type":"text","data":"a"}}]}}]}"#,
            "messages[0].content[0].source.content[0].type",
        ),
        (r#"{"role":"assistant","content":[{"type":"server_tool_use","id":"x"}]}"#, "messages[0].content[0].type"),
        (r#"{"role":"assistant","content":[{"type":"tool_use","id":"x"}]}"#, "messages[0].content[0].name"),
    ] {
        let list = format!(r#"{message},{{"role":"user","content":"x"}}"#);
        assert_eq!(param(turns(&list)), name, "{message}");
    }
    let prefill = turns(r#"{"role":"user","content":"a"},{"role":"assistant","content":"b"}"#).unwrap_err();
    assert!(prefill.message.contains("assistant message prefill"));
    assert_eq!(param(turns("")), "messages");
}

/// A schema with keys in any order.
fn schema() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![Just("{\"type\":\"string\"}".to_owned()), Just("{ \"enum\": [1.0, 2e3] }".to_owned())];
    leaf.prop_recursive(3, 12, 4, |inner| {
        proptest::collection::vec(("[a-z]{1,6}", inner), 1..5).prop_map(|members| {
            let members: Vec<String> =
                members.iter().enumerate().map(|(i, (key, value))| format!("\"{key}{i}\": {value}")).collect();
            format!("{{\"type\":\"object\",\"properties\":{{{}}}}}", members.join(","))
        })
    })
}

proptest! {
    /// Models write fields in the order of the schema, so a schema and an input must arrive as they were sent.
    #[test]
    fn schemas_and_inputs_are_never_rebuilt(schema in schema(), input in schema(), text in any::<String>()) {
        let quoted = |t: &str| serde_json::to_string(t).unwrap();
        let body = format!(
            r#"{{"model":"m","tools":[{{"type":"function","function":{{"name":"n","parameters":{schema}}}}}],
            "response_format":{{"type":"json_schema","json_schema":{{"strict":true,"schema":{schema}}}}},
            "messages":[{{"role":"user","content":{}}},{{"role":"assistant","tool_calls":[{{"id":"c","type":"function","function":{{"name":"n","arguments":{}}}}}]}},{{"role":"tool","tool_call_id":"c","content":"."}}]}}"#,
            quoted(&text), quoted(&input),
        );
        let first = chat_with(&body, &OLDER).unwrap();
        let first = first.body(9).to_bytes();
        let first = std::str::from_utf8(&first).unwrap();
        prop_assert_eq!(first.matches(&schema).count() >= 2, true);
        let has_input = format!("\"input\":{input}");
        prop_assert!(first.contains(&has_input));

        // And on to the other family: Chat, Messages, Responses.
        let second = messages_with(first, &SOL).unwrap();
        let second = second.body(9).to_bytes();
        prop_assert!(std::str::from_utf8(&second).unwrap().matches(&schema).count() >= 2);
        let tree: Value = serde_json::from_slice(&second).unwrap();
        let items = tree["input"].as_array().unwrap();
        let call = items.iter().find(|i| i["type"] == "function_call").unwrap();
        prop_assert_eq!(call["arguments"].as_str().unwrap(), input.as_str());
        if !text.is_empty() {
            prop_assert_eq!(items[0]["content"][0]["text"].as_str().unwrap(), text.as_str());
        }
    }

    /// Whatever the scanner lets through, a conversion answers with a body or an error.
    #[test]
    fn damaged_requests_do_no_harm(changes in proptest::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..5)) {
        for (endpoint, name) in [(Chat, "chat-python-full"), (Messages, "messages-python-full"), (Messages, "messages-claude-code-gpt")] {
            let mut body = recorded(name).into_bytes();
            for (place, byte) in &changes {
                let at = place.index(body.len());
                body[at] = b"{}[]\",:\\0u"[usize::from(*byte) % 10];
            }
            let body = Bytes::from(body);
            let Ok(found) = scan(endpoint, &body) else { continue };
            let converted = if endpoint == Chat {
                chat_to_messages(&body, &found, &OLDER, "u")
            } else {
                messages_to_responses(&body, &found, &SOL, &WHO)
            };
            if let Ok(converted) = converted {
                let text = converted.body(1).to_bytes();
                prop_assert!(serde_json::from_slice::<Value>(&text).is_ok(), "{:?}", text);
            }
        }
    }
}
