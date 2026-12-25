//! E12: what a customer's program sends is what the maker gets, but for the listed changes, and the answer comes back as
//! it was given.

use std::collections::BTreeSet;

use blance_e2e::Exchange;
use blance_testkit::OWNER_HEADERS;
use serde_json::{Value, json};

use crate::common::Shop;

/// What core may set in a body of OpenAI's kind. Everything else arrives as it was sent, in the same order.
const SET_BY_CORE: [&str; 8] = [
    "max_completion_tokens",
    "max_output_tokens",
    "store",
    "service_tier",
    "stream_options",
    "safety_identifier",
    "prompt_cache_key",
    "user",
];

/// What a maker gets to see of the headers of a request (20-relay.md 5.1).
const PASS: [&str; 15] = [
    "host",
    "content-type",
    "content-length",
    "accept",
    "accept-encoding",
    "user-agent",
    "x-api-key",
    "authorization",
    "anthropic-version",
    "anthropic-beta",
    "openai-beta",
    "session-id",
    "thread-id",
    "originator",
    "connection",
];
const PASS_FAMILIES: [&str; 3] = ["x-codex-", "x-openai-internal-codex-", "anthropic-"];
const NEVER: [&str; 4] = [
    "anthropic-user-profile-id",
    "anthropic-workspace-id",
    "anthropic-organization-id",
    "anthropic-dangerous-direct-browser-access",
];

/// What a customer gets to see of the headers of an answer.
const ANSWERED: [&str; 19] = [
    "content-type",
    "content-length",
    "transfer-encoding",
    "cache-control",
    "connection",
    "x-accel-buffering",
    "x-content-type-options",
    "strict-transport-security",
    "date",
    "vary",
    "request-id",
    "x-request-id",
    "server-timing",
    "access-control-allow-origin",
    "access-control-expose-headers",
    "x-blance-max-tokens",
    "x-blance-ignored",
    "x-should-retry",
    "retry-after",
];

/// Whether a header of the customer's has to reach the maker (20-relay.md 5.1).
fn goes_on(is_anthropic: bool, name: &str) -> bool {
    let is_family =
        PASS_FAMILIES.iter().any(|family| name.starts_with(family) && (*family == "anthropic-") == is_anthropic);
    let is_named = !is_anthropic && ["openai-beta", "session-id", "thread-id", "originator"].contains(&name);
    ["content-type", "accept"].contains(&name) || is_named || (is_family && !NEVER.contains(&name))
}

/// The table "Fields core sets on OpenAI-type requests" of 20-relay.md 5.8.
fn has_our_settings(sent: &Exchange, got: &Exchange) {
    let (asked, body) = (sent.json(), got.json());
    if got.bare_path() == "/v1/embeddings" {
        assert!(body["user"].is_string() && body["user"] != asked["user"], "{}", body["user"]);
        return;
    }
    assert_eq!((&body["store"], &body["service_tier"]), (&json!(false), &json!("default")));
    for name in ["safety_identifier", "prompt_cache_key"] {
        assert!(body[name].is_string() && body[name] != asked[name], "{name}: {}", body[name]);
    }
    let is_chat = got.bare_path() == "/v1/chat/completions";
    let limit = if is_chat { "max_completion_tokens" } else { "max_output_tokens" };
    assert!(
        body[limit].is_u64() && (asked[limit].is_null() || body[limit].as_u64() <= asked[limit].as_u64()),
        "{limit}"
    );
    let options = match (body["stream"] == true, is_chat) {
        (false, _) => Value::Null,
        (true, true) => json!({"include_usage": true, "include_obfuscation": false}),
        (true, false) => json!({"include_obfuscation": false}),
    };
    assert_eq!(body["stream_options"], options);
}

/// The body of a request of OpenAI's kind without what core may set, as text, so that order and numbers count.
fn rest(body: &Value) -> String {
    let mut body = body.clone();
    if let Some(fields) = body.as_object_mut() {
        for name in SET_BY_CORE {
            fields.shift_remove(name);
        }
    }
    body.to_string()
}

