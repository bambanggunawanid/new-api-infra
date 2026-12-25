//! Who is served, how much, and what an operator can switch off (E19).

use std::time::Duration;

use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{Answer, Gate, MockModel, eventually};
use serde_json::json;

use crate::world::{PATIENCE, RP, Shop, Told, World, chat, id_of, message, streamed};

#[tokio::test]
async fn e19_without_the_makers_word_only_our_own_accounts_are_served() {
    let shop = Shop::open().await;
    shop.world.db.sql("UPDATE providers SET approval_ref = NULL").await;
    let own = shop.world.db.customer_with("us", |new| (new.credit, new.internal) = (RP(100_000), true)).await;
    let own_key = shop.world.db.key(&own).await;
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (503, "model_unavailable"), "{}", told.text);
    assert_eq!(shop.ask("/v1/messages/count_tokens", &message("m-1", "halo")).await.status, 503);
    let list = shop.world.http.get(shop.world.url("/v1/models")).bearer_auth(shop.key.secret.expose());
    assert_eq!(Told::read(list.send().await.unwrap()).await.json()["data"], json!([]));
    assert_eq!(shop.maker.seen().len(), 0);
    let request = shop.world.post("/v1/messages", &own_key, &message("m-1", "halo"));
    assert_eq!(request.send().await.unwrap().status(), 200);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e19_a_country_outside_the_providers_list_is_refused_everywhere() {
    let shop = Shop::open().await;
    let db = &shop.world.db;
    db.sql("UPDATE providers SET countries = '[\"ID\",\"SG\"]'").await;
    let ask = async |country: &str| {
        let request = shop.post("/v1/messages", &message("m-1", "halo")).header("cf-ipcountry", country);
        let told = Told::read(request.send().await.unwrap()).await;
        (told.status, if told.status == 200 { String::new() } else { told.code() })
    };
    for good in ["ID", "SG"] {
        assert_eq!(ask(good).await.0, 200, "{good}");
    }
    // Unknown, Tor, missing, and a country the provider does not serve.
    for bad in ["XX", "T1", "", "RU"] {
        assert_eq!(ask(bad).await, (403, "country_not_supported".to_owned()), "{bad}");
    }
    // The country of the account counts too, and who owns it.
    for sql in ["country = 'RU'", "country = NULL", "country = 'ID', restricted_owner = 1", "restricted_owner = NULL"] {
        db.sql(format!("UPDATE users SET {sql}")).await;
        assert_eq!(ask("ID").await.0, 403, "{sql}");
    }
    db.sql("UPDATE users SET restricted_owner = 0").await;
    assert_eq!(ask("ID").await.0, 200);
    let calls = shop.maker.seen().len();
    // The other two doors have the same rule.
    let request = shop.post("/v1/messages/count_tokens", &message("m-1", "halo")).header("cf-ipcountry", "RU");
    assert_eq!(request.send().await.unwrap().status(), 403);
    let list = shop.world.http.get(shop.world.url("/v1/models")).bearer_auth(shop.key.secret.expose());
    let told = Told::read(list.header("cf-ipcountry", "RU").send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (403, "country_not_supported"));
    assert_eq!(shop.maker.seen().len(), calls);
    // Our own accounts skip the approval, never the country.
    db.sql("UPDATE users SET internal = 1").await;
    assert_eq!(ask("RU").await.0, 403);
}

#[tokio::test]
async fn security_2_a_country_that_only_another_provider_serves_is_refused_for_this_model() {
    let shop = Shop::open().await;
    let (_maker, second) = shop.second_maker(1).await;
    shop.world.db.model("m-2", second).await;
    // The second provider serves this country, but without the model.
    shop.world.db.sql(format!("DELETE FROM routes WHERE provider_id = {} AND model_id = 1", second.id.0)).await;
    shop.world.db.sql(format!("UPDATE providers SET countries = '[\"SG\"]' WHERE id = {}", shop.provider.id.0)).await;
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (403, "country_not_supported"), "{}", told.text);
    assert_eq!(shop.ask("/v1/messages", &message("m-2", "halo")).await.status, 200);
    let list = shop.world.http.get(shop.world.url("/v1/models")).header("authorization", shop.key.bearer());
    let list = Told::read(list.send().await.unwrap()).await.json();
    let names: Vec<&str> = list["data"].as_array().unwrap().iter().map(|model| model["id"].as_str().unwrap()).collect();
    assert_eq!(names, ["m-2"], "the list says the same");
    assert_eq!(shop.maker.seen().len(), 0);
}

