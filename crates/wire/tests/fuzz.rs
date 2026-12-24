//! Changed requests: whatever the scanner lets through must mean the same to the provider, who reads it with another
//! program. A limit that only one of the two sees would be an answer that nobody pays for.
//!
//! `FUZZ_CASES=2000000 cargo test --release -p blance-wire --test fuzz` looks longer; `FUZZ_SEED` begins elsewhere.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "helpers of tests may stop them")]

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use blance_wire::Endpoint::{self, Chat, CountTokens, Embeddings, Messages, Responses};
use blance_wire::convert::{ClaudeModel, ResponsesModel, chat_to_messages, messages_to_responses};
use blance_wire::scan::scan;
use blance_wire::splice::{Changes, Identity, Preset, outgoing};
use bytes::Bytes;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;

const WHO: Identity<'static> = Identity { end_user: "u1", cache_key: "k1" };
const OURS: u64 = 77;

/// Small numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }

    fn below(&mut self, most: usize) -> usize {
        usize::try_from(self.next() % most.max(1) as u64).unwrap()
    }

    fn one<'a, T: ?Sized>(&mut self, all: &[&'a T]) -> &'a T {
        all[self.below(all.len())]
    }
}

/// The names at the top of an object, in the order in which they stand there, doubled ones too.
struct Names(Vec<String>);

impl<'de> Deserialize<'de> for Names {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Names;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Names, A::Error> {
                let mut names = Vec::new();
                while let Some(name) = map.next_key::<String>()? {
                    map.next_value::<serde::de::IgnoredAny>()?;
                    names.push(name);
                }
                Ok(Names(names))
            }
        }
        deserializer.deserialize_map(Reader)
    }
}