/// Whether `got` is `sent` with our own `metadata` right behind the first brace, or without any change.
fn is_spliced(sent: &[u8], got: &[u8]) -> bool {
    if sent == got {
        return true;
    }
    let (sent, got) = (String::from_utf8_lossy(sent), String::from_utf8_lossy(got));
    let has_own = serde_json::from_str::<Value>(&sent).is_ok_and(|body| body.get("metadata").is_some());
    let without = got.strip_prefix(r#"{"metadata":{"user_id":""#).and_then(|rest| rest.split_once(r#""},"#));
    !has_own
        && without.is_some_and(|(id, rest)| id.len() >= 16 && sent.strip_prefix('{').map(str::trim_start) == Some(rest))
}

fn is_same(sent: &Exchange, got: &Exchange) -> bool {
    let anthropic = got.bare_path().starts_with("/v1/messages");
    sent.bare_path() == got.bare_path()
        && if anthropic { is_spliced(&sent.body, &got.body) } else { rest(&sent.json()) == rest(&got.json()) }
}

impl Shop {
    /// Everything that reached a maker since the last [`blance_e2e::Tap::forget`] is a request of a customer, unchanged
    /// but for the listed changes, and what came back went on unchanged. Returns how many were compared; requests that
    /// were converted to another format do not count.
    pub fn is_honest(&self) -> usize {
        let mut sent: Vec<Exchange> = self.front.seen();
        for one in &sent {
            self.shows_only_our_headers(one);
        }
        let (mut compared, mut converted) = (0, Vec::new());
        for got in self.maker.seen().iter().filter(|one| !one.body.is_empty()) {
            self.shows_only_listed_headers(got);
            let Some(at) = sent.iter().position(|one| is_same(one, got)) else {
                converted.push(got.clone());
                continue;
            };
            let sent = sent.remove(at);
            compared += 1;
            let is_anthropic = got.bare_path().starts_with("/v1/messages");
            for name in sent.headers.keys().map(http::HeaderName::as_str).filter(|name| goes_on(is_anthropic, name)) {
                // A header that stands there twice arrives as one with both values.
                let joined = |one: &Exchange| {
                    let all = one.headers.get_all(name).iter().filter_map(|value| value.to_str().ok());
                    all.flat_map(|value| value.split(',').map(str::trim)).collect::<Vec<_>>().join(",")
                };
                // Core asks for the size of the thinking, to know what a broken answer has cost (10-money.md 3.3).
                let arrived = joined(got).replace(",thinking-token-count-2026-05-13", "");
                assert_eq!(arrived, joined(&sent).replace(",thinking-token-count-2026-05-13", ""), "{name}");
            }
            if !is_anthropic {
                has_our_settings(&sent, got);
            }
            if sent.is_whole && got.is_whole && got.status.is_some_and(|status| status.is_success()) {
                answered_alike(&sent, got);
            }
        }
        // What is left has come in another format, or was asked by nobody.
        for got in converted {
            let model = got.json()["model"].clone();
            let other = |one: &Exchange| one.bare_path() != got.bare_path() && one.json()["model"] == model;
            let at = sent.iter().position(other);
            let near = sent.iter().find(|one| one.bare_path() == got.bare_path()).map(|one| one.json());
            let at = at.unwrap_or_else(|| panic!("nobody sent this:\n{}\nbut\n{near:?}", got.json()));
            sent.remove(at);
        }
        compared
    }

    fn shows_only_listed_headers(&self, got: &Exchange) {
        for (name, value) in &got.headers {
            let name = name.as_str();
            let is_listed = PASS.contains(&name) || PASS_FAMILIES.iter().any(|family| name.starts_with(family));
            assert!(is_listed && !NEVER.contains(&name), "{name}: {value:?} must not reach a maker");
            let value = value.to_str().unwrap_or_default();
            assert!(!value.contains(self.key.secret.expose().as_str()), "{name} has the customer's key");
        }
        assert!(got.header("user-agent").unwrap().starts_with("blance-server/"));
    }

    fn shows_only_our_headers(&self, sent: &Exchange) {
        let allowed: BTreeSet<&str> = ANSWERED.into_iter().collect();
        for (name, value) in &sent.answer_headers {
            assert!(allowed.contains(name.as_str()), "{name}: {value:?} must not reach a customer");
            for (_, owner) in OWNER_HEADERS {
                assert_ne!(value.to_str().unwrap_or_default(), *owner);
            }
        }
    }
}

fn answered_alike(sent: &Exchange, got: &Exchange) {
    let ask = sent.json();
    // Without the wish for it the last counts are taken out again (20-relay.md 5.8).
    let wants_usage = ask["stream_options"]["include_usage"] == true;
    if sent.bare_path() == "/v1/chat/completions" && ask["stream"] == true && !wants_usage {
        let is_count = |event: &&str| event.contains("\"choices\":[]") && event.contains("\"total_tokens\"");
        let text = got.answer_text();
        let rest: String = text.split_inclusive("\n\n").filter(|event| !is_count(event)).collect();
        assert_eq!(sent.answer_text().replace(": ping\n\n", ""), rest, "only the counts are taken out");
        assert_ne!(rest, text, "the maker told us what it was");
        return;
    }
    // Our own sign of life may stand between two events when the machine is slow.
    let clean = |text: String| {
        text.replace("event: ping\ndata: {\"type\": \"ping\"}\n\n", "")
            .replace("event: ping\ndata: {\"type\":\"ping\"}\n\n", "")
            .replace(": ping\n\n", "")
    };
    assert_eq!(clean(sent.answer_text()), clean(got.answer_text()), "the answer was changed on its way");
}
