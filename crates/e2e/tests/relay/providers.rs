//! More than one provider for a model, and keys that die (E20).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use blance_common::ModelId;
use blance_e2e::{PATIENCE, Stack, messages};
use blance_testkit::{Answer, ApiError, MockModel, TestProvider, eventually};

use crate::{MESSAGES, RP, Shop, tells_nothing_about_the_owner};

/// Lets this provider serve the model on sale too.
async fn serves_too(stack: &Stack, second: &MockModel, priority: i64) -> TestProvider {
    let provider = stack.db.provider("Second", &second.url(), second.key()).await;
    let model: ModelId = stack.model.as_ref().unwrap().1.id;
    let route = "INSERT INTO routes (model_id, provider_id, upstream_model, priority) VALUES (?1, ?2, 'small-1', ?3)";
    stack.db.write(move |tx| Ok(tx.execute(route, (model, provider.id, priority))?)).await;
    provider
}

/// How often a connection to this provider has failed, as the server's log says.
fn failures(shop: &Shop, provider: &str) -> usize {
    let is_one = |line: &serde_json::Value| {
        let line = line.to_string();
        line.contains("trouble with a provider") && line.contains(&format!("\"provider\":\"{provider}\""))
    };
    shop.logs().iter().filter(|line| is_one(line)).count()
}

/// Which provider served the next request of this customer.
async fn served_by(shop: &Shop) -> i64 {
    let told = shop.ask(MESSAGES, &messages("halo")).await;
    assert_eq!(told.status, 200, "{}", told.text);
    shop.row(told.id()).await.provider
}

#[tokio::test]
async fn e20_a_provider_that_is_down_costs_one_attempt_and_the_customer_notices_nothing() {
    let first = MockModel::start().await;
    let mut lead = None;
    let shop = Shop::with(async |stack, _| lead = Some(serves_too(stack, &first, 0).await)).await;
    let (lead, other) = (lead.unwrap().id.0, shop.model.as_ref().unwrap().0.id.0);
    assert_eq!(served_by(&shop).await, lead);

    // Overloaded: one attempt on the next route.
    first.next(Answer::error(ApiError::overloaded()));
    assert_eq!(served_by(&shop).await, other);
    assert_eq!(served_by(&shop).await, lead, "the lowest number is first again");
    // When both are overloaded, the customer hears it after one more attempt and not after many.
    let asked = |maker: &MockModel| maker.seen().iter().filter(|call| call.path == MESSAGES).count();
    let before = (asked(&first), asked(shop.maker()));
    first.next(Answer::error(ApiError::overloaded()));
    shop.maker().next(Answer::error(ApiError::overloaded()));
    let told = shop.ask(MESSAGES, &messages("halo")).await;
    assert_eq!(told.refusal(), (529, "provider_busy".to_owned()));
    assert_eq!((asked(&first), asked(shop.maker())), (before.0 + 1, before.1 + 1), "two attempts, and no third");
    // Its limit for the owner is no reason to try elsewhere: the customer hears it at once.
    first.next(Answer::error(ApiError::rate_limited(7)));
    let told = shop.ask(MESSAGES, &messages("halo")).await;
    assert_eq!((told.refusal(), told.header("retry-after")), ((529, "provider_busy".to_owned()), Some("7")));

    // The machine is away: nobody listens there any more.
    let before = failures(&shop, "Second");
    first.shut_down().await;
    let begin = Instant::now();
    for _ in 0..12 {
        assert_eq!(served_by(&shop).await, other);
    }
    println!("12 requests while the first provider was away took {:.1?}", begin.elapsed());
    // Five failed connections in a row are enough: the others did not even try, so nobody waits for a dead machine.
    assert_eq!(failures(&shop, "Second") - before, 5);
    // It comes back at the same address, and is found again when its rest is over.
    let door = tokio::net::TcpListener::bind(first.addr()).await.unwrap();
    let to = shop.maker().addr();
    let way = tokio::spawn(async move {
        while let Ok((mut from, _)) = door.accept().await {
            tokio::spawn(async move {
                let mut to = tokio::net::TcpStream::connect(to).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut from, &mut to).await;
            });
        }
    });
    eventually(PATIENCE, || async {
        shop.advance(Duration::from_secs(11)).await;
        served_by(&shop).await == lead
    })
    .await;
    way.abort();
    shop.is_clean().await;
}

#[tokio::test]
async fn e20_a_customer_stays_with_one_provider_and_all_together_use_both() {
    let second = MockModel::start().await;
    let shop = Shop::with(async |stack, _| {
        serves_too(stack, &second, 1).await;
    })
    .await;
    let mut places = BTreeSet::new();
    for number in 0..10 {
        let person = shop.customer(&format!("orang{number}")).await;
        let caller = shop.caller(&shop.db.key(&person.buyer).await);
        let mut own = BTreeSet::new();
        for _ in 0..3 {
            own.insert(shop.row(caller.ask(MESSAGES, &messages("halo")).await.id()).await.provider);
        }
        assert_eq!(own.len(), 1, "its prompt cache is at one provider");
        places.append(&mut own);
    }
    assert_eq!(places.len(), 2);
    shop.is_clean().await;
}

#[tokio::test]
async fn e20_a_dead_key_makes_room_for_the_next_and_without_one_the_provider_is_off_until_a_key_works() {
    let shop = Shop::with(async |stack, _| {
        let (provider, url) = (stack.model.as_ref().unwrap().0.id, stack.outside.model.url());
        let add = move |tx: &blance_store::Tx| {
            let place = blance_store::places::provider_key(77, &url)?;
            let sealed = tx.seal(blance_vault::Purpose::Provider, &place, b"second-key-0002")?;
            let sql = "INSERT INTO provider_keys (id, provider_id, secret_enc, shown_last4, created_at)
                       VALUES (77, ?1, ?2, '0002', ?3)";
            Ok(tx.execute(sql, (provider, sealed, tx.now()))?)
        };
        stack.db.write(add).await;
    })
    .await;
    let provider = shop.model.as_ref().unwrap().0;
    let state = async |sql: String| shop.db.one::<String>(sql).await;
    let of_provider = || state(format!("SELECT state FROM providers WHERE id = {}", provider.id.0));
    shop.maker().set_keys(&["second-key-0002"]);
    // Many at once: nobody notices.
    let sent: Vec<_> = (0..8)
        .map(|_| {
            let caller = shop.caller.clone();
            tokio::spawn(async move { caller.ask(MESSAGES, &messages("halo")).await.status })
        })
        .collect();
    for one in sent {
        assert_eq!(one.await.unwrap(), 200);
    }
    assert_eq!(state(format!("SELECT state FROM provider_keys WHERE id = {}", provider.key)).await, "failed");
    assert_eq!(of_provider().await, "on");

    shop.maker().set_keys(&["third-key-0003"]);
    let told = shop.ask(MESSAGES, &messages("halo")).await;
    assert_eq!(told.refusal(), (503, "model_unavailable".to_owned()));
    tells_nothing_about_the_owner(&told);
    assert_eq!(of_provider().await, "tripped");
    assert_eq!(shop.row(told.id()).await.cost, RP(0));
    // The job tries the keys again, and the provider comes back by itself.
    shop.maker().set_keys(&["second-key-0002"]);
    eventually(PATIENCE, || async {
        shop.advance(Duration::from_secs(61)).await;
        of_provider().await == "on"
    })
    .await;
    eventually(PATIENCE, || async { shop.ask(MESSAGES, &messages("halo")).await.status == 200 }).await;
    shop.stack.is_clean().await;
}
