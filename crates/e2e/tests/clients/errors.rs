//! Every documented error as the four SDKs show it: status, code, sentence and request id, and how often they ask.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::time::Duration;

use blance_common::Ms;
use blance_money::Usage;
use blance_shapes::codes::{ALL, Code, Door};
use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{Answer, ApiError, Gate, TestKey, eventually, plain_client};
use futures_util::future::join_all;
use serde_json::{Value, json};

use crate::common::{CLAUDE, Client, GPT, HAIKU, PATIENCE, Sdk, Shop, hi};

/// Troubles of the line, of the maker and of our own. They have a test of their own.
const TROUBLES: [Code; 4] = [Code::RequestTimeout, Code::Busy, Code::ProviderTimeout, Code::Internal];

struct Case {
    code: Code,
    /// Goes into the question of each SDK: `key`, `params`, `headers`.
    ask: Value,
    /// Only the status counts: the SDK of the other family reads the shape of this address.
    is_foreign: bool,
}

struct Bench {
    shop: Shop,
    clients: Vec<Client>,
    seen: BTreeSet<Code>,
}

impl Bench {
    async fn new() -> Self {
        let shop = Shop::open().await;
        let clients = Sdk::ALL.map(|sdk| sdk.start(&shop.front.url(), shop.key.secret.expose())).into();
        Self { shop, clients, seen: BTreeSet::new() }
    }

    async fn sql(&self, sql: String) {
        self.shop.stack.db.sql(sql).await;
    }

    /// All four ask at the same time. `times`: how many requests each of them sends.
    async fn check(&mut self, code: Code, times: RangeInclusive<usize>, ask: Value) {
        self.check_case(Case { code, ask, is_foreign: false }, times, "").await;
    }

    async fn check_case(&mut self, case: Case, times: RangeInclusive<usize>, get: &str) {
        let info = case.code.info();
        self.shop.front.forget();
        let answers = self.clients.iter().map(async |client| {
            if get.is_empty() {
                return client.question(case.ask.clone()).await;
            }
            // The base address of the OpenAI SDKs ends in `/v1`.
            let path = if client.sdk.is_anthropic() { get } else { get.strip_prefix("/v1").unwrap_or(get) };
            client.ask("get", json!({"path": path})).await
        });
        let answers = join_all(answers).await;
        for (client, got) in self.clients.iter().zip(answers) {
            let who = format!("{:?} on {}: {got}", client.sdk, info.code);
            assert_eq!(got["ok"], false, "{who}");
            assert_eq!(got["status"], case.code.http(client.sdk.is_anthropic() && !case.is_foreign), "{who}");
            if !(case.is_foreign && client.sdk.is_anthropic()) {
                assert_eq!(got["code"], info.code, "{who}");
                let kind = if client.sdk.is_anthropic() { info.anthropic } else { info.openai };
                assert_eq!(got["type"], kind, "{who}");
            }
            assert!(got["request_id"].as_str().is_some_and(|id| id.starts_with("req_")), "{who}");
            assert!(!got["message"].as_str().unwrap().is_empty(), "{who}");
            println!("{:<30} {:?}: {} {}", info.code, client.sdk, got["status"], got["class"]);
        }
        let asked = self.shop.front.seen().len();
        let all = times.start() * 4..=times.end() * 4;
        assert!(all.contains(&asked), "{}: {asked} requests from four SDKs, {times:?} each", info.code);
        self.seen.insert(case.code);
    }

    /// A new setting is read by the server a moment later.
    async fn knows(&self, code: Code, ask: &Value) {
        eventually(PATIENCE, async || self.clients[1].question(ask.clone()).await["code"] == code.as_str()).await;
    }

    /// A key of its own that something is wrong with.
    async fn key(&self, change: impl FnOnce(&mut blance_store::ledger::AddKey)) -> TestKey {
        self.shop.stack.db.key_with(&self.shop.buyer.buyer, change).await
    }

