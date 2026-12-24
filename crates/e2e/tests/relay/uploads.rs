//! Long answers and large bodies (E16). What only the finished program can show: its memory while 200 customers upload.

use std::io::Write as _;
use std::time::{Duration, Instant};

use blance_e2e::{PATIENCE, Slot, Told, messages};
use blance_testkit::{Answer, Gate, eventually};
use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;

use crate::{MESSAGES, Shop};

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut packer = GzEncoder::new(Vec::new(), Compression::fast());
    packer.write_all(bytes).unwrap();
    packer.finish().unwrap()
}

/// A gigabyte of one letter in a request, packed to a few megabytes. Packed files may stand behind each other, so one of the
/// 1.024 parts is packed only once, and the whole is never there, not even here: tests run beside each other.
fn bomb() -> Vec<u8> {
    let whole = messages("@").to_string();
    let (before, after) = whole.split_once('@').unwrap();
    [gzip(before.as_bytes()), gzip("a".repeat(1 << 20).as_bytes()).repeat(1 << 10), gzip(after.as_bytes())].concat()
}

/// A request with a picture, of this many bytes: it takes room, but no tokens.
fn with_picture(bytes: usize) -> String {
    let source = json!({"type": "base64", "media_type": "image/png", "data": "@"});
    let content = json!([{"type": "image", "source": source}, {"type": "text", "text": "halo"}]);
    let body = json!({"model": "small-1", "max_tokens": 100, "messages": [{"role": "user", "content": content}]});
    let body = body.to_string();
    let room = bytes - (body.len() - 1);
    body.replace('@', &"A".repeat(room / 4 * 4))
}

#[tokio::test]
async fn e16_an_answer_in_one_piece_may_take_400_seconds() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker().next(Answer::text("satu dua").status_at(&gate));
    let sent = tokio::spawn(shop.caller.post(MESSAGES, &messages("halo")).send());
    gate.reached().await;
    // After 90 s the answer begins with a space, and another one follows every 15 s: the tunnel cuts silent requests.
    shop.advance(Duration::from_secs(91)).await;
    let mut answer = tokio::time::timeout(PATIENCE, sent).await.expect("the answer begins").unwrap().unwrap();
    assert_eq!((answer.status().as_u16(), answer.headers().contains_key("content-length")), (200, false));
    let mut spaces = String::new();
    for _ in 0..20 {
        shop.advance(Duration::from_secs(15)).await;
        spaces.push_str(std::str::from_utf8(&answer.chunk().await.unwrap().unwrap()).unwrap());
    }
    assert!(spaces.len() >= 20 && spaces.trim().is_empty(), "{spaces:?}");
    gate.open();
    let told = Told::read(answer).await;
    assert_eq!((told.broken, told.json()["content"][0]["text"].as_str()), (false, Some("satu dua")));
    assert_eq!(shop.sums(&told).await, ("ok".to_owned(), 25, 2, 27));
    shop.is_clean().await;
}

#[tokio::test]
async fn e16_32_mb_pass_33_mb_do_not_and_a_bomb_is_not_opened() {
    let shop = Shop::open().await;
    // To the server itself: what is refused early is read to its end there, so that the sender can hear why. nginx does the
    // same; the edge of the harness closes the connection.
    let caller = shop.caller_at(Slot::Blue, &shop.caller.key);
    let post = async |body: Vec<u8>, how: &'static str| {
        Told::read(caller.send(MESSAGES, body).header("content-encoding", how).send().await.unwrap()).await
    };
    let whole = with_picture(32 << 20);
    let told = post(whole.clone().into_bytes(), "identity").await;
    assert_eq!(told.status, 200, "{}", told.text);
    assert!(shop.maker().last().body.len() > whole.len(), "every byte of it, and our name for the customer");
    assert_eq!(shop.sums(&told).await, ("ok".to_owned(), 25, 5, 30));
    let told = post(with_picture(33 << 20).into_bytes(), "identity").await;
    assert_eq!(told.refusal(), (413, "request_too_large".to_owned()));

    let told = post(gzip(messages("halo").to_string().as_bytes()), "gzip").await;
    assert_eq!((told.status, shop.maker().last().header("content-encoding")), (200, None), "it goes on unpacked");
    let before = memory(&shop);
    let told = post(bomb(), "gzip").await;
    assert_eq!(told.refusal(), (413, "request_too_large".to_owned()), "{}", told.text);
    assert!(memory(&shop) < before + (100 << 20), "it was not unpacked as a whole");
    assert_eq!(shop.maker().paid_calls(), 2);
    shop.is_clean().await;
}

