//! `GET /api/v1/live` (60-clients.md 7.7, 35-security.md 5).

use std::time::Duration;

use blance_api::Pace;
use blance_client::{LiveItem, LiveStream};
use blance_shapes::{Code, Key, KeySwitch, Live, Scope};
use blance_testkit::{Buyer, TestDb, eventually};
use futures_util::future::join_all;
use reqwest::{Method, Response};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpSocket;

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

#[tokio::test]
async fn a_stream_counts_only_while_it_is_open_also_when_many_come_at_once() {
    let (world, budi, token) = ready().await;
    let all = join_all((0..12).map(|_| open(&world, &token))).await;
    assert_eq!(all.iter().filter(|stream| stream.status() == 200).count(), 3);
    drop(all);
    eventually(Duration::from_secs(5), async || world.db.store.live().listeners() == 0).await;
    // Asking for the head alone keeps no place.
    for _ in 0..5 {
        world.call(Method::HEAD, LIVE).bearer_auth(&token).send().await.unwrap();
    }
    assert_eq!(open(&world, &token).await.status(), 200);
    // A code that comes twice ends the device, and its stream.
    let form = world.allowed(&budi, 1_000).await;
    let device = world.accounts.exchange(form.clone()).await.unwrap();
    let stream = open(&world, &device.access_token).await;
    assert!(world.accounts.exchange(form).await.is_err());
    rest(stream).await;
}

#[tokio::test]
async fn a_customer_who_is_put_on_hold_hears_nothing_more_and_the_library_says_so() {
    let (world, budi, token) = ready().await;
    let mut live = world.account(&token).live();
    within(live.next()).await.unwrap();
    let stream = open(&world, &token).await;
    let by = blance_accounts::operators::By::host("root");
    world.accounts.freeze_customer(by, budi.id, "fraud".to_owned(), "a note".to_owned()).await.unwrap();
    rest(stream).await;
    let error = within(async {
        loop {
            if let Err(error) = live.next().await {
                return error;
            }
        }
    })
    .await;
    assert!(error.is(Code::AccountOnHold), "{error}");
}

/// The end and an event come at the same moment, many times: chance must not decide which one wins.
#[tokio::test]
async fn security_5_nothing_is_heard_that_came_after_the_end_of_the_token() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    for round in 0..45 {
        let token = world.token(&budi, &[Scope::AccountRead], 0).await;
        let stream = open(&world, &token).await;
        assert_eq!(world.form("/oauth/revoke", &[("token", &token)]).await.status, 200);
        world.db.credit(budi.user, RP(777_000 + round)).await;
        let told = rest(stream).await;
        assert!(!told.contains("event: balance"), "round {round}: {told}");
        world.db.later(Duration::from_secs(5));
    }
}

/// The program does not read for a while, so events wait on the server when its token ends.
#[tokio::test]
async fn security_5_a_slow_reader_does_not_hear_it_later_either() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let (row, user) = (world.db.key(&budi).await.row, budi.user);
    let mut key = world.db.read(move |c| blance_store::facts::key(c, row)).await;
    key.addresses = Some((0..50).map(|n| format!("2001:db8:1234:5678:9abc:def0:1234:{n:x}/128")).collect());
    let say = async |name: &str, times: usize| {
        let key = Key { name: name.to_owned(), ..key.clone() };
        let tell = move |tx: &blance_store::Tx| {
            (0..times).for_each(|_| tx.emit(user, Live::KeyState { key: key.clone() }));
            Ok(())
        };
        world.db.write(tell).await;
    };
    for _ in 0..5 {
        let token = world.token(&budi, &Scope::ALL, 0).await;
        let socket = TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(65_536).unwrap();
        let mut stream = socket.connect(world.outside.addr()).await.unwrap();
        let call =
            format!("GET {LIVE} HTTP/1.1\r\nhost: x\r\nconnection: close\r\nauthorization: Bearer {token}\r\n\r\n");
        stream.write_all(call.as_bytes()).await.unwrap();
        eventually(Duration::from_secs(5), async || world.db.store.live().listeners() == 1).await;
        for _ in 0..40 {
            say("before", 20).await;
        }
        assert_eq!(world.form("/oauth/revoke", &[("token", &token)]).await.status, 200);
        say("after", 80).await;
        let mut all = Vec::new();
        within(stream.read_to_end(&mut all)).await.unwrap();
        assert!(!String::from_utf8_lossy(&all).contains("\"name\":\"after\""));
        eventually(Duration::from_secs(5), async || world.db.store.live().listeners() == 0).await;
    }
}
