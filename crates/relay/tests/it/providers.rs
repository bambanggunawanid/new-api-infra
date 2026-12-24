//! Several providers, several keys, warm connections: who is asked, and what happens when somebody does not answer (E20).

use std::collections::BTreeMap;
use std::time::Duration;

use blance_common::UserId;
use blance_relay::{Closed, Config, Relay};
use blance_testkit::{Answer, ApiError, Endpoint, MockModel, Port, TestCa, TestDb, eventually, free_port};
use futures_util::future::join_all;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};

use crate::world::{PATIENCE, RP, Shop, Told, chat, message};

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
    shop.provider_moves_to(format!("http://{}", port.addr())).await;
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
    eventually(PATIENCE, async || {
        shop.world.db.later(Duration::from_secs(11));
        served_by(&shop).await.1 == shop.provider.id.0
    })
    .await;
    let calls = second.paid_calls();
    assert_eq!(served_by(&shop).await, (200, shop.provider.id.0), "and the lowest number is first again");
    assert_eq!(second.paid_calls(), calls);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e20_without_another_provider_the_answer_says_when_to_come_back() {
    // With TLS every connection fails before a request can leave: that is what the breaker counts.
    let shop = Shop::with(MockModel::builder().tls().start().await, "anthropic", "custom").await;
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

// PAR-300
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

// PAR-154, PAR-300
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
    // The owner's account there cannot pay for a while, its keys do not work, or an operator has switched it off: the
    // conversation waits.
    shop.maker.next(Answer::error(ApiError::balance_too_low()));
    assert_eq!(shop.ask(PATH, &body).await.status, 503);
    busy(&shop.ask(PATH, &body).await);
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200, "a new conversation goes to the other one");
    shop.world.db.sql(format!("UPDATE providers SET state = 'tripped' WHERE id = {}", shop.provider.id.0)).await;
    busy(&shop.ask(PATH, &body).await);
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
    assert_eq!(second.paid_calls(), 2);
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
    assert_eq!(second.paid_calls(), 2);
}

#[tokio::test]
async fn par_153_a_provider_whose_last_key_died_hands_the_request_to_the_next_one() {
    let shop = Shop::open().await;
    let (_second, other) = shop.second_maker(2).await;
    shop.maker.set_keys(&["another-key"]);
    assert_eq!(served_by(&shop).await, (200, other.id.0), "the customer notices nothing");
    let state = format!("SELECT state FROM providers WHERE id = {}", shop.provider.id.0);
    assert_eq!(shop.world.db.one::<String>(state).await, "tripped");
}

#[tokio::test]
async fn security_1_a_key_that_could_not_be_tried_stays_on() {
    let shop = Shop::open().await;
    // The provider has trouble of its own, and says so also to the question whether the key works.
    shop.maker.next(Answer::error(ApiError::bad_key()));
    shop.maker.next_for(Endpoint::Models, Answer::error(ApiError::internal()));
    let told = shop.ask(PATH, &halo()).await;
    assert_eq!((told.status, told.code().as_str()), (503, "model_unavailable"), "{}", told.text);
    let states = "SELECT k.state || '|' || p.state FROM provider_keys k JOIN providers p ON p.id = k.provider_id";
    assert_eq!(shop.world.db.one::<String>(states).await, "on|on");
    assert_eq!(shop.world.db.one::<String>("SELECT risk_flags FROM users").await, "[]");
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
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
    eventually(PATIENCE, async || {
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
    eventually(PATIENCE, async || {
        shop.world.db.one::<String>("SELECT risk_flags FROM users").await == r#"["provider_refused"]"#
    })
    .await;
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM providers").await, "on");
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
}

#[tokio::test]
async fn relay_5_8_an_empty_account_at_a_provider_is_no_customers_matter() {
    let shop = Shop::open().await;
    // In the words of a maker that has no code for it.
    let empty = || Answer::error(ApiError::new(402, "unknown_error", "Insufficient Balance"));
    shop.maker.next(empty());
    let told = shop.ask(PATH, &halo()).await;
    assert_eq!((told.status, told.code().as_str()), (503, "model_unavailable"), "{}", told.text);
    assert_eq!(told.header("x-should-retry"), Some("false"));
    assert!(!told.text.contains("Balance"));
    shop.world.told_operators("unpaid:", 1).await;
    assert_eq!(shop.world.db.one::<String>("SELECT risk_flags FROM users").await, "[]");
    // A smaller request may still pass, and where another provider is there, that one takes this one.
    assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
    let (second, _) = shop.second_maker(2).await;
    shop.maker.next(empty());
    assert_eq!((shop.ask(PATH, &halo()).await.status, second.paid_calls()), (200, 1));
}

#[tokio::test]
async fn security_1_a_model_the_provider_does_not_know_is_our_mistake() {
    let shop = Shop::open().await;
    let (second, _) = shop.second_maker(2).await;
    // The last two do not say it clearly, but the provider does not list the model either.
    for error in [
        ApiError::model_not_found("m-1"),
        ApiError::model_forbidden("m-1"),
        ApiError::no_tools_here(),
        ApiError::text_flagged("m-1"),
    ] {
        shop.maker.next(Answer::error(error));
        let calls = second.paid_calls();
        assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
        assert_eq!(second.paid_calls(), calls + 1);
        // For ten minutes this route is left out.
        let first = shop.maker.paid_calls();
        assert_eq!(shop.ask(PATH, &halo()).await.status, 200);
        assert_eq!(shop.maker.paid_calls(), first);
        shop.world.db.later(Duration::from_secs(601));
        eventually(PATIENCE, async || {
            shop.ask(PATH, &halo()).await;
            shop.maker.paid_calls() > first
        })
        .await;
    }
    shop.world.told_operators("route:", 1).await;
    assert_eq!(shop.world.db.one::<String>("SELECT risk_flags FROM users").await, "[]", "nobody is marked for it");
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
