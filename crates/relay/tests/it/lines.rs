//! Connections to providers: warm, shared by many requests, joined by further ones before anybody has to wait
//! (20-relay.md 5.9).

use std::time::{Duration, Instant};

use blance_testkit::{Answer, Gate, MockModel, eventually};
use futures_util::future::join_all;
use serde_json::json;

use crate::world::{PATIENCE, Shop, Told, chat, streamed};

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
    eventually(PATIENCE, async || shop.maker.connections_opened() >= 4 && shop.maker.connections_open() == 2).await;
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
    eventually(PATIENCE, async || gate.arrived() == 20).await;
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
async fn relay_5_9_a_connection_is_replaced_before_it_is_old_and_its_last_request_ends_in_peace() {
    let shop = secure(MockModel::builder().tls().start().await).await;
    let open = || shop.world.relay.health().providers[0].connections;
    eventually(PATIENCE, async || open() == 2).await;
    shop.world.db.later(Duration::from_secs(590));
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua tiga").gate_after(3, &gate));
    let answer = shop.post("/v1/chat/completions", &streamed(chat("m-1", "halo"))).send().await.unwrap();
    gate.reached().await;
    assert_eq!(shop.maker.connections_opened(), 2);
    // After ten minutes two new ones come. Of the old ones only that with the request stays, and nobody else gets a place
    // on it.
    shop.world.db.later(Duration::from_secs(20));
    eventually(PATIENCE, async || shop.maker.connections_opened() == 4 && shop.maker.connections_open() == 3).await;
    assert_eq!(open(), 2);
    let old = shop.maker.last().connection;
    for _ in 0..4 {
        assert_eq!(shop.ask("/v1/chat/completions", &chat("m-1", "halo")).await.status, 200);
        assert_ne!(shop.maker.last().connection, old);
    }
    gate.open();
    let told = Told::read(answer).await;
    assert!(!told.broken && told.text.contains("tiga") && told.text.contains("[DONE]"), "{}", told.text);
    shop.maker.wait_for_connections(2).await;
    shop.world.is_clean().await;
}

/// Sends sixty requests at once to a provider that takes so many on each connection. Returns how long it took until the
/// last one had arrived there, and how many connections that needed.
async fn crowd(most_streams: u32) -> (Duration, usize) {
    let shop = secure(MockModel::builder().tls().most_streams(most_streams).start().await).await;
    shop.world.set("limits.running", json!(1_000)).await;
    shop.maker.wait_for_connections(2).await;
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    let (body, began) = (chat("m-1", "halo"), Instant::now());
    let running: Vec<_> = (0..60).map(|_| tokio::spawn(shop.post("/v1/chat/completions", &body).send())).collect();
    eventually(PATIENCE, async || gate.arrived() == 60).await;
    let time = began.elapsed();
    gate.open();
    for request in running {
        assert_eq!(request.await.unwrap().unwrap().status(), 200);
    }
    shop.world.is_clean().await;
    (time, shop.maker.connections_opened())
}

#[tokio::test]
async fn relay_5_9_a_crowd_waits_for_as_many_connections_as_it_needs_and_not_longer() {
    let (mut usual, mut crowded) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        usual.push(crowd(100).await.0);
        let (time, opened) = crowd(10).await;
        crowded.push(time);
        // Six connections for sixty requests of ten each. One more may be opened early, before the last ones are full.
        assert!((6..=7).contains(&opened), "{opened} connections");
    }
    // A further connection is there within milliseconds, and later only where this machine has much to do: then everything
    // takes longer. No timer may stand between it and those who wait.
    usual.sort_unstable();
    crowded.sort_unstable();
    assert!(crowded[1] < usual[1] * 3 + Duration::from_millis(600), "{usual:?} {crowded:?}");
}

#[tokio::test]
async fn relay_5_9_when_no_further_connection_comes_requests_wait_for_their_turn_and_the_provider_is_left_alone() {
    let shop = secure(MockModel::builder().tls().most_streams(4).start().await).await;
    shop.maker.wait_for_connections(2).await;
    shop.maker.refuse_connections(true);
    shop.world.set("limits.running", json!(1_000)).await;
    let body = chat("m-1", "halo");
    let answers = join_all((0..40).map(|_| shop.ask("/v1/chat/completions", &body))).await;
    assert!(answers.iter().all(|told| told.status == 200), "all of them on the two that are there");
    let health = shop.world.relay.health().providers.remove(0);
    assert_eq!((health.closed, health.connections), (None, 2), "a provider that answers is not unreachable");
    assert!(health.dials <= 2 + 10, "{} attempts", health.dials);
    // A little later it is tried again.
    shop.maker.refuse_connections(false);
    shop.world.db.later(Duration::from_secs(6));
    // On a busy machine the first two may be done with a crowd before the further one is there. The next crowd asks again.
    eventually(PATIENCE, async || {
        let answers = join_all((0..40).map(|_| shop.ask("/v1/chat/completions", &body))).await;
        assert!(answers.iter().all(|told| told.status == 200));
        shop.world.relay.health().providers[0].connections > 2
    })
    .await;
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_9_a_request_queues_on_a_full_connection_before_it_fails() {
    let shop = secure(MockModel::builder().tls().most_streams(2).start().await).await;
    shop.maker.wait_for_connections(2).await;
    shop.maker.refuse_connections(true);
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    let body = chat("m-1", "halo");
    let ask = || tokio::spawn(shop.post("/v1/chat/completions", &body).send());
    let mut running: Vec<_> = (0..4).map(|_| ask()).collect();
    eventually(PATIENCE, async || gate.arrived() == 4).await;
    // Every place is taken, and nobody opens the door there.
    running.push(ask());
    eventually(PATIENCE, async || shop.world.relay.health().providers[0].last_error.is_some()).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(running.iter().all(|request| !request.is_finished()) && gate.arrived() == 4);
    gate.open();
    for request in running {
        assert_eq!(request.await.unwrap().unwrap().status(), 200);
    }
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_9_a_provider_without_a_free_place_is_waited_for_and_every_place_that_ends_is_used() {
    // One request at a time on each connection, and more requests than there may ever be connections.
    let shop = secure(MockModel::builder().tls().most_streams(1).start().await).await;
    shop.world.set("limits.running", json!(1_000)).await;
    shop.world.set("limits.per_minute", json!(1_000)).await;
    let body = chat("m-1", "halo");
    let answers = join_all((0..150).map(|_| shop.ask("/v1/chat/completions", &body))).await;
    assert!(answers.iter().all(|told| told.status == 200));
    assert!(shop.maker.connections_opened() <= 64, "{} connections", shop.maker.connections_opened());
    shop.world.is_clean().await;
}
