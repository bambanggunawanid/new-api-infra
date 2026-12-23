//! Attacks on the time a body takes before anything is reserved. The limits count only in release mode.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

#[path = "clock/mod.rs"]
mod clock;

use blance_wire::Endpoint::Messages;
use blance_wire::convert::{ResponsesModel, messages_to_responses};
use blance_wire::scan::scan;
use blance_wire::splice::Identity;
use bytes::Bytes;
use clock::Work;

const RELEASE: bool = !cfg!(debug_assertions);
const SIZE: usize = if RELEASE { 32 << 20 } else { 1 << 20 };

/// Each pair leads FNV-1a with 64 bits from the same state to the same state, so 2^7 keys share one hash.
const STEPS: [(&str, &str); 7] = [
    (r#"6[)aR}!ur*u"#, r#"?3>edOWO1ee"#),
    (r#"HmL,k#g:L8U"#, r#"Zp+*n4//d;+"#),
    (r#"Wg8$!SN4EVi"#, r#"{(}uaS}fiMj"#),
    (r#":VFZDcQ-Q9|"#, r#"(G%0C.18C4f"#),
    (r#"mW5k$hPfUPq"#, r#"GZA2((oD^AB"#),
    (r#"dAa)@$$GNT9"#, r#"S`r&1`'J-HM"#),
    (r#"Cx:3=7U@}[o"#, r#"'5yb]_VJaxl"#),
];

fn key(number: usize, same_hash: bool) -> String {
    if same_hash {
        STEPS.iter().enumerate().map(|(i, (a, b))| if number >> i & 1 == 0 { *a } else { *b }).collect()
    } else {
        format!("{number:077}")
    }
}

fn best(body: &[u8]) -> u128 {
    (0..3)
        .map(|_| {
            let start = Work::start();
            scan(Messages, body).unwrap();
            start.millis()
        })
        .min()
        .unwrap()
}

#[test]
fn keys_with_the_same_hash_make_the_scan_slow() {
    let body = |same: bool| {
        let keys: Vec<String> = (0..99).map(|i| format!("\"{}\":1", key(i, same))).collect();
        let block = format!(r#"{{"source":{{{}}}}}"#, keys.join(","));
        let blocks = vec![block.as_str(); SIZE / (block.len() + 1)].join(",");
        format!(r#"{{"model":"m","messages":[{{"role":"user","content":[{blocks}]}}]}}"#)
    };
    let (usual, hostile) = (best(body(false).as_bytes()), best(body(true).as_bytes()));
    println!("usual keys {usual} ms, keys with one hash {hostile} ms, {SIZE} bytes");
    assert!(!RELEASE || hostile < 200, "{hostile} ms");
}

#[test]
fn a_nested_document_is_read_again_at_every_level() {
    // `source` stands before `type`, so every look-up steps over everything inside.
    const LEVELS: usize = 39;
    let filler = vec!["0"; SIZE / 2 - 5_000].join(",");
    let body = format!(
        r#"{{"model":"m","max_tokens":9,"messages":[{{"role":"user","content":[{}{{"x":[{filler}],"type":"text","text":"a"}}{}]}}]}}"#,
        r#"{"source":{"content":["#.repeat(LEVELS),
        r#"],"type":"content"},"type":"document"}"#.repeat(LEVELS),
    );
    let body = Bytes::from(body);
    let start = Work::start();
    let found = scan(Messages, &body).unwrap();
    let scanned = start.millis();
    let start = Work::start();
    let model = ResponsesModel { name: "gpt-6.1-sol", effort_none: false };
    let refused = messages_to_responses(&body, &found, &model, &Identity { end_user: "u", cache_key: "k" });
    let took = start.millis();
    println!("{} bytes: scan {scanned} ms, conversion {took} ms", body.len());
    assert_eq!(
        refused.unwrap_err().message,
        "messages.0.content.0.source.content.0.type: Only text and images can stand inside a document."
    );
    assert!(took < 10 * scanned.max(20), "the conversion took {took} ms, the scan {scanned} ms");
}

#[test]
fn one_large_schema_is_read_again_and_again() {
    let filler = vec!["0"; SIZE / 2 - 5_000].join(",");
    let body = Bytes::from(format!(
        r#"{{"model":"m","max_tokens":9,"messages":[{{"role":"user","content":"a"}}],"tools":[{{"input_schema":{{"enum":[{filler}]}},"name":"n"}}]}}"#
    ));
    let start = Work::start();
    let found = scan(Messages, &body).unwrap();
    let scanned = start.millis();
    let start = Work::start();
    let model = ResponsesModel { name: "gpt-6.1-sol", effort_none: false };
    messages_to_responses(&body, &found, &model, &Identity { end_user: "u", cache_key: "k" }).unwrap();
    let took = start.millis();
    println!("one schema: scan {scanned} ms, conversion {took} ms");
    assert!(took < 10 * scanned.max(20), "the conversion took {took} ms, the scan {scanned} ms");
}