    async fn switch(&self, target: Target) {
        let new = NewSwitch { target, reason: "test".to_owned(), public_text: None, stop_running: false, until: None };
        self.shop.stack.db.write(move |tx| switches::set(tx, &new, "operator:test")).await;
    }

    async fn lift(&self, target: Target) {
        self.shop.stack.db.write(move |tx| switches::lift(tx, &target).map(|_| ())).await;
    }
}

fn with(key: &TestKey) -> Value {
    json!({"key": key.secret.expose()})
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_8_every_documented_error_reaches_the_four_sdks_with_its_code_and_is_not_repeated_in_vain() {
    let mut bench = Bench::new().await;
    let past = Ms::new(bench.shop.stack.now().get() - 60_000);

    // About the key and the account.
    bench.check(Code::InvalidApiKey, 1..=1, json!({"key": format!("sk-blc-{}", "x".repeat(38))})).await;
    let key = bench.key(|key| key.expires_at = Some(past)).await;
    bench.check(Code::KeyExpired, 1..=1, with(&key)).await;
    for (state, code) in [("paused", Code::KeyPaused), ("blocked", Code::KeyBlocked)] {
        let key = bench.key(|_| ()).await;
        bench.sql(format!("UPDATE api_keys SET state = '{state}' WHERE id = {}", key.row.0)).await;
        bench.check(code, 1..=1, with(&key)).await;
    }
    let key = bench.shop.customer("frozen", 10_000, 9_000).await;
    bench.sql(format!("UPDATE users SET state = 'frozen' WHERE id = {}", key.user.0)).await;
    bench.check(Code::AccountOnHold, 1..=1, with(&key)).await;
    let key = bench.key(|key| key.cap = blance_money::Micros::rupiah(500)).await;
    bench.check(Code::KeyCap, 1..=1, with(&key)).await;
    let key = bench.shop.customer("poor", 500, 9_000).await;
    bench.check(Code::BalanceExhausted, 1..=1, with(&key)).await;
    let key = bench.key(|key| key.models = Some(vec![HAIKU.to_owned()])).await;
    bench.check(Code::ModelNotAllowed, 1..=1, with(&key)).await;
    let key = bench.key(|key| key.addresses = Some(vec!["198.51.100.0/24".to_owned()])).await;
    bench.check(Code::IpNotAllowed, 1..=1, with(&key)).await;
    bench.check(Code::CountryNotSupported, 1..=1, json!({"headers": {"x-test-country": "T1"}})).await;

    // About the request.
    bench.check(Code::ModelNotFound, 1..=1, json!({"params": {"model": "claude-nothing-9"}})).await;
    let part = json!([{"role": "user", "content": [{"type": "file", "source": {"type": "file"}, "file": {"file_id": "file_1"}}]}]);
    bench.check(Code::FeatureNotOffered, 1..=1, json!({"params": {"messages": part}})).await;
    bench.check(Code::InvalidRequest, 1..=1, json!({"params": {"stream": "no"}})).await;
    let large = json!([{"role": "user", "content": "x".repeat(33 << 20)}]);
    bench.check(Code::RequestTooLarge, 1..=1, json!({"params": {"messages": large}})).await;
    bench.check(Code::EncodingNotSupported, 1..=1, json!({"headers": {"content-encoding": "br"}})).await;
    let foreign = |code| Case { code, ask: json!({}), is_foreign: true };
    bench.check_case(foreign(Code::EndpointNotOffered), 1..=1, "/v1/files").await;
    bench.check_case(foreign(Code::MethodNotAllowed), 1..=1, "/v1/chat/completions").await;
    for client in &bench.clients {
        let ask = json!({"path": "/nothing", "base": bench.shop.front.url()});
        assert_eq!(client.ask("get", ask).await["status"], 404);
    }
    bench.seen.insert(Code::NotFound);
    assert_eq!(bench.shop.paid().len(), 0, "none of these reached a maker");

    // Stops that an operator has set.
    let model = async |slug: &str| {
        let sql = format!("SELECT id FROM models WHERE slug = '{slug}'");
        Target::Model(blance_common::ModelId(bench.shop.stack.db.one::<i64>(sql).await))
    };
    let models = [model(CLAUDE).await, model(GPT).await];
    for target in models {
        bench.switch(target).await;
    }
    bench.check(Code::ModelPaused, 1..=1, json!({})).await;
    for target in models {
        bench.lift(target).await;
    }
    bench.switch(Target::All).await;
    bench.check(Code::ServicePaused, 1..=1, json!({})).await;
    bench.lift(Target::All).await;

    // About the maker of the model.
    bench.shop.model().always(Answer::error(ApiError::content_refused()));
    bench.check(Code::ProviderRefused, 1..=1, json!({})).await;
    bench.shop.model().always(Answer::error(ApiError::overloaded()));
    bench.check(Code::ProviderBusy, 3..=3, json!({})).await;
    // Only a stream tells the size of the input before anything is written.
    let more = Usage { input: 900_000, output: 1, ..Usage::default() };
    bench.shop.model().always(Answer::text("x").usage(more).usage_at_start(more));
    for client in &bench.clients {
        let key = bench.shop.customer(&format!("{:?}", client.sdk).to_lowercase(), 60_000, 9_000).await;
        let what = if client.sdk.is_anthropic() { "stream" } else { "chat_stream" };
        bench.shop.front.forget();
        let got = client.ask(what, json!({"params": hi(CLAUDE), "key": key.secret.expose()})).await;
        let told = (got["status"].as_u64(), got["code"].as_str(), bench.shop.front.seen().len());
        assert_eq!(told, (Some(402), Some("input_larger_than_reserved"), 1), "{got}");
    }
    bench.seen.insert(Code::InputLarger);
    bench.shop.model().reset();

    // What the maker says about the request itself comes in the maker's own words, once.
    bench.shop.model().always(Answer::error(ApiError::prompt_too_long()));
    for client in &bench.clients {
        bench.shop.front.forget();
        let got = client.question(json!({})).await;
        assert_eq!((got["status"].as_u64(), bench.shop.front.seen().len()), (Some(400), 1), "{got}");
        assert!(got["message"].as_str().unwrap().contains("prompt is too long"), "{got}");
        assert!(got["request_id"].as_str().is_some_and(|id| id.starts_with("req_") && !id.contains("mock")), "{got}");
    }
    bench.shop.model().reset();

    // Limits. The SDKs would wait for up to a minute, so they are told not to.
    let once = |key: &TestKey| json!({"key": key.secret.expose(), "client": {"max_retries": 0}});
    let key = bench.shop.customer("busy", 90_000, 4_000).await;
    let gate = Gate::new();
    bench.shop.model().next(Answer::text("satu").status_at(&gate));
    let other = Sdk::AnthropicPython.start(&bench.shop.front.url(), key.secret.expose());
    other.good("models", json!({})).await;
    let running = tokio::spawn(async move { other.question(json!({"params": {"max_tokens": 2_500}})).await });
    gate.reached().await;
    bench.check(Code::CreditReserved, 1..=1, once(&key)).await;
    for name in ["limits.running", "limits.new_running"] {
        bench.shop.stack.set(name, json!(1)).await;
    }
    bench.knows(Code::TooManyRunning, &once(&key)).await;
    bench.check(Code::TooManyRunning, 1..=1, once(&key)).await;
    gate.open();
    assert_eq!(running.await.unwrap()["ok"], true);
    for name in ["limits.per_minute", "limits.new_per_minute"] {
        bench.shop.stack.set(name, json!(1)).await;
    }
    bench.knows(Code::RateLimited, &once(&key)).await;
    bench.check(Code::RateLimited, 1..=1, once(&key)).await;

    // The maker is gone, or does not take our key any more: the last things here, because core remembers both.
    for name in ["limits.running", "limits.new_running", "limits.per_minute", "limits.new_per_minute"] {
        bench.shop.stack.set(name, json!(10_000)).await;
    }
    bench.shop.model().always(Answer::lost());
    bench.check(Code::ProviderUnreachable, 3..=3, json!({})).await;
    let mut bench2 = Bench::new().await;
    // Core tries our key at most once in ten seconds, and only then it knows that asking again is in vain.
    bench2.shop.model().set_keys(&["another"]);
    bench2.check(Code::ModelUnavailable, 1..=3, json!({})).await;
    bench.seen.extend(bench2.seen);

    let missing: Vec<&str> = ALL
        .iter()
        .filter(|code| matches!(code.info().door, Door::Models | Door::Both))
        .filter(|code| !bench.seen.contains(code) && !TROUBLES.contains(code))
        .map(|code| code.as_str())
        .collect();
    assert!(missing.is_empty(), "no SDK was shown these: {missing:?}");
}

/// What a customer can do nothing about: each SDK asks twice more, and then says what it was.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_8_troubles_that_pass_are_tried_three_times_by_the_four_sdks_and_then_named() {
    let mut bench = Bench::new().await;
    bench.shop.model().always(Answer::error(ApiError::timed_out()));
    bench.check(Code::ProviderTimeout, 3..=3, json!({})).await;
    assert_eq!(bench.shop.paid().len(), 12, "core does not ask a second time: the maker may be working on it");
    bench.shop.model().reset();

    // Many large bodies at once: 60 of 64 MB are taken by requests that the maker lets wait.
    bench.shop.stack.set("limits.body_budget_mb", json!(64)).await;
    let gate = Gate::new();
    bench.shop.model().always(Answer::text("satu").status_at(&gate));
    let of = |megabytes: usize| json!([{"role": "user", "content": "x".repeat(megabytes << 20)}]);
    let holders: Vec<_> = (0..3)
        .map(|_| {
            let mut body = hi(CLAUDE);
            body["messages"] = of(20);
            let url = format!("{}/v1/messages", bench.shop.front.url());
            let ask = plain_client().post(url).header("authorization", bench.shop.key.bearer());
            tokio::spawn(ask.body(body.to_string()).send())
        })
        .collect();
    eventually(PATIENCE, async || gate.arrived() == 3).await;
    bench.check(Code::Busy, 3..=3, json!({"params": {"messages": of(8)}})).await;
    gate.open();
    for holder in holders {
        assert_eq!(holder.await.unwrap().unwrap().status(), 200);
    }
    bench.shop.model().reset();
    let paid = bench.shop.paid().len();

    // A line that dies while the body is on its way. The clock of the server runs on until the time for it is over.
    bench.shop.front.stick(true);
    let is_over = Cell::new(false);
    let clock = async {
        while !is_over.get() {
            bench.shop.stack.advance(Duration::from_secs(20)).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let asking = async {
        let answers = bench.clients.iter().map(async |client| client.question(json!({})).await);
        let answers = join_all(answers).await;
        is_over.set(true);
        answers
    };
    bench.shop.front.forget();
    let both = tokio::time::timeout(PATIENCE, async { tokio::join!(asking, clock).0 });
    for got in both.await.expect("the server gives up a body that does not come") {
        let told = (got["status"].as_u64(), got["code"].as_str());
        assert_eq!(told, (Some(408), Some("request_timeout")), "{got}");
    }
    assert_eq!(bench.shop.front.seen().len(), 12, "x-should-retry says true");
    bench.seen.insert(Code::RequestTimeout);
    bench.shop.front.stick(false);
    assert_eq!(bench.shop.paid().len(), paid, "no maker saw any of these");
    bench.shop.is_clean().await;

    // A fault of our own: the table with the requests is gone. Nobody hears more than that.
    bench.sql("ALTER TABLE requests RENAME TO gone".to_owned()).await;
    bench.check(Code::Internal, 3..=3, json!({})).await;
    assert_eq!(bench.shop.paid().len(), paid, "without a reservation nothing leaves");
    assert_eq!(bench.seen, TROUBLES.into());
}
