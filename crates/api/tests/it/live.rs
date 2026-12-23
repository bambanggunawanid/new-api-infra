//! `GET /api/v1/live` (60-clients.md 7.7, 35-security.md 5).

use std::time::Duration;

use blance_api::Pace;
use blance_client::{LiveItem, LiveStream};
use blance_shapes::{Code, KeySwitch, Live, Scope};
use blance_testkit::{Buyer, TestDb, eventually};
use reqwest::{Method, Response};

use crate::world::{RP, Reply, World, quick};

const LIVE: &str = "/api/v1/live";

async fn ready() -> (World, Buyer, String) {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    (world, budi, token)
}

async fn within<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), what).await.expect("something happens on the stream")
}

/// The next event that is not only "something was missed".
async fn next(stream: &mut LiveStream) -> Live {
    loop {
        match within(stream.next()).await.unwrap() {
            LiveItem::Event(event) if *event != Live::Resync => return *event,
            LiveItem::Event(_) | LiveItem::Connected => {}
            LiveItem::Waiting(_) => panic!("the stream ended"),
        }
    }
}

async fn open(world: &World, token: &str) -> Response {
    world.call(Method::GET, LIVE).bearer_auth(token).send().await.unwrap()
}

/// Everything until the server ends the stream.
async fn rest(mut stream: Response) -> String {
    let mut all = String::new();
    within(async {
        while let Some(piece) = stream.chunk().await.unwrap() {
            all.push_str(std::str::from_utf8(&piece).unwrap());
        }
    })
    .await;
    all
}

#[tokio::test]
async fn a_program_hears_of_requests_keys_and_the_balance() {
    let (world, budi, token) = ready().await;
    let provider = world.db.provider("maker", "https://maker.example.com", "secret-1").await;
    let model = world.db.model("sample-1", provider).await;
    let key = world.db.key_with(&budi, |key| key.cap = RP(100_000)).await;
    let mut stream = world.account(&token).live();
    assert_eq!(within(stream.next()).await.unwrap(), LiveItem::Connected);
    world.db.request(&key, &model, 500).await;
    let mut names = Vec::new();
    while !names.contains(&"settled") {
        let event = next(&mut stream).await;
        if let Live::Settled { request } = &event {
            assert_eq!((request.key_id, request.cost_idr_micro), (key.id, RP(500)));
        }
        names.push(event.name());
    }
    assert_eq!(names[0], "admitted", "{names:?}");
    world.account(&token).switch_key(key.id, KeySwitch::Paused).await.unwrap();
    loop {
        if let Live::KeyState { key: told } = next(&mut stream).await
            && told.state == blance_shapes::KeyState::Paused
        {
            assert_eq!(told.id, key.id);
            break;
        }
    }
}

#[tokio::test]
async fn security_5_without_keys_read_a_program_hears_nothing_about_keys() {
    let (world, budi, token) = ready().await;
    let key = world.db.key(&budi).await;
    let small = world.token(&budi, &[Scope::AccountRead], 0).await;
    let mut stream = world.account(&small).live();
    assert_eq!(within(stream.next()).await.unwrap(), LiveItem::Connected);
    world.account(&token).switch_key(key.id, KeySwitch::Paused).await.unwrap();
    world.account(&token).delete_key(key.id).await.unwrap();
    world.db.credit(budi.user, RP(5)).await;
    let event = next(&mut stream).await;
    assert!(matches!(event, Live::Balance { .. }), "{event:?}");
}

#[tokio::test]
async fn security_5_a_stream_ends_at_once_with_the_token_that_opened_it() {
    let (world, budi, token) = ready().await;
    let device = world.device(&budi, 1_000).await;
    let other = world.device(&budi, 1_000).await;
    let (script, laptop, stays) =
        (open(&world, &token).await, open(&world, &device.access_token).await, open(&world, &other.access_token).await);
    assert_eq!(laptop.headers()["content-type"], "text/event-stream");
    assert_eq!(
        (&laptop.headers()["cache-control"], &laptop.headers()["x-accel-buffering"]),
        (&"no-store".parse().unwrap(), &"no".parse().unwrap())
    );
    world.form("/oauth/revoke", &[("token", &device.access_token)]).await;
    assert!(rest(laptop).await.starts_with("retry: 1000\n: connected\n\n"));
    world.form("/oauth/revoke", &[("token", &token)]).await;
    rest(script).await;
    assert_eq!(world.db.store.live().listeners(), 1, "the other device still listens");
    // An account on hold hears nothing more either.
    world.db.sql("UPDATE users SET state = 'frozen'").await;
    let customer = budi.id;
    world.db.write(move |tx| blance_store::signals::send(tx, &blance_store::signals::Stop::User(customer))).await;
    rest(stays).await;
    eventually(Duration::from_secs(5), async || world.db.store.live().listeners() == 0).await;
}

#[tokio::test]
async fn security_5_the_token_is_looked_at_again_with_every_sign_of_life() {
    let pace = Pace { keep_alive: Duration::from_millis(50), ..quick() };
    let world = World::with(TestDb::new(), pace).await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &[Scope::AccountRead], 0).await;
    let mut stream = open(&world, &token).await;
    let mut seen = String::new();
    within(async {
        while !seen.contains(": still here") {
            seen.push_str(std::str::from_utf8(&stream.chunk().await.unwrap().unwrap()).unwrap());
        }
    })
    .await;
    // Nothing tells the stream about it: the row alone has changed.
    world.db.sql("UPDATE personal_tokens SET ended_at = 1").await;
    rest(stream).await;
}

#[tokio::test]
async fn security_5_three_streams_for_one_token_and_room_again_when_one_goes() {
    let (world, budi, token) = ready().await;
    let mut open_now = Vec::new();
    for _ in 0..3 {
        open_now.push(open(&world, &token).await);
    }
    let full = Reply::of(world.call(Method::GET, LIVE).bearer_auth(&token)).await;
    full.is(Code::RateLimited);
    assert_eq!(full.header("retry-after"), "15");
    assert_eq!(full.message(), "3 live streams are open already. Close one first.");
    let other = world.token(&budi, &[Scope::AccountRead], 0).await;
    assert_eq!(open(&world, &other).await.status(), 200);
    open_now.pop();
    eventually(Duration::from_secs(5), async || {
        world.db.store.live().listeners() < 3 || open(&world, &token).await.status() == 200
    })
    .await;
}

#[tokio::test]
async fn a_stream_ends_after_its_time_and_when_the_server_stops() {
    let pace = Pace { longest_stream: Duration::from_millis(100), ..quick() };
    let world = World::with(TestDb::new(), pace).await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &[Scope::AccountRead], 0).await;
    rest(open(&world, &token).await).await;

    let (world, _, token) = ready().await;
    let stream = open(&world, &token).await;
    world.db.store.live().hang_up();
    let told = rest(stream).await;
    assert!(told.contains("event: resync"), "{told}");
    let refused = Reply::of(world.call(Method::GET, LIVE).bearer_auth(&token)).await;
    refused.is(Code::Busy);
    assert_eq!(refused.header("retry-after"), "1");
}