/// MB that the server has allocated and not given back, as it says itself.
async fn live_bytes(shop: &Shop) -> usize {
    let url = format!("{}/metrics", shop.listeners(Slot::Blue)[1]);
    let text = blance_testkit::plain_client().get(url).send().await.unwrap().text().await.unwrap();
    let line = text.lines().find(|line| line.starts_with("heap_live_bytes")).unwrap();
    line.split([' ', '.']).nth(1).unwrap().parse::<usize>().unwrap() >> 20
}

/// Bytes of memory that the server uses now.
fn memory(shop: &Shop) -> usize {
    let file = std::fs::read_to_string(format!("/proc/{}/status", shop.process(Slot::Blue))).unwrap();
    let line = file.lines().find(|line| line.starts_with("VmRSS")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() << 10
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e16_200_uploads_at_once_stay_in_the_budget_and_the_rest_is_told_to_come_back() {
    const BUDGET: usize = 128;
    let shop = Shop::with(async |stack, _| {
        stack.set("limits.body_budget_mb", json!(BUDGET)).await;
        stack.set("limits.running", json!(500)).await;
        stack.set("limits.per_minute", json!(10_000)).await;
    })
    .await;
    // Many customers: one alone may take only a part of the budget.
    let mut callers = Vec::new();
    for number in 0..20 {
        let person = shop.customer(&format!("orang{number}")).await;
        callers.push(shop.caller(&shop.db.key(&person.buyer).await));
    }
    let gate = Gate::new();
    shop.maker().always(Answer::text("satu").status_at(&gate));
    let (body, before) = (Bytes::from(with_picture(4 << 20)), memory(&shop));
    let send = |number: usize| {
        let request = callers[number % callers.len()].send(MESSAGES, body.clone());
        tokio::spawn(async move { Told::read(request.send().await.unwrap()).await })
    };
    let sent: Vec<_> = (0..200).map(send).collect();
    let mut most = 0;
    // The provider answers nobody, so every body that was taken stays in memory.
    eventually(PATIENCE * 2, || {
        most = most.max(memory(&shop));
        let is_quiet = sent.iter().filter(|one| one.is_finished()).count() + gate.arrived() == 200;
        async move { is_quiet }
    })
    .await;
    let live = live_bytes(&shop).await;
    gate.open();
    let (mut passed, mut busy) = (0, 0);
    for one in sent {
        let told = one.await.unwrap();
        if told.status == 200 {
            passed += 1;
        } else {
            assert_eq!(told.refusal(), (503, "busy".to_owned()), "{}", told.text);
            assert_eq!(told.header("retry-after"), Some("1"));
            busy += 1;
        }
    }
    let grown = most.saturating_sub(before) >> 20;
    println!(
        "200 uploads of 4 MB, budget {BUDGET} MB: {passed} passed, {busy} told to come back; {live} MB in use, {grown} MB more memory"
    );
    assert!((10..=BUDGET / 4).contains(&passed) && busy > 0, "{passed} passed, {busy} busy");
    assert!(grown < BUDGET * 3, "{grown} MB");
    assert!(live < BUDGET + 64, "{live} MB are in use for {BUDGET} MB of bodies");
    // Whoever comes back gets in.
    let begin = Instant::now();
    eventually(PATIENCE, || async { send(0).await.unwrap().status == 200 }).await;
    assert!(begin.elapsed() < Duration::from_secs(30));
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM requests WHERE cost > 26000000").await, 0);
    shop.is_clean().await;
}
