//! The body for the provider: only what has to change changes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use blance_wire::Endpoint::{Chat, CountTokens, Embeddings, Messages, Responses};
use blance_wire::scan::scan;
use blance_wire::splice::{Changes, Identity, Preset, count_body, ignored, outgoing};
use blance_wire::{Endpoint, Kind};
use bytes::Bytes;
use proptest::prelude::*;
use serde_json::{Value, json};

const WHO: Identity<'static> = Identity { end_user: "u\"1", cache_key: "k1" };

fn send(endpoint: Endpoint, body: &str, limit: Option<u64>, preset: Preset) -> String {
    let bytes = Bytes::copy_from_slice(body.as_bytes());
    let found = scan(endpoint, &bytes).unwrap_or_else(|e| panic!("{body}: {e}"));
    let out = outgoing(&bytes, &found, &Changes { model: None, limit, identity: WHO, preset });
    assert_eq!(out.len(), out.to_bytes().len());
    String::from_utf8(out.to_bytes().to_vec()).unwrap()
}

#[test]
fn messages_get_an_identity_and_the_reserved_limit() {
    let send = |body: &str, limit| send(Messages, body, limit, Preset::OpenAi);
    assert_eq!(
        send(r#" { "model":"m", "max_tokens" : 9 ,"messages":[]}"#, Some(9)),
        r#" {"metadata":{"user_id":"u\"1"}, "model":"m", "max_tokens" : 9 ,"messages":[]}"#
    );
    assert_eq!(
        send(r#"{"metadata":null,"max_tokens":9,"model":"m"}"#, Some(7)),
        r#"{"metadata":null,"max_tokens":7,"model":"m"}"#
    );
    assert_eq!(
        send(r#"{"met\u0061data":{},"max_tokens":null,"model":"m"}"#, Some(7)),
        r#"{"met\u0061data":{},"max_tokens":7,"model":"m"}"#
    );
    assert_eq!(send(r#"{"model":"m"}"#, Some(7)), r#"{"metadata":{"user_id":"u\"1"},"max_tokens":7,"model":"m"}"#);
}

#[test]
fn a_count_is_forwarded_as_it_is() {
    let body = r#"{"model":"m","messages":[],"max_tokens":"odd"}"#;
    assert_eq!(send(CountTokens, body, Some(1), Preset::OpenAi), body);
}

#[test]
fn fields_of_each_endpoint_and_maker() {
    let read = |text: String| serde_json::from_str::<Value>(&text).unwrap();
    let chat = r#"{"model":"m","messages":[],"max_tokens":5,"n":1,"stream":true,"stream_options":{"include_usage":false},
        "store":true,"service_tier":"auto","prompt_cache_key":"mine","user":"x"}"#;
    assert_eq!(
        read(send(Chat, chat, None, Preset::OpenAi)),
        json!({"safety_identifier":"u\"1","max_completion_tokens":5,"model":"m","messages":[],"stream":true,
            "stream_options":{"include_usage":true,"include_obfuscation":false},"store":false,"service_tier":"default",
            "prompt_cache_key":"k1","user":"x"})
    );
    assert_eq!(
        read(send(Chat, chat, Some(4), Preset::Compatible)),
        json!({"model":"m","messages":[],"max_tokens":4,"stream":true,"stream_options":{"include_usage":true},"user":"x"})
    );
    // Without a stream there are no options for it.
    let plain = send(Chat, r#"{"model":"m","max_completion_tokens":8,"messages":[]}"#, Some(8), Preset::Compatible);
    assert_eq!(read(plain), json!({"max_tokens":8,"model":"m","messages":[]}));
    assert_eq!(
        read(send(Responses, r#"{"model":"m","input":"a","stream":true,"max_tool_calls":3}"#, Some(6), Preset::OpenAi)),
        json!({"max_output_tokens":6,"store":false,"service_tier":"default","safety_identifier":"u\"1",
            "prompt_cache_key":"k1","stream_options":{"include_obfuscation":false},"model":"m","input":"a","stream":true})
    );
    assert_eq!(
        read(send(Embeddings, r#"{"model":"m","input":"a","user":"x"}"#, None, Preset::OpenAi)),
        json!({"model":"m","input":"a","user":"u\"1"})
    );
}

#[test]
fn removed_fields_leave_no_comma_behind() {
    for body in [
        r#"{"model":"m","n":1}"#,
        r#"{"n":1,"model":"m"}"#,
        r#"{"n":1 , "model":"m" , "store":null , "max_completion_tokens":null }"#,
        r#"{"store":false,"service_tier":null,"n":1,"model":"m","prompt_cache_key":"a","safety_identifier":"b"}"#,
        "{\"n\":1,\n\"store\":false,\n\"model\":\"m\",\n\"max_completion_tokens\":4\n}",
    ] {
        let out: Value = serde_json::from_str(&send(Chat, body, Some(3), Preset::Compatible)).unwrap();
        assert_eq!(out, json!({"model":"m","max_tokens":3}), "{body}");
    }
}

#[test]
fn the_model_can_have_another_name() {
    let body = Bytes::from_static(br#"{"messages":[],"mod\u0065l":"m","max_tokens":1,"metadata":{}}"#);
    let found = scan(Messages, &body).unwrap();
    let changes = Changes { model: Some("maker/m-1"), limit: None, identity: WHO, preset: Preset::Compatible };
    let out = outgoing(&body, &found, &changes);
    assert_eq!(out.to_bytes(), r#"{"messages":[],"mod\u0065l":"maker/m-1","max_tokens":1,"metadata":{}}"#);
    assert_eq!(out.pieces().len(), 3);
}

#[test]
fn what_is_not_passed_on_is_named() {
    let names =
        |endpoint, body: &str, preset| ignored(&scan(endpoint, body.as_bytes()).unwrap(), body.as_bytes(), preset);
    let body = r#"{"model":"m","store":true,"safety_identifier":"x","prompt_cache_key":null}"#;
    assert_eq!(names(Chat, body, Preset::OpenAi), ["safety_identifier", "store"]);
    assert_eq!(names(Chat, body, Preset::Compatible), ["safety_identifier", "store"]);
    assert_eq!(names(Responses, r#"{"model":"m","input":"a","max_tool_calls":1}"#, Preset::OpenAi), ["max_tool_calls"]);
    assert_eq!(names(Embeddings, r#"{"model":"m","input":"a","user":"x"}"#, Preset::OpenAi), ["user"]);
    assert!(names(Messages, r#"{"model":"m"}"#, Preset::OpenAi).is_empty());
}

#[test]
fn a_counter_gets_only_what_it_knows() {
    let count = |endpoint, body: &str, model| {
        let body = Bytes::copy_from_slice(body.as_bytes());
        let out = count_body(&body, &scan(endpoint, &body).unwrap(), model);
        out.map(|b| String::from_utf8(b.to_bytes().to_vec()).unwrap())
    };
    let body = r#"{"max_tokens":9,"stream":true,"metadata":{},"model":"m","system":"s","new":1,"tools":[{"name": "a"}],
        "messages":[ ],"thinking":null,"output_config":{"effort":"low"},"cache_control":{"type":"ephemeral"},"tool_choice":{"type":"auto"}}"#;
    assert_eq!(
        count(Messages, body, None).unwrap(),
        r#"{"model":"m","messages":[ ],"system":"s","tools":[{"name": "a"}],"tool_choice":{"type":"auto"},"output_config":{"effort":"low"},"cache_control":{"type":"ephemeral"}}"#
    );
    let body = r#"{"model":"m","input":"a","instructions":"i","store":false,"max_output_tokens":4,"text":{}}"#;
    assert_eq!(count(Responses, body, Some("n")).unwrap(), r#"{"model":"n","input":"a","instructions":"i","text":{}}"#);
    assert_eq!(count(Chat, r#"{"model":"m"}"#, None), None);
    assert_eq!(count(Embeddings, r#"{"model":"m"}"#, None), None);
}

/// White space as people and machines write it.
fn space() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just(""), Just(" "), Just("\n  "), Just("\t")]
}

const MEMBERS: [&str; 14] = [
    r#""messages":[{"role":"user","content":"h\u00e9 \" }{"}]"#,
    r#""n":1"#,
    r#""store":true"#,
    r#""service_tier":"auto""#,
    r#""stream":true"#,
    r#""stream_options":null"#,
    r#""max_tokens":77"#,
    r#""max_completion_tokens":77"#,
    r#""prompt_cache_key":"a}\"b""#,
    r#""temperature":0.5"#,
    r#""metadata":{"n":1,"store":[true]}"#,
    r#""tools":[{"type":"function","function":{"name":"n"}}]"#,
    r#""safety_identifier":null"#,
    r#""user":"u""#,
];

proptest! {
    /// The members that stay are byte for byte the client's and in the client's order; the result is JSON.
    #[test]
    fn everything_outside_the_splices_is_the_input(
        order in proptest::sample::subsequence((0..MEMBERS.len()).collect::<Vec<_>>(), 0..=MEMBERS.len()).prop_shuffle(),
        spaces in proptest::collection::vec(space(), 60), openai in any::<bool>(), limit in proptest::option::of(1_u64..99),
        place in 0_usize..15,
    ) {
        let mut spaces = spaces.into_iter();
        let mut parts: Vec<&str> = order.iter().map(|i| MEMBERS[*i]).collect();
        parts.insert(place.min(parts.len()), r#""model":"m""#);
        let mut next = || spaces.next().unwrap();
        let members: Vec<String> = parts.iter().map(|p| format!("{}{p}{}", next(), next())).collect();
        let body = Bytes::from(format!("{}{{{}}}{}", next(), members.join(","), next()));

        let found = scan(Chat, &body).unwrap();
        let preset = if openai { Preset::OpenAi } else { Preset::Compatible };
        let out = outgoing(&body, &found, &Changes { model: None, limit, identity: WHO, preset });
        let text = out.to_bytes();
        let tree: Value = serde_json::from_slice(&text).unwrap();
        prop_assert!(scan(Chat, &text).is_ok(), "no doubled keys");

        // What nobody has to change stands there unchanged, in the same order.
        let ours = ["n", "store", "service_tier", "stream_options", "max_tokens", "max_completion_tokens", "prompt_cache_key", "safety_identifier"];
        let mut from = 0;
        for field in found.fields.iter().filter(|f| !ours.contains(&f.name.unwrap())) {
            let raw = &body[field.key.start - 1..field.value.end];
            let at = text[from..].windows(raw.len()).position(|w| w == raw);
            prop_assert!(at.is_some(), "{:?} is missing", field.name);
            from += at.unwrap() + raw.len();
        }
        // Every byte of the result is either the client's or one of the few small pieces of ours.
        let client = body.as_ptr_range();
        let new: usize = out.pieces().iter().filter(|p| !client.contains(&p.as_ptr())).map(Bytes::len).sum();
        prop_assert!(new < 300, "{new} new bytes");

        let (name, other) = if openai { ("max_completion_tokens", "max_tokens") } else { ("max_tokens", "max_completion_tokens") };
        prop_assert_eq!(tree.get(other), None);
        let asked = found.fields.iter().any(|f| f.kind == Kind::Number && f.name.unwrap().starts_with("max_")).then_some(77);
        // A null is only replaced, never doubled.
        prop_assert_eq!(tree.get(name).and_then(Value::as_u64), limit.or(asked));
        prop_assert_eq!(tree.get("n"), None);
        prop_assert_eq!(tree.get("store").cloned(), openai.then(|| json!(false)));
    }
}