#[tokio::test]
async fn e19_every_switch_stops_running_streams_on_two_servers() {
    let shop = Shop::open().await;
    let second = World::on(shop.world.db.second()).await;
    let (user, key) = (shop.buyer.id, shop.key.id);
    let targets = [
        (Target::All, 503, "service_paused"),
        (Target::Customer(user), 403, "account_on_hold"),
        (Target::Key(key), 403, "key_blocked"),
        (Target::Model(shop.model.id), 503, "model_paused"),
        (Target::Provider(shop.provider.id), 503, "model_unavailable"),
        (Target::CustomerProvider(user, shop.provider.id), 503, "model_unavailable"),
        (Target::Country(blance_common::Country::parse("ID").unwrap()), 403, "country_not_supported"),
    ];
    for (target, status, code) in targets {
        let gate = Gate::new();
        let mut answers = Vec::new();
        for world in [&shop.world, &second] {
            shop.maker.next(Answer::text("satu dua tiga").gate_after(4, &gate));
            let request = world.post("/v1/messages", &shop.key, &streamed(message("m-1", "halo")));
            let mut answer = request.send().await.unwrap();
            answer.chunk().await.unwrap();
            answers.push(answer);
        }
        let switch =
            NewSwitch { target, reason: "test".to_owned(), public_text: None, stop_running: true, until: None };
        shop.world.db.write(move |tx| switches::set(tx, &switch, "operator:test")).await;
        for answer in answers {
            let id = id_of(&answer);
            let told = Told::read(answer).await;
            assert!(!told.broken && told.text.contains("event: error"), "{target:?}: {}", told.text);
            // The last numbers are waited for, for half a second.
            shop.world.db.later(Duration::from_secs(1));
            assert_eq!(shop.world.row(id).await.state, "stopped", "{target:?}");
        }
        for world in [&shop.world, &second] {
            let told =
                Told::read(world.post("/v1/messages", &shop.key, &message("m-1", "x")).send().await.unwrap()).await;
            assert_eq!((told.status, told.code().as_str()), (status, code), "{target:?}");
        }
        let count = json!({"model": "m-1", "messages": [{"role": "user", "content": "x"}]});
        let told = shop.ask("/v1/messages/count_tokens", &count).await;
        assert_eq!((told.status, told.code().as_str()), (status, code), "{target:?} at the free counter");
        shop.world.db.write(move |tx| switches::lift(tx, &target).map(|_| ())).await;
        assert_eq!(shop.ask("/v1/messages", &message("m-1", "halo")).await.status, 200, "{target:?} is off again");
    }
    shop.world.is_clean().await;
    second.is_clean().await;
}

#[tokio::test]
async fn relay_5_8_a_switch_with_a_known_end_says_when_to_come_back() {
    let shop = Shop::open().await;
    for (seconds, after, retry) in [(30, Some("30"), None), (600, None, Some("false"))] {
        let until = shop.world.db.store.now().plus(Duration::from_secs(seconds));
        let switch = NewSwitch {
            target: Target::All,
            reason: "test".to_owned(),
            public_text: Some("Back soon.".to_owned()),
            stop_running: false,
            until: Some(until),
        };
        shop.world.db.write(move |tx| switches::set(tx, &switch, "operator:test")).await;
        let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
        assert_eq!((told.status, told.message().as_str()), (503, "Back soon."));
        assert_eq!(told.header("x-should-retry"), retry, "{seconds}");
        if after.is_some() {
            assert_eq!(told.header("retry-after"), after);
        }
    }
}

#[tokio::test]
async fn security_3_requests_a_minute_and_at_once_are_limited_per_account() {
    let shop = Shop::open().await;
    shop.world.set("limits.per_minute", json!(10)).await;
    shop.world.set("limits.running", json!(3)).await;
    let gate = Gate::new();
    for _ in 0..3 {
        shop.maker.next(Answer::text("satu").status_at(&gate));
    }
    let body = message("m-1", "halo");
    let running: Vec<_> = (0..3).map(|_| tokio::spawn(shop.post("/v1/messages", &body).send())).collect();
    eventually(PATIENCE, async || gate.arrived() == 3).await;
    // Another key of the same account does not help.
    let second_key = shop.world.db.key(&shop.buyer).await;
    let told = Told::read(shop.world.post("/v1/messages", &second_key, &body).send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str(), told.header("retry-after")), (429, "too_many_running", Some("5")));
    assert!(told.message().contains("runs 3 requests"), "{}", told.message());
    gate.open();
    for request in running {
        assert_eq!(request.await.unwrap().unwrap().status(), 200);
    }
    shop.world.running(0).await;
    let mut statuses = Vec::new();
    for _ in 0..8 {
        statuses.push(shop.ask("/v1/messages", &body).await.status);
    }
    assert_eq!(
        statuses.iter().filter(|status| **status == 429).count(),
        1,
        "{statuses:?}: ten a minute, and what did not start is not counted"
    );
    let told = shop.ask("/v1/messages", &body).await;
    let wait: u64 = told.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=60).contains(&wait) && told.message().contains("10 requests a minute"), "{}", told.message());
    // Somebody else is not affected.
    let other = shop.world.db.customer_with("ben", |new| new.credit = RP(100_000)).await;
    let other_key = shop.world.db.key(&other).await;
    assert_eq!(shop.world.post("/v1/messages", &other_key, &body).send().await.unwrap().status(), 200);
    shop.world.db.later(Duration::from_secs(61));
    assert_eq!(shop.ask("/v1/messages", &body).await.status, 200);
}

