//! Two servers on one database, as in every deploy (E06).

use blance_money::{Micros, Usage};
use blance_testkit::{Answer, Gate, eventually};
use futures_util::future::join_all;
use serde_json::json;

use crate::world::{PATIENCE, RP, Shop, Told, World, id_of, message, streamed};

#[tokio::test]
async fn e06_two_servers_never_spend_the_last_credit_twice() {
    let shop = Shop::open().await;
    shop.world.set("limits.running", json!(200)).await;
    let body = message("m-1", "halo");
    let first = shop.ask("/v1/messages", &body).await;
    let hold = shop.world.row(first.id).await.hold_first;
    let other = World::on(shop.world.db.second()).await;
    // Four keys of one account with room for four requests.
    let poor = shop.world.db.customer_with("ben", |new| new.credit = Micros::new(hold.get() * 4) + RP(10)).await;
    let mut keys = Vec::new();
    for _ in 0..4 {
        keys.push(shop.world.db.key_with(&poor, |key| key.cap = RP(900_000)).await);
    }
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    let requests = (0..80).map(|n| {
        let world = if n % 2 == 0 { &shop.world } else { &other };
        tokio::spawn(world.post("/v1/messages", &keys[n / 2 % 4], &body).send())
    });
    let requests: Vec<_> = requests.collect();
    eventually(PATIENCE, async || {
        requests.iter().filter(|request| request.is_finished()).count() + gate.arrived() == 80
    })
    .await;
    assert_eq!(gate.arrived(), 4);
    gate.open();
    let answers = join_all(requests).await;
    let mut statuses: Vec<u16> = Vec::new();
    for answer in answers {
        statuses.push(Told::read(answer.unwrap().unwrap()).await.status);
    }
    let count = |status: u16| statuses.iter().filter(|s| **s == status).count();
    assert_eq!((count(200), count(429)), (4, 76), "{statuses:?}");
    shop.world.is_clean().await;
    assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM requests WHERE absorbed > 0").await, 0);
}

#[tokio::test]
async fn security_7_a_key_that_the_other_server_made_with_a_new_secret_is_known_at_once() {
    let shop = Shop::open().await;
    let other = shop.world.db.second();
    other.write(|tx| blance_store::ring::rotate(tx, blance_vault::Purpose::Lookup)).await;
    let key = other.key_with(&shop.buyer, |key| key.cap = RP(10_000)).await;
    // This server reads the secrets once a second, and does not make the customer wait for that.
    assert_eq!(shop.ask_with(&key, "/v1/messages", &message("m-1", "halo")).await.status, 200);
    assert_eq!(shop.ask("/v1/messages", &message("m-1", "halo")).await.status, 200, "and the old keys go on");
}

#[tokio::test]
async fn money_3_3_a_server_that_was_taken_for_dead_still_gets_its_money() {
    let shop = Shop::open().await;
    let other = shop.world.db.second();
    let gate = Gate::new();
    let usage = Usage { input: 25, output: 50, ..Usage::default() };
    shop.maker.next(Answer::text("satu dua").usage(usage).gate_after(4, &gate));
    let answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    let id = id_of(&answer);
    gate.reached().await;
    // Its lease is gone, so the other server gives the hold back.
    let own = shop.world.db.store.instance();
    shop.world.db.sql(format!("DELETE FROM leases WHERE name = 'instance:{own}'")).await;
    assert_eq!(other.store.release_lost().await.unwrap(), 1);
    let state = format!("SELECT state FROM requests WHERE public_id = '{id}'");
    assert_eq!(shop.world.db.one::<String>(state.clone()).await, "lost");
    // It was alive after all.
    gate.open();
    assert!(Told::read(answer).await.text.contains("message_stop"));
    eventually(PATIENCE, async || shop.world.db.one::<String>(state.clone()).await == "ok").await;
    let row = shop.world.row(id).await;
    assert_eq!((row.sums(), row.absorbed), (("ok", 25, 50, 75), RP(0)));
    shop.world.is_clean().await;
}
