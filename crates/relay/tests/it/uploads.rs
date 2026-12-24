//! Bodies on their way to us: sizes, packing, the memory for all of them together, and refusals that a client can read
//! although it is still sending (E16).

use std::io::Write as _;
use std::time::Duration;

use blance_testkit::{Answer, Gate, eventually};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;

use crate::world::{PATIENCE, Shop, Told, message};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut packer = GzEncoder::new(Vec::new(), Compression::fast());
    packer.write_all(bytes).unwrap();
    packer.finish().unwrap()
}

/// A picture of this many bytes: it takes room, but no tokens.
fn with_picture(bytes: usize) -> String {
    let source = json!({"type": "base64", "media_type": "image/png", "data": "@"});
    let content = json!([{"type": "image", "source": source}, {"type": "text", "text": "halo"}]);
    let body = json!({"model": "m-1", "max_tokens": 100, "messages": [{"role": "user", "content": content}]});
    let body = body.to_string();
    let room = bytes - (body.len() - 1);
    body.replace('@', &"A".repeat(room / 4 * 4))
}

// PAR-264
#[tokio::test]
async fn e16_32_mb_pass_and_33_mb_do_not() {
    let shop = Shop::open().await;
    let post = |body: Vec<u8>| {
        shop.world.http.post(shop.world.url("/v1/messages")).bearer_auth(shop.key.secret.expose()).body(body)
    };
    let whole = with_picture(32 << 20);
    let told = Told::read(post(whole.clone().into_bytes()).send().await.unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
    let call = shop.maker.last();
    assert!(call.body.len() > whole.len(), "the customer's bytes and our name for them");
    assert_eq!(shop.world.row(told.id).await.sums(), ("ok", 25, 5, 30));

    let too_large = Told::read(post(with_picture(33 << 20).into_bytes()).send().await.unwrap()).await;
    assert_eq!((too_large.status, too_large.code().as_str()), (413, "request_too_large"));
    assert_eq!(too_large.json()["error"]["type"], "request_too_large");
    assert_eq!(shop.maker.paid_calls(), 1);
    shop.world.is_clean().await;
}

// PAR-258
#[tokio::test]
async fn e16_packed_bodies_are_opened_and_bombs_are_not() {
    let shop = Shop::open().await;
    let post = |body: Vec<u8>, how: &str| {
        let request = shop.world.http.post(shop.world.url("/v1/messages")).bearer_auth(shop.key.secret.expose());
        request.header("content-encoding", how).body(body)
    };
    let body = message("m-1", "halo").to_string();
    let told = Told::read(post(gzip(body.as_bytes()), "gzip").send().await.unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
    let call = shop.maker.last();
    assert_eq!(
        (call.header("content-encoding"), call.json()["model"].as_str()),
        (None, Some("m-1")),
        "it goes on unpacked"
    );
    let told = Told::read(post(body.clone().into_bytes(), "identity").send().await.unwrap()).await;
    assert_eq!(told.status, 200);

    // 30 MB of one letter are 30 KB when they are packed.
    let bomb = gzip(message("m-1", &"a".repeat(30 << 20)).to_string().as_bytes());
    assert!(bomb.len() < 400_000);
    let told = Told::read(post(bomb, "gzip").send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (413, "request_too_large"), "{}", told.text);
    let told = Told::read(post(body.clone().into_bytes(), "gzip").send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (400, "invalid_request"), "{}", told.text);
    let told = Told::read(post(body.into_bytes(), "br").send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (415, "encoding_not_supported"));
    assert_eq!(told.header("x-should-retry"), Some("false"));
    assert_eq!(shop.maker.paid_calls(), 2);
}

#[tokio::test]
async fn e16_many_uploads_stay_inside_the_budget_and_the_rest_is_told_to_come_back() {
    let shop = Shop::open().await;
    shop.world.set("limits.running", json!(500)).await;
    shop.world.set("limits.body_budget_mb", json!(64)).await;
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    // The provider holds every accepted request, so their bodies stay in memory.
    let body = with_picture(3 << 20);
    let sent: Vec<_> = (0..40)
        .map(|_| {
            let request = shop.world.http.post(shop.world.url("/v1/messages")).bearer_auth(shop.key.secret.expose());
            tokio::spawn(request.body(body.clone()).send())
        })
        .collect();
    eventually(PATIENCE, async || {
        let done = sent.iter().filter(|request| request.is_finished()).count();
        let health = shop.world.relay.health();
        assert!(health.body_bytes <= 64 << 20, "{health:?}");
        done + gate.arrived() == 40
    })
    .await;
    gate.open();
    let (mut passed, mut busy) = (0, 0);
    for request in sent {
        let told = Told::read(request.await.unwrap().unwrap()).await;
        match told.status {
            200 => passed += 1,
            503 => {
                assert_eq!((told.code().as_str(), told.header("retry-after")), ("busy", Some("1")));
                busy += 1;
            }
            other => panic!("{other}: {}", told.text),
        }
    }
    assert!((10..=21).contains(&passed) && busy > 0, "{passed} passed, {busy} were told to come back");
    shop.world.is_clean().await;
    assert_eq!(shop.world.relay.health().body_bytes, 0, "all of the memory came back");
}

#[tokio::test]
async fn security_3_a_body_that_never_ends_is_given_up() {
    let shop = Shop::open().await;
    let (pieces, body) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(1);
    let stream = futures_util::stream::unfold(body, |mut body| async { body.recv().await.map(|piece| (piece, body)) });
    let request = shop.world.http.post(shop.world.url("/v1/messages")).bearer_auth(shop.key.secret.expose());
    let sent = tokio::spawn(request.body(reqwest::Body::wrap_stream(stream)).send());
    pieces.send(Ok(b"{\"model\":".to_vec())).await.unwrap();
    shop.world.running(1).await;
    // The clock moves until the time is over: 60 s, whenever the body began to arrive.
    eventually(PATIENCE, async || {
        shop.world.db.later(Duration::from_secs(10));
        sent.is_finished()
    })
    .await;
    let told = Told::read(sent.await.unwrap().unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (408, "request_timeout"), "{}", told.text);
    assert_eq!(told.header("x-should-retry"), Some("true"));
    drop(pieces);
    shop.world.is_clean().await;
}

/// Sends the same body from many clients at once, each on a connection of its own, as the SDKs do it. Returns how many got
/// each status; 0 stands for a broken connection.
async fn send_from(clients: usize, shop: &Shop, body: &str) -> Vec<(u16, usize)> {
    let body = bytes::Bytes::from(body.to_owned());
    let sent = (0..clients).map(|_| {
        let request = blance_testkit::plain_client().post(shop.world.url("/v1/messages"));
        request.header("authorization", shop.key.bearer()).body(body.clone()).send()
    });
    let answers = futures_util::future::join_all(sent).await;
    let statuses: Vec<u16> = answers.iter().map(|sent| sent.as_ref().map_or(0, |a| a.status().as_u16())).collect();
    let mut kinds = statuses.clone();
    kinds.sort_unstable();
    kinds.dedup();
    kinds.into_iter().map(|kind| (kind, statuses.iter().filter(|status| **status == kind).count())).collect()
}

#[tokio::test]
async fn relay_5_8_a_refusal_reaches_a_client_that_is_still_sending() {
    let shop = Shop::open().await;
    // Too large by the length it announces: refused before a byte was read.
    let much_too_large = with_picture(40 << 20);
    for _ in 0..3 {
        assert_eq!(send_from(4, &shop, &much_too_large).await, [(413, 4)]);
    }
    // Three bodies of this size fit into the 96 MB of an account. The others are refused in the middle.
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    let large = with_picture(30 << 20);
    let open = async {
        // Those that got in keep their place until somebody else was refused.
        eventually(PATIENCE, async || shop.world.refusals("code = 'busy'").await > 0).await;
        gate.open();
    };
    let (statuses, ()) = tokio::join!(send_from(10, &shop, &large), open);
    assert_eq!(statuses.iter().map(|(status, _)| *status).collect::<Vec<_>>(), [200, 503], "{statuses:?}");
    shop.world.is_clean().await;
}