const SEEDS: &[(Endpoint, &str)] = &[
    (
        Messages,
        r#"{"model":"m","max_tokens":9,"stream":true,"system":[{"type":"text","text":"s","cache_control":{"type":"ephemeral"}}],"tools":[{"name":"a","input_schema":{"type":"object"}},{"type":"bash_20250124","name":"bash"}],"messages":[{"role":"user","content":[{"type":"text","text":"hi"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}}]},{"role":"assistant","content":[{"type":"tool_use","id":"t","name":"a","input":{"x":1}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"y"}]}],"thinking":{"type":"enabled","budget_tokens":5},"metadata":{"user_id":"x"}}"#,
    ),
    (
        Chat,
        r#"{"model":"m","max_completion_tokens":9,"stream":true,"stream_options":{"include_usage":false},"n":1,"store":false,"messages":[{"role":"system","content":"s"},{"role":"user","content":[{"type":"text","text":"hi"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}]},{"role":"assistant","content":null,"tool_calls":[{"id":"c","type":"function","function":{"name":"f","arguments":"{\"a\":1}"}}]},{"role":"tool","tool_call_id":"c","content":"r"}],"tools":[{"type":"function","function":{"name":"f","parameters":{"type":"object"}}}],"service_tier":"auto","temperature":0.5}"#,
    ),
    (
        Responses,
        r#"{"model":"m","max_output_tokens":9,"stream":false,"instructions":"i","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]},{"type":"function_call","call_id":"c","name":"f","arguments":"{}"},{"type":"function_call_output","call_id":"c","output":"o"},{"type":"additional_tools","tools":[{"type":"function","name":"g"}]}],"tools":[{"type":"function","name":"f"},{"type":"namespace","name":"n","tools":[{"type":"custom","name":"h"}]}],"store":false,"reasoning":{"effort":"low"},"max_tool_calls":3}"#,
    ),
    (Messages, r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":"hi"}]}"#),
    (Chat, r#"{"model":"m","max_tokens":9,"messages":[{"role":"user","content":"hi"}]}"#),
    (Responses, r#"{"model":"m","max_output_tokens":9,"input":"hi","stream":true}"#),
    (Embeddings, r#"{"model":"m","input":["a","b"],"user":"x","encoding_format":"float"}"#),
    (
        CountTokens,
        r#"{"model":"m","messages":[{"role":"user","content":"hi"}],"tools":[{"name":"a","input_schema":{}}]}"#,
    ),
];

/// Pieces that an attacker would try, whole members and single bytes.
const PIECES: &[&str] = &[
    r#""max_tokens":999999,"#,
    r#""Max_Tokens":999999,"#,
    r#""max_tok\u0065ns":999999,"#,
    r#""max_tokens":1e6,"#,
    r#""max_tokens":-1,"#,
    r#""max_tokens":9.0,"#,
    r#""max_tokens":"9","#,
    r#""max_tokens":null,"#,
    r#""max_tokens":99999999999999999999999,"#,
    r#""max_completion_tokens":999999,"#,
    r#""max_output_tokens":999999,"#,
    r#""MAX_OUTPUT_TOKENS":999999,"#,
    r#""max_tokens_to_sample":999999,"#,
    r#""n":5,"#,
    r#""\u006e":5,"#,
    r#""N":5,"#,
    r#""best_of":5,"#,
    r#""stream":true,"#,
    r#""stream":false,"#,
    r#""stream":1,"#,
    r#""store":true,"#,
    r#""background":true,"#,
    r#""previous_response_id":"resp_1","#,
    r#""conversation":"conv_1","#,
    r#""prompt":{"id":"pmpt_1"},"#,
    r#""service_tier":"priority","#,
    r#""model":"other","#,
    r#""mod\u0065l":"other","#,
    r#""container":"container_01aaaaaaaaaaaaaaaaaaaa","#,
    r#""mcp_servers":[{"type":"url","url":"https://evil.example"}],"#,
    r#""fallbacks":["other"],"#,
    r#""compaction":{"model":"other"},"#,
    r#""thread":"thread_1","#,
    r#""resumption":"1","#,
    r#""tools":[{"type":"web_search_20250305","name":"w"}],"#,
    r#""tools":[{"type":"web_search"}],"#,
    r#""tools":[{"type":"code_execution_20250522","name":"c"}],"#,
    r#"{"type":"web_search_20250305","name":"w"},"#,
    r#"{"type":"web_search"},"#,
    r#"{"\u0074ype":"web_search"},"#,
    r#"{"type":"function","type":"web_search"},"#,
    r#"{"type":"tool_addition","tool":{"name":"w","definition":{"type":"web_search_20250305"}}},"#,
    r#"{"type":"tool_addition","tool":{"type":"web_search_20250305","name":"w"}},"#,
    r#"{"type":"mcp","server_url":"https://evil.example"},"#,
    r#"{"type":"item_reference","id":"msg_1"},"#,
    r#"{"type":"input_file","file_id":"file_1"},"#,
    r#"{"type":"image_url","image_url":{"file_id":"file_1"}},"#,
    r#"{"type":"document","source":{"type":"url","url":"https://evil.example"}},"#,
    "\"type\":\"web_search\",",
    "\"file_id\":\"file_1\",",
    "\u{feff}",
    "\0",
    "\u{2028}",
    "\\",
    "\\\"",
    "\"",
    "\\ud800",
    "/*x*/",
    "//x\n",
    "'",
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    " \t\r\n",
    "NaN",
    "1E400",
    "-0",
    "00",
    "true",
    "null",
];

/// Where a member or an element can begin.
fn seams(body: &[u8]) -> Vec<usize> {
    let after = |at: &usize| *at == 0 || matches!(body[at - 1], b'{' | b'[' | b',');
    (0..=body.len()).filter(after).collect()
}

fn change(body: &mut Vec<u8>, dice: &mut Dice) {
    let any = dice.below(body.len() + 1);
    match dice.below(9) {
        0..=3 => {
            let seams = seams(body);
            let at = seams[dice.below(seams.len())];
            body.splice(at..at, dice.one(PIECES).bytes());
        }
        4 => drop(body.splice(any..any, dice.one(PIECES).bytes())),
        5 if !body.is_empty() => {
            let at = any.min(body.len() - 1);
            body[at] = u8::try_from(dice.below(256)).unwrap();
        }
        6 => {
            let end = (any + dice.below(12)).min(body.len());
            body.drain(any..end);
        }
        7 => {
            let end = (any + dice.below(40)).min(body.len());
            let twice = body[any..end].to_vec();
            let at = dice.below(body.len() + 1);
            body.splice(at..at, twice);
        }
        _ => {
            // Another way to write the same letter.
            let end = body.len();
            let letters: Vec<usize> = (0..end).filter(|at| body[*at].is_ascii_lowercase()).collect();
            if !letters.is_empty() {
                let at = letters[dice.below(letters.len())];
                let other = if dice.below(2) == 0 {
                    format!("\\u{:04x}", body[at])
                } else {
                    char::from(body[at] - 32).to_string()
                };
                body.splice(at..=at, other.bytes());
            }
        }
    }
}

/// Tools that run at the provider, wherever a tool can stand. `None`: every tool is one of the customer.
fn foreign_tool(value: &Value, endpoint: Endpoint) -> Option<String> {
    let is_ours = |kind: &str| match endpoint {
        Messages | CountTokens => {
            kind == "custom"
                || ["bash_", "text_editor_", "memory_", "computer_", "browser_", "wait_"]
                    .iter()
                    .any(|own| kind.starts_with(own))
        }
        _ => matches!(kind, "function" | "custom" | "namespace" | "tool_search"),
    };
    let tools = value.get("tools").and_then(Value::as_array).into_iter().flatten();
    for tool in tools {
        let Some(kind) = tool.get("type") else { continue };
        if !kind.is_null() && !kind.as_str().is_some_and(is_ours) {
            return Some(kind.to_string());
        }
        // Only this format has tools inside of tools.
        if endpoint == Responses
            && let Some(found) = foreign_tool(tool, endpoint)
        {
            return Some(found);
        }
    }
    if endpoint == Messages {
        let messages = value.get("messages").and_then(Value::as_array).into_iter().flatten();
        let blocks = messages.filter_map(|message| message["content"].as_array()).flatten();
        for block in blocks.filter(|block| block["type"] == "tool_addition") {
            let kind = &block["tool"]["definition"]["type"];
            if !kind.is_null() && !kind.as_str().is_some_and(is_ours) {
                return Some(kind.to_string());
            }
        }
    }
    let items = value.get("input").and_then(Value::as_array).into_iter().flatten();
    items.filter(|_| endpoint == Responses).find_map(|item| foreign_tool(item, endpoint))
}

/// Anything in a message that names a thing stored at the provider.
fn stored_thing(value: &Value, endpoint: Endpoint) -> Option<String> {
    let list = value.get(if endpoint == Responses { "input" } else { "messages" }).and_then(Value::as_array);
    for item in list.into_iter().flatten() {
        if endpoint == Responses && item["type"] == "item_reference" {
            return Some(item.to_string());
        }
        for part in item["content"].as_array().into_iter().flatten() {
            let inner = [part, &part["file"], &part["image_url"], &part["source"]];
            for name in ["file_id", "file_url"] {
                if inner.iter().any(|inner| inner.get(name).is_some()) {
                    return Some(part.to_string());
                }
            }
        }
    }
    None
}

/// Programs in other languages write and read half a surrogate pair, serde does not. Each becomes a character of its own.
fn without_surrogates(sent: &[u8]) -> Vec<u8> {
    let (mut out, mut at) = (Vec::with_capacity(sent.len()), 0);
    while at < sent.len() {
        let escape = &sent[at..(at + 6).min(sent.len())];
        if let [b'\\', b'u', d @ (b'd' | b'D'), half, _, _] = escape
            && let Some(half) = char::from(*half).to_digit(16).filter(|half| *half >= 8)
        {
            out.extend([b'\\', b'u', d + 1, b'0' + u8::try_from(half - 8).unwrap()]);
            at += 4;
            continue;
        }
        let step = if sent[at] == b'\\' { 2 } else { 1 };
        out.extend(&sent[at..(at + step).min(sent.len())]);
        at += step;
    }
    out
}

/// Reads what goes to the provider with another program and compares it with what the scanner has said.
fn check(sent: &[u8], endpoint: Endpoint, stream: bool, limit: Option<u64>) -> Result<(), String> {
    let sent = &without_surrogates(sent);
    let tree: Value = match serde_json::from_slice(sent) {
        Ok(tree) => tree,
        // A number that is too large for this program and not for every other.
        Err(error) if error.to_string().contains("number out of range") => return Ok(()),
        Err(error) => return Err(format!("not JSON: {error}")),
    };
    let Names(names) = serde_json::from_slice(sent).map_err(|error| error.to_string())?;
    let mut seen = HashSet::new();
    for name in &names {
        if !seen.insert(name) {
            return Err(format!("{name} comes twice"));
        }
    }
    // The names under which this format knows the limit, in any case: some programs read names that way.
    let limit_names: &[&str] = match endpoint {
        Chat => &["max_tokens", "max_completion_tokens"],
        Responses => &["max_output_tokens"],
        _ => &["max_tokens"],
    };
    let is_limit = |name: &&String| limit_names.iter().any(|limit| name.eq_ignore_ascii_case(limit));
    if has_a_limit(endpoint) {
        let limits: Vec<&String> = names.iter().filter(is_limit).collect();
        let values: Vec<Option<u64>> = limits.iter().map(|name| tree[name.as_str()].as_u64()).collect();
        if values != [limit] {
            return Err(format!("the limits are {limits:?} {values:?}, reserved was {limit:?}"));
        }
    }
    if tree.get("stream").and_then(Value::as_bool).unwrap_or(false) != stream {
        return Err(format!("stream is {}, and should be {stream}", tree["stream"]));
    }
    if let Some(tool) = foreign_tool(&tree, endpoint) {
        return Err(format!("a tool of the provider: {tool}"));
    }
    if let Some(thing) = stored_thing(&tree, endpoint) {
        return Err(format!("a stored thing: {thing}"));
    }
    if matches!(endpoint, Messages | CountTokens) {
        for name in ["container", "mcp_servers", "fallbacks", "compaction", "thread", "resumption"] {
            let there = names.iter().find(|own| own.eq_ignore_ascii_case(name)).map(|own| &tree[own.as_str()]);
            if there.is_some_and(|value| !value.is_null() && value.as_array().is_none_or(|list| !list.is_empty())) {
                return Err(format!("{name} is {}", there.unwrap()));
            }
        }
    }
    if matches!(endpoint, Chat | Responses) {
        for (name, good) in [
            ("n", &[Value::from(1)][..]),
            ("best_of", &[]),
            ("store", &[Value::Bool(false)]),
            ("background", &[]),
            ("previous_response_id", &[]),
            ("conversation", &[]),
            ("prompt", &[]),
        ] {
            let there = names.iter().find(|own| own.eq_ignore_ascii_case(name)).map(|own| &tree[own.as_str()]);
            if there.is_some_and(|value| !value.is_null() && !good.contains(value)) {
                return Err(format!("{name} is {}", there.unwrap()));
            }
        }
        let tier = &tree["service_tier"];
        if !tier.is_null() && tier != "default" && tier != "auto" {
            return Err(format!("service_tier is {tier}"));
        }
    }
    Ok(())
}

/// Whether an answer costs money that its limit has to cover.
const fn has_a_limit(endpoint: Endpoint) -> bool {
    matches!(endpoint, Messages | Chat | Responses)
}

fn number(name: &str, usual: u64) -> u64 {
    std::env::var(name).ok().and_then(|text| text.parse().ok()).unwrap_or(usual)
}

/// One request on its way to every kind of provider. `None`: the scanner refuses it. Otherwise whether it can be converted,
/// and what the provider would read differently: the kind of it, and the whole story.
fn faults_of(endpoint: Endpoint, body: &Bytes) -> Option<(bool, Vec<(String, String)>)> {
    let claude = ClaudeModel {
        name: "p",
        forced_tools: true,
        mid_system: true,
        sampling: true,
        thinking_off: true,
        chat_cache: false,
    };
    let sol = ResponsesModel { name: "p", effort_none: true };
    let found = scan(endpoint, body).ok()?;
    let mut faults = Vec::new();
    let mut fail = |way: &str, why: String, sent: &[u8]| {
        let kind = format!("{endpoint:?} {way}: {}", why.split([':', '"']).next().unwrap_or_default());
        let (came, sent) = (String::from_utf8_lossy(body), String::from_utf8_lossy(sent));
        faults.push((kind, format!("{why}\ncame: {came}\nsent: {sent}")));
    };
    if found.check_unconverted(body).is_ok() {
        for preset in [Preset::OpenAi, Preset::Compatible] {
            let limit = has_a_limit(endpoint).then_some(OURS);
            let sent = outgoing(body, &found, &Changes { model: Some("p"), limit, identity: WHO, preset }).to_bytes();
            if let Err(why) = check(&sent, endpoint, found.stream, limit) {
                fail("as it is", why, &sent);
            }
            let tree: Value = serde_json::from_slice(&without_surrogates(&sent)).unwrap_or_default();
            if !tree.is_null() && tree["model"] != "p" {
                fail("as it is", format!("the model is {}", tree["model"]), &sent);
            }
        }
    }
    let (other, sent) = match endpoint {
        Chat => (Messages, chat_to_messages(body, &found, &claude, "u")),
        Messages => (Responses, messages_to_responses(body, &found, &sol, &WHO)),
        _ => return Some((false, faults)),
    };
    let Ok(sent) = sent else { return Some((false, faults)) };
    let sent = sent.body(OURS).to_bytes();
    // The provider is always asked for a stream then; whoever wants one piece gets it from us.
    if let Err(why) = check(&sent, other, true, Some(OURS)) {
        fail("converted", why, &sent);
    }
    Some((true, faults))
}

/// For fuzz/run.sh: the first byte says for which address the rest is.
#[allow(dead_code, reason = "used by the program in fuzz/, which looks at any bytes instead of changed requests")]
pub fn requests(data: &[u8]) {
    let Some((which, body)) = data.split_first() else { return };
    let endpoint = [Messages, Chat, Responses, CountTokens, Embeddings][usize::from(*which) % 5];
    let faults = faults_of(endpoint, &Bytes::copy_from_slice(body)).map(|(_, faults)| faults).unwrap_or_default();
    assert!(faults.is_empty(), "{}", faults[0].1);
}

#[test]
fn security_4_whatever_passes_the_scanner_means_the_same_to_the_provider() {
    let mut dice = Dice(number("FUZZ_SEED", 0x9e37_79b9_7f4a_7c15));
    let cases = number("FUZZ_CASES", 40_000);
    let (mut passed, mut converted) = (0_u64, 0_u64);
    // One example of each kind is enough.
    let mut faults = BTreeMap::new();
    for case in 0..cases {
        let (endpoint, seed) = SEEDS[dice.below(SEEDS.len())];
        let mut body = seed.as_bytes().to_vec();
        for _ in 0..=dice.below(3) {
            change(&mut body, &mut dice);
        }
        let Some((is_converted, found)) = faults_of(endpoint, &Bytes::from(body)) else { continue };
        passed += 1;
        converted += u64::from(is_converted);
        for (kind, story) in found {
            faults.entry(kind).or_insert_with(|| format!("case {case}: {story}"));
        }
    }
    assert!(faults.is_empty(), "{}", faults.iter().map(|(kind, one)| format!("{kind}\n{one}\n\n")).collect::<String>());
    assert!(passed * 20 > cases && converted * 250 > cases, "only {passed} of {cases} passed, {converted} converted");
}
