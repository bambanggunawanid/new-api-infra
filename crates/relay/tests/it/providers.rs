//! Several providers, several keys, warm connections: who is asked, and what happens when somebody does not answer (E20).

use std::collections::BTreeMap;
use std::time::Duration;

use blance_common::UserId;
use blance_relay::{Closed, Config, Relay};
use blance_testkit::{Answer, ApiError, Gate, MockModel, Port, TestCa, TestDb, eventually, free_port};
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};

use crate::world::{RP, Shop, Told, chat, message, streamed};

const PATH: &str = "/v1/messages";

fn halo() -> Value {
    message("m-1", "halo")
}

/// Asks once and returns the status and the provider that served.
async fn served_by(shop: &Shop) -> (u16, i64) {
    let told = shop.ask(PATH, &halo()).await;
    if told.status == 200 { (200, shop.world.row(told.id).await.provider) } else { (told.status, 0) }
}

/// Opens a port and leads everybody who comes to another address.
async fn lead(port: &Port, to: std::net::SocketAddr) {
    let door = TcpListener::bind(port.addr()).await.unwrap();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = door.accept().await {
            tokio::spawn(async move {
                let mut to = TcpStream::connect(to).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
            });
        }
    });
}

#[tokio::test]
async fn e20_a_provider_that_is_not_there_costs_one_attempt_on_the_next() {
    let shop = Shop::open().await;
    let (second, other) = shop.second_maker(2).await;
    // Nobody listens there.
    let port = free_port();
    let (id, url, secret) = (shop.provider.id, format!("http://{}", port.addr()), shop.maker.key().to_owned());
    shop.world
        .db
        .write(move |tx| {
            let place = blance_store::places::provider_key(1, &url)?;
            let sealed = tx.seal(blance_vault::Purpose::Provider, &place, secret.as_bytes())?;
            tx.execute("UPDATE provider_keys SET secret_enc = ?1 WHERE id = 1", [sealed])?;
            tx.execute("UPDATE providers SET base_url = ?1 WHERE id = ?2", (url, id))?;
            Ok(())
        })
        .await;
    let calls = shop.maker.seen().len();
    let told = shop.ask(PATH, &halo()).await;
    assert_eq!((told.status, told.broken), (200, false), "the customer notices nothing");
    let row = shop.world.row(told.id).await;
    assert_eq!((row.provider, row.sums()), (other.id.0, ("ok", 25, 5, 30)));
    assert_eq!((second.paid_calls(), shop.maker.seen().len()), (1, calls));
    // After five failures in a row nobody tries it any more for 10 s.
    for _ in 0..8 {
        assert_eq!(served_by(&shop).await, (200, other.id.0));
    }
    let closed = || shop.world.relay.health().providers.iter().find(|p| p.id == shop.provider.id).unwrap().closed;
    assert!(matches!(closed(), Some(Closed::Unreachable(_))), "{:?}", closed());
    lead(&port, shop.maker.addr()).await;
    eventually(Duration::from_secs(10), async || {
        shop.world.db.later(Duration::from_secs(11));
        served_by(&shop).await.1 == shop.provider.id.0
    })
    .await;
    let calls = second.paid_calls();
    assert_eq!(served_by(&shop).await, (200, id.0), "and the lowest number is first again");
    assert_eq!(second.paid_calls(), calls);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e20_without_another_provider_the_answer_says_when_to_come_back() {
    let shop = Shop::open().await;
    shop.maker.cut_connections();
    shop.maker.refuse_connections(true);
    let mut last = String::new();
    for _ in 0..6 {
        let told = shop.ask(PATH, &halo()).await;
        assert_eq!(told.status, 503);
        last = told.code();
        if last == "model_unavailable" {
            let wait: u64 = told.header("retry-after").unwrap().parse().unwrap();
            assert!((1..=10).contains(&wait) && told.header("x-should-retry") != Some("false"));
            break;
        }
        assert_eq!(last, "provider_unreachable");
    }
    assert_eq!(last, "model_unavailable", "the breaker is open");
    assert_eq!(shop.world.db.one::<i64>("SELECT coalesce(sum(cost), 0) FROM requests").await, 0);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_5_a_second_attempt_only_when_the_provider_did_not_take_the_request() {
    let shop = Shop::open().await;
    let (second, _) = shop.second_maker(2).await;
    let unavailable = ApiError::new(503, "api_error", "try later");
    for (error, calls) in [
        (ApiError::overloaded(), 1),
        (unavailable.clone(), 1),
        // These may have been worked on, or say something about the request, or ask us not to.
        (ApiError::rate_limited(5), 0),
        (ApiError::internal(), 0),
        (ApiError::invalid("no"), 0),
        (unavailable.should_retry(false), 0),
    ] {
        second.forget();
        shop.maker.next(Answer::error(error.clone()));
        let told = shop.ask(PATH, &halo()).await;
        assert_eq!((second.paid_calls(), told.status == 200), (calls, calls == 1), "{}: {}", error.message, told.text);
    }
    // One more attempt, not two.
    for maker in [&shop.maker, &second] {
        maker.next(Answer::error(ApiError::overloaded()));
    }
    let asked = || [&shop.maker, &second].map(|maker| maker.seen().len()).iter().sum::<usize>();
    let before = asked();
    let told = shop.ask(PATH, &halo()).await;
    assert_eq!((told.status, told.code().as_str()), (529, "provider_busy"));
    assert_eq!(asked(), before + 2);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e20_a_customer_stays_with_one_provider_and_all_together_spread() {
    let shop = Shop::open().await;
    let _second = shop.second_maker(1).await;
    let mut places: BTreeMap<i64, Vec<UserId>> = BTreeMap::new();
    for n in 0..12 {
        let buyer = shop.world.db.customer_with(&format!("c{n}"), |new| new.credit = RP(100_000)).await;
        let key = shop.world.db.key(&buyer).await;
        let mut seen = Vec::new();
        for _ in 0..3 {
            let told = Told::read(shop.world.post(PATH, &key, &halo()).send().await.unwrap()).await;
            seen.push(shop.world.row(told.id).await.provider);
        }
        seen.dedup();
        assert_eq!(seen.len(), 1, "its prompt cache is at one provider");
        places.entry(seen[0]).or_default().push(buyer.user);
    }
    assert_eq!(places.len(), 2, "{places:?}");
}

#[tokio::test]
async fn relay_5_5_a_conversation_with_sealed_thinking_never_moves() {
    let shop = Shop::open().await;
    let (second, _) = shop.second_maker(2).await;
    let mut body = halo();
    body["messages"] = json!([
        {"role": "user", "content": "halo"},
        {"role": "assistant", "content": [{"type": "thinking", "thinking": "", "signature": "EqQBabc"}, {"type": "text", "text": "x"}]},
        {"role": "user", "content": "lagi"},
    ]);
    let busy = |told: &Told| {
        let wait: u64 = told.header("retry-after").unwrap().parse().unwrap();
        assert_eq!((told.status, told.code().as_str()), (529, "provider_busy"), "{}", told.text);
        assert!((1..=60).contains(&wait));
    };
    assert_eq!(shop.ask(PATH, &body).await.status, 200);
    // The first provider is overloaded: the same one is asked again, not the other.
    shop.maker.next(Answer::error(ApiError::overloaded()));
    let calls = shop.maker.seen().len();
    assert_eq!(shop.ask(PATH, &body).await.status, 200);
    assert_eq!((shop.maker.seen().len(), second.seen().len()), (calls + 2, 0));
    // Its keys do not work, or an operator has switched it off for a while: the conversation waits.
    shop.world.db.sql(format!("UPDATE providers SET state = 'tripped' WHERE id = {}", shop.provider.id.0)).await;
    busy(&shop.ask(PATH, &body).await);
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200, "a new conversation goes to the other one");
    assert_eq!(second.paid_calls(), 1);
    shop.world.db.sql("UPDATE providers SET state = 'on'").await;
    let provider = shop.provider.id;
    shop.world
        .db
        .write(move |tx| {
            let switch = blance_store::switches::NewSwitch {
                target: blance_store::switches::Target::Provider(provider),
                reason: "test".to_owned(),
                public_text: None,
                stop_running: false,
                until: None,
            };
            blance_store::switches::set(tx, &switch, "operator:test")
        })
        .await;
    busy(&shop.ask(PATH, &body).await);
    assert_eq!(second.paid_calls(), 1);
}

#[tokio::test]
async fn e20_a_dead_key_makes_room_for_the_next_and_without_one_the_provider_is_off() {
    let shop = Shop::open().await;
    shop.maker.set_keys(&["second-key-0002"]);
    let (provider, url) = (shop.provider.id, shop.maker.url());
    shop.world
        .db
        .write(move |tx| {
            let place = blance_store::places::provider_key(77, &url)?;
            let sealed = tx.seal(blance_vault::Purpose::Provider, &place, b"second-key-0002")?;
            let sql = "INSERT INTO provider_keys (id, provider_id, secret_enc, shown_last4, created_at)
                       VALUES (77, ?1, ?2, '0002', ?3)";
            tx.execute(sql, (provider, sealed, tx.now()))?;
            Ok(())
        })
        .await;
    // Many at once: the key is tried once, and every request goes on with the other one.
    let body = halo();
    let answers = join_all((0..5).map(|_| shop.ask(PATH, &body))).await;
    assert!(answers.iter().all(|told| told.status == 200), "{answers:?}");
    let probes = || shop.maker.seen().iter().filter(|call| call.path == "/v1/models").count();
    assert_eq!(probes(), 1);
    let state = |id: i64| format!("SELECT state FROM provider_keys WHERE id = {id}");
    assert_eq!(shop.world.db.one::<String>(state(shop.provider.key)).await, "failed");
    shop.world.told_operators(&format!("key:{}:", shop.provider.key), 1).await;

    // The last key dies as well.
    shop.maker.set_keys(&["third-key-0003"]);
    let told = shop.ask(PATH, &halo()).await;
    assert_eq!((told.status, told.code().as_str()), (503, "model_unavailable"));
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM providers").await, "tripped");
    let calls = shop.maker.seen().len();
    assert_eq!(shop.ask(PATH, &halo()).await.status, 503);
    assert_eq!(shop.maker.seen().len(), calls, "nobody asks a provider that is off");
    // Every minute the keys are tried again.
    shop.world.db.later(Duration::from_secs(61));
    shop.world.job("provider_keys").await.unwrap();
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM providers").await, "tripped");
    shop.maker.set_keys(&["second-key-0002"]);
    shop.world.db.later(Duration::from_secs(61));
    eventually(Duration::from_secs(5), async || {
        shop.world.job("provider_keys").await.unwrap();
        shop.world.db.one::<String>("SELECT state FROM providers").await == "on"
    })
    .await;
    shop.world.told_operators(&format!("back:{}:", provider.0), 1).await;
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn security_1_a_refused_content_is_the_customers_matter() {
    let shop = Shop::open().await;
    for error in [ApiError::content_refused(), ApiError::other_organization()] {
        shop.world.db.later(Duration::from_secs(11));
        shop.maker.next(Answer::error(error.clone()));
        let told = shop.ask(PATH, &halo()).await;
        assert_eq!((told.status, told.code().as_str()), (403, "provider_refused"), "{}: {}", error.message, told.text);
        assert_eq!(told.header("x-should-retry"), Some("false"));
        assert_eq!(shop.world.row(told.id).await.sums(), ("failed", 0, 0, 0));
    }
    eventually(Duration::from_secs(5), async || {
        shop.world.db.one::<String>("SELECT risk_flags FROM users").await == r#"["provider_refused"]"#
    })
    .await;
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM providers").await, "on");
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
}

#[tokio::test]
async fn security_1_a_model_the_provider_does_not_know_is_our_mistake() {
    let shop = Shop::open().await;
    let (second, _) = shop.second_maker(2).await;
    for error in [ApiError::model_not_found("m-1"), ApiError::model_forbidden("m-1")] {
        shop.maker.next(Answer::error(error));
        let calls = second.paid_calls();
        assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
        assert_eq!(second.paid_calls(), calls + 1);
        // For ten minutes this route is left out.
        let first = shop.maker.paid_calls();
        assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
        assert_eq!(shop.maker.paid_calls(), first);
        shop.world.db.later(Duration::from_secs(601));
        eventually(Duration::from_secs(5), async || {
            shop.ask(PATH, &halo()).await;
            shop.maker.paid_calls() > first
        })
        .await;
    }
    shop.world.told_operators("route:", 1).await;
    assert_eq!(shop.world.db.one::<String>("SELECT risk_flags FROM users").await, "[]", "nobody is marked for it");
}

/// A shop whose provider speaks TLS.
async fn secure(maker: MockModel) -> Shop {
    let shop = Shop::with(maker, "openai", "openai").await;
    assert!(shop.maker.url().starts_with("https://"));
    shop
}

#[tokio::test]
async fn relay_5_9_two_warm_connections_carry_all_requests() {
    let shop = secure(MockModel::builder().tls().start().await).await;
    shop.maker.wait_for_connections(2).await;
    assert_eq!(shop.maker.seen().len(), 0, "they are there before the first customer");
    // Until the provider has said how many streams it allows, a crowd may open one more.
    assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200);
    for round in 0..4 {
        let body = if round % 2 == 0 { chat("m-1", "halo") } else { streamed(chat("m-1", "halo")) };
        let answers = join_all((0..15).map(|_| shop.ask("/v1/chat/completions", &body))).await;
        assert!(answers.iter().all(|told| told.status == 200 && !told.broken));
    }
    assert_eq!(shop.maker.connections_opened(), 2);
    assert_eq!(format!("{:?}", shop.maker.last().version), "HTTP/2.0");
    let health = shop.world.relay.health().providers.remove(0);
    assert_eq!((health.connections, health.is_http1, health.dials), (2, false, 2));
    // When the provider closes them, new ones are opened before anybody needs them.
    shop.maker.close_idle();
    eventually(Duration::from_secs(5), async || {
        shop.maker.connections_opened() >= 4 && shop.maker.connections_open() == 2
    })
    .await;
    assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_9_a_full_connection_is_joined_by_another_and_nobody_waits() {
    let shop = secure(MockModel::builder().tls().most_streams(3).start().await).await;
    shop.maker.wait_for_connections(2).await;
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    let body = chat("m-1", "halo");
    let running: Vec<_> = (0..20).map(|_| tokio::spawn(shop.post("/v1/chat/completions", &body).send())).collect();
    eventually(Duration::from_secs(10), async || gate.arrived() == 20).await;
    assert!(shop.maker.connections_open() >= 7, "three on each");
    gate.open();
    for request in running {
        assert_eq!(request.await.unwrap().unwrap().status(), 200);
    }
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_9_without_http2_a_pool_of_simple_connections_does_the_work() {
    let shop = secure(MockModel::builder().tls_http1().start().await).await;
    let body = chat("m-1", "halo");
    for _ in 0..3 {
        let answers = join_all((0..6).map(|_| shop.ask("/v1/chat/completions", &body))).await;
        assert!(answers.iter().all(|told| told.status == 200));
    }
    assert_eq!(format!("{:?}", shop.maker.last().version), "HTTP/1.1");
    assert!(shop.maker.connections_opened() <= 10, "they are used again: {}", shop.maker.connections_opened());
    assert!(shop.world.relay.health().providers[0].is_http1);
    // A connection that was closed while it slept is not a failure of the request.
    for _ in 0..5 {
        shop.maker.close_idle();
        assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200);
    }
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_9_a_lost_connection_ends_its_streams_and_only_those() {
    let shop = secure(MockModel::builder().tls().start().await).await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua tiga").gate_after(3, &gate));
    let answer = shop.post("/v1/chat/completions", &streamed(chat("m-1", "halo"))).send().await.unwrap();
    gate.reached().await;
    shop.maker.cut_connections();
    let told = Told::read(answer).await;
    assert!(!told.broken && told.text.contains("The model's maker broke the answer off."), "{}", told.text);
    assert_eq!(shop.world.row(told.id).await.state, "cut");
    assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200, "a new connection is there");
}

#[tokio::test]
async fn security_1_an_address_inside_our_network_is_never_called() {
    let maker = MockModel::builder().tls().start().await;
    let shop = Shop::with(maker, "openai", "openai").await;
    // The same database, but a server as it runs for customers.
    let db: TestDb = shop.world.db.second();
    let config = Config::default().with_roots(TestCa::shared().roots());
    let relay = Relay::new(config, db.store.clone()).unwrap();
    relay.start().await.unwrap();
    shop.maker.wait_for_connections(2).await;
    let opened = shop.maker.connections_opened();
    let door = crate::world::door(&relay, blance_relay::listen::Limits::default()).await;
    let url = format!("http://{}/v1/chat/completions", door.addr());
    let request = shop.world.http.post(url).bearer_auth(shop.key.secret.expose()).json(&chat("m-1", "halo"));
    let told = Told::read(request.send().await.unwrap()).await;
    assert_eq!(told.status, 503, "{}", told.text);
    assert!(!told.text.contains("127.0.0.1") && !told.text.contains("private"));
    assert_eq!(shop.maker.connections_opened(), opened);
    let (_, why) = relay.health().providers[0].last_error.clone().unwrap();
    assert!(why.contains("private network"), "the operator reads why: {why}");
    // And a plain address is refused as such.
    db.sql("UPDATE providers SET base_url = 'http://api.example.com'").await;
    let error = relay.probe(shop.provider.id, "m-1").await.unwrap_err().to_string();
    assert!(error.contains("https"), "{error}");
}
