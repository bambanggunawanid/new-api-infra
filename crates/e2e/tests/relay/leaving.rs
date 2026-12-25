//! Customers who leave: how long the provider goes on, and what they pay (E15).

use std::time::{Duration, Instant};

use blance_common::{Id, Req};
use blance_e2e::{PATIENCE, Slot, id_of, messages, read_until, streamed};
use blance_testkit::{Answer, End, Gate};
use serde_json::Value;

use crate::{CHAT, MESSAGES, RP, Shop, formats};

/// What is promised. A busy machine may take longer now and then, so the best of a few tries counts.
const PROMISED: Duration = Duration::from_secs(1);
const TRIES: usize = 5;
/// What no try may take.
const SOON: Duration = Duration::from_secs(3);

#[tokio::test]
async fn e15_an_anthropic_stream_is_closed_at_the_provider_within_a_second_and_what_arrived_is_paid() {
    let shop = Shop::open().await;
    // Without the edge in between, which would only add its own time.
    let caller = shop.caller_at(Slot::Blue, &shop.caller.key);
    for (what, answer, word) in [
        ("in the middle of the text", Answer::text("satu dua tiga empat lima"), "satu"),
        ("while it thinks", Answer::text("satu").think(400), "content_block_start"),
        ("right after the beginning", Answer::text("satu dua tiga"), "message_start"),
    ] {
        let mut times = Vec::new();
        while times.last().is_none_or(|time| *time > PROMISED) && times.len() < TRIES {
            shop.maker().next(answer.clone().hang_after(4));
            let mut answer = caller.post(MESSAGES, &streamed(messages("halo"))).send().await.unwrap();
            read_until(&mut answer, word).await;
            let id = id_of(&answer);
            let call = shop.maker().last();
            let begin = Instant::now();
            drop(answer);
            assert_eq!(call.ended_within(SOON).await, End::ClientLeft, "{what}");
            times.push(begin.elapsed());
            let row = shop.row(id).await;
            assert_eq!((row.state.as_str(), row.input), ("left", 25), "{what}: {row:?}");
            assert!(row.cost >= RP(25) && row.cost < RP(100), "{what}: {row:?}");
        }
        println!("{what}: the provider was let go {times:.0?} after the customer had left");
        assert!(times.last().is_some_and(|time| *time <= PROMISED), "{what}: {times:?}");
    }
    shop.is_clean().await;
}

/// Asks and leaves while the provider has not said a word.
async fn leaves_early(shop: &Shop, path: &str, body: &Value, answer: Answer) -> (Id<Req>, Gate) {
    let gate = Gate::new();
    shop.maker().next(answer.status_at(&gate));
    let sent = tokio::spawn(shop.caller.post(path, body).send());
    gate.reached().await;
    sent.abort();
    let _ = sent.await;
    let id = shop.db.one::<String>("SELECT public_id FROM requests ORDER BY id DESC LIMIT 1").await;
    (id.parse().unwrap(), gate)
}

#[tokio::test]
async fn e15_where_the_numbers_come_last_they_are_waited_for_and_after_60_seconds_nobody_waits() {
    let shop = Shop::open().await;
    let [native, chat, responses] = formats();
    let blind = [
        native.clone(),
        chat.clone(),
        (chat.0, streamed(chat.1)),
        responses.clone(),
        (responses.0, streamed(responses.1)),
        (native.0, streamed(native.1)),
    ];
    for (path, body) in blind {
        let (id, gate) = leaves_early(&shop, path, &body, Answer::text("satu dua tiga empat lima")).await;
        assert_eq!(shop.maker().last().end(), End::Running, "{path}: the provider goes on");
        gate.open();
        let row = shop.row(id).await;
        // A short answer can be faster than the news that nobody is there. The charge is the same.
        assert!(["left", "ok"].contains(&row.state.as_str()), "{path}: {row:?}");
        if path != MESSAGES || body["stream"] != true {
            assert_eq!((row.input, row.output, row.cost, row.estimated), (25, 5, RP(30), false), "{path}: {row:?}");
        }

        // The answer never comes. The minute begins when the server notices that nobody is there any more.
        let (id, _gate) = leaves_early(&shop, path, &body, Answer::text("satu dua")).await;
        let call = shop.maker().last();
        let mut waited = 0;
        while tokio::time::timeout(Duration::from_millis(100), call.ended()).await.is_err() {
            assert!(waited < 80, "{path}: nobody waits longer than 60 seconds");
            shop.advance(Duration::from_secs(10)).await;
            waited += 10;
        }
        assert_eq!(call.end(), End::ClientLeft, "{path}");
        assert!(waited >= 50, "{path}: the numbers were waited for only {waited} seconds");
        let row = shop.row(id).await;
        assert_eq!((row.state.as_str(), row.estimated), ("left", true), "{path}: {row:?}");
        assert!(row.input >= 1 && row.cost >= RP(1) && row.cost <= row.hold_first, "{path}: {row:?}");
    }
    shop.is_clean().await;
}

#[tokio::test]
async fn e15_a_chat_stream_that_is_left_in_the_middle_is_paid_with_the_provider_s_own_numbers() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker().next(Answer::text("satu dua tiga empat lima").gate_after(3, &gate));
    let body = streamed(formats()[1].1.clone());
    let mut answer = shop.caller.post(CHAT, &body).send().await.unwrap();
    read_until(&mut answer, "satu").await;
    let id = id_of(&answer);
    let call = shop.maker().last();
    drop(answer);
    // An Anthropic stream would be closed within a second. This one is not, because its numbers stand at the end.
    let is_closed = tokio::time::timeout(Duration::from_millis(1_500), call.ended()).await.is_ok();
    assert!(!is_closed && call.end() == End::Running);
    gate.open();
    assert_eq!(call.ended_within(PATIENCE).await, End::Complete);
    let row = shop.row(id).await;
    assert_eq!((row.sums(), row.estimated), (("left", 25, 5, 30), false), "{row:?}");
    shop.is_clean().await;
}

#[tokio::test]
async fn e15_before_the_first_event_of_an_anthropic_stream_only_the_size_of_the_input_is_waited_for() {
    let shop = Shop::open().await;
    let body = streamed(messages("halo"));
    let (id, gate) = leaves_early(&shop, MESSAGES, &body, Answer::text("satu dua tiga").hang_after(1)).await;
    let call = shop.maker().last();
    let is_closed = tokio::time::timeout(Duration::from_millis(1_500), call.ended()).await.is_ok();
    assert!(!is_closed, "nothing is known yet, so the provider goes on");
    // The first event says how much input it was. More is not needed, and the rest would never come.
    gate.open();
    assert_eq!(call.ended_within(SOON).await, End::ClientLeft);
    let row = shop.row(id).await;
    assert_eq!((row.state.as_str(), row.input), ("left", 25), "{row:?}");
    assert!(row.cost >= RP(25) && row.cost < RP(100), "{row:?}");
    shop.is_clean().await;
}