#[tokio::test]
async fn security_3_one_account_takes_at_most_a_quarter_of_a_providers_tokens() {
    let maker = MockModel::start().await;
    let shop = Shop::with(maker, "openai", "openai").await;
    let options = json!({"input_per_min": 100_000, "output_per_min": 100_000}).to_string();
    shop.world.db.sql(format!("UPDATE providers SET options = '{options}'")).await;
    // 20.000 of the 25.000 tokens that one account may use in a minute.
    let mut body = chat("m-1", "halo");
    let usage = blance_money::Usage { input: 20_000, output: 10, ..Default::default() };
    shop.maker.next(Answer::text("satu").usage(usage));
    assert_eq!(shop.ask("/v1/chat/completions", &body).await.status, 200);
    body["messages"][0]["content"] = "kata ".repeat(2_000).into();
    let told = shop.ask("/v1/chat/completions", &body).await;
    assert_eq!((told.status, told.code().as_str()), (429, "rate_limited"), "{}", told.text);
    assert!(told.header("retry-after").is_some() && told.message().contains("share of tokens"));
    let other = shop.world.db.customer_with("ben", |new| new.credit = RP(100_000)).await;
    let other_key = shop.world.db.key(&other).await;
    let request = shop.world.post("/v1/chat/completions", &other_key, &body);
    assert_eq!(request.send().await.unwrap().status(), 200);
    shop.world.db.later(Duration::from_secs(61));
    assert_eq!(shop.ask("/v1/chat/completions", &body).await.status, 200);
    // The same for what the models write.
    let options = json!({"output_per_min": 80}).to_string();
    shop.world.db.sql(format!("UPDATE providers SET options = '{options}'")).await;
    shop.world.db.later(Duration::from_secs(61));
    let usage = blance_money::Usage { input: 10, output: 20, ..Default::default() };
    shop.maker.next(Answer::text("satu").usage(usage));
    assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200);
    assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 429);
    shop.world.db.sql("UPDATE providers SET options = '{\"input_per_min\": 100000}'").await;
    // Tokens read from the provider's cache are not counted.
    shop.world.db.later(Duration::from_secs(61));
    let cached = blance_money::Usage { input: 10, read: 90_000, output: 10, ..Default::default() };
    shop.maker.next(Answer::text("satu").usage(cached));
    assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200);
    assert_eq!(shop.ask("/v1/chat/completions", &body).await.status, 200);
}

#[tokio::test]
async fn security_3_wrong_keys_are_slowed_down_and_right_ones_are_not() {
    let shop = Shop::open().await;
    let ask = async |key: &str, from: &str| {
        let request = shop.world.http.post(shop.world.url("/v1/messages")).bearer_auth(key).header("x-real-ip", from);
        Told::read(request.json(&message("m-1", "halo")).send().await.unwrap()).await
    };
    for _ in 0..60 {
        assert_eq!(ask("sk-blc-wrong", "198.51.100.1").await.status, 401);
    }
    let told = ask("sk-blc-wrong", "198.51.100.1").await;
    assert_eq!((told.status, told.code().as_str()), (429, "rate_limited"), "{}", told.text);
    assert_eq!(told.header("retry-after"), Some("60"));
    // A good key from the same place is always served, and other places are not slowed down.
    assert_eq!(ask(shop.key.secret.expose(), "198.51.100.1").await.status, 200);
    assert_eq!(ask("sk-blc-wrong", "198.51.100.2").await.status, 401);
    // IPv6 networks count as one: 2001:db8:0:1::/64
    for n in 0..60 {
        assert_eq!(ask("sk-blc-wrong", &format!("2001:db8:0:1::{n:x}")).await.status, 401);
    }
    assert_eq!(ask("sk-blc-wrong", "2001:db8:0:1:ffff::1").await.status, 429);
    assert_eq!(ask("sk-blc-wrong", "2001:db8:0:2::1").await.status, 401);
    shop.world.db.later(Duration::from_secs(61));
    assert_eq!(ask("sk-blc-wrong", "198.51.100.1").await.status, 401);
}

#[tokio::test]
async fn security_3_an_account_that_never_paid_has_smaller_limits() {
    let shop = Shop::open().await;
    shop.world.db.sql("UPDATE models SET features = json_insert(features, '$[#]', 'gift')").await;
    shop.world.db.sql("UPDATE wallets SET paid = 0").await;
    let mut good = 0;
    for _ in 0..21 {
        good += usize::from(shop.ask("/v1/messages", &message("m-1", "halo")).await.status == 200);
    }
    assert_eq!(good, 20);
    // The gift buys only some models.
    shop.world.db.later(Duration::from_secs(61));
    shop.world.db.sql("UPDATE models SET features = '[]'").await;
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (403, "model_not_allowed"), "{}", told.text);
    assert!(told.message().contains("welcome credit"));
}
