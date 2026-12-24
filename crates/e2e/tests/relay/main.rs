//! The model API of the finished server: what programs send arrives at the provider, what goes wrong there is told in our
//! words, and every request is charged by the rule (E12 to E20).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod converted;
mod door;
mod leaving;
mod nginx;
mod providers;
mod recorded;
mod refused;
mod stops;
mod trouble;
mod uploads;

use std::ops::Deref;

use blance_e2e::{Caller, Plan, Slot, Stack, chat, messages, responses, with};
use blance_money::Micros;
use blance_testkit::{MockModel, OWNER_HEADERS, TestProvider};
use serde_json::Value;

use blance_e2e::Told;

const RP: fn(i64) -> Micros = Micros::rupiah;

const MESSAGES: &str = "/v1/messages";
const COUNT: &str = "/v1/messages/count_tokens";
const CHAT: &str = "/v1/chat/completions";
const RESPONSES: &str = "/v1/responses";

/// The service with a model of each kind: `small-1` speaks Anthropic's format, `gpt-1` OpenAI's. Rina has Rp 1.000.000 and a
/// key for nearly all of it.
struct Shop {
    stack: Stack,
    caller: Caller,
}

impl Deref for Shop {
    type Target = Stack;

    fn deref(&self) -> &Stack {
        &self.stack
    }
}

impl Shop {
    async fn open() -> Self {
        Self::with(async |_, _| ()).await
    }

    /// Prepares more before the server starts, so that nobody has to wait until it reads the catalogue again. The second
    /// argument is the provider that speaks OpenAI's formats.
    async fn with(prepare: impl AsyncFnOnce(&Stack, TestProvider)) -> Self {
        let stack = Plan::default().prepare().await;
        let model = &stack.outside.model;
        let (url, key) = (model.url(), model.key().to_owned());
        let openai = stack.db.provider_with("Maker Two", |new| {
            (new.wire, new.preset, new.base_url, new.secret) = ("openai", "openai".to_owned(), url, key);
        });
        let openai = openai.await;
        stack.db.model("gpt-1", openai).await;
        prepare(&stack, openai).await;
        let rina = stack.customer_with_credit("rina", 1_000_000).await;
        let key = stack.db.key_with(&rina.buyer, |key| key.cap = RP(900_000)).await;
        stack.start_again(Slot::Blue).await;
        let caller = stack.caller(&key);
        Self { stack, caller }
    }

    fn maker(&self) -> &MockModel {
        &self.stack.outside.model
    }

    async fn ask(&self, path: &str, body: &Value) -> Told {
        self.caller.ask(path, body).await
    }

    /// The last request is settled: state, input, output, cost in rupiah.
    async fn sums(&self, told: &Told) -> (String, i64, i64, i64) {
        let row = self.row(told.id()).await;
        let (state, input, output, cost) = row.sums();
        (state.to_owned(), input, output, cost)
    }

    /// Everything was as the real providers want it, nothing runs or is held any more, and all sums are right.
    async fn is_clean(&self) {
        assert!(self.maker().refused().is_empty(), "{:?}", self.maker().refused());
        self.stack.is_clean().await;
    }
}

fn gpt(body: Value) -> Value {
    with(body, "model", "gpt-1")
}

/// The three formats, each to a provider of its own kind.
fn formats() -> [(&'static str, Value); 3] {
    [(MESSAGES, messages("halo")), (CHAT, gpt(chat("halo"))), (RESPONSES, gpt(responses("halo")))]
}

/// Words that only the owner may read.
const OWNER_WORDS: &[&str] = &[
    "Owner",
    "owner",
    "org-",
    "org_",
    "proj_",
    "wrkspc_",
    "Maker",
    "billing",
    "Anthropic",
    "OpenAI",
    "127.0.0.1",
    "req_mock",
];

/// Nothing about the owner and nothing that Cloudflare would replace by a page of its own.
#[track_caller]
fn tells_nothing_about_the_owner(told: &Told) {
    for word in OWNER_WORDS {
        assert!(!told.text.contains(word), "{word} in {}", told.text);
    }
    for (name, value) in OWNER_HEADERS {
        assert!(!told.headers.contains_key(*name), "{name}");
        assert!(!told.headers.values().any(|v| v.to_str().is_ok_and(|v| v == *value)), "{name}");
    }
    assert!(![502, 504].contains(&told.status) && !(520..=527).contains(&told.status), "{}", told.status);
}
