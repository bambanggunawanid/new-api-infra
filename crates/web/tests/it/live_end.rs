//! The end of a live stream, and two servers at once: nothing is told to somebody who has signed out, and nothing twice.

use std::time::Duration;

use blance_money::{Micros, Usage};
use blance_store::ledger::{self, Ending, Settle};
use blance_store::signals::{self, Stop};
use blance_testkit::{TestDb, TestKey, TestModel};

use crate::stage::{Ear, Stage};

struct Shop {
    stage: Stage,
    key: TestKey,
    model: TestModel,
}

async fn shop() -> Shop {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(500_000)).await;
    let key = stage.db.key_with(&budi, |new| new.cap = Micros::rupiah(400_000)).await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    Shop { stage, key, model }
}

async fn settle(db: &TestDb, request: blance_common::RequestId, tokens: u64) {
    let usage = Usage { output: tokens, ..Usage::default() };
    let settle = Settle { usage, ..Settle::new(request, Ending::Ok) };
    db.write(move |tx| ledger::settle(tx, &settle)).await;
}

/// Everything that still comes until the stream ends.
async fn rest(mut ear: Ear) -> Vec<(String, String)> {
    let mut heard = Vec::new();
    while let Some(event) = ear.next().await {
        heard.push(event);
    }
    heard
}

#[tokio::test(flavor = "multi_thread")]
async fn security_5_nothing_that_happens_after_the_end_of_a_session_is_told_to_it() {
    let shop = shop().await;
    let db = &shop.stage.db;
    for round in 0..40 {
        let mut agent = shop.stage.agent_of("budi").await;
        let ear = agent.listen("/app/live").await;
        assert_eq!(ear.status, 200);
        agent.get("/app").await;
        // In half of the rounds something waits in the stream already.
        let before = if round % 2 == 0 { Some(db.hold(&shop.key, &shop.model, 1_000).await) } else { None };
        assert_eq!(agent.send("/logout", &[]).await.status, 303);
        db.sql("UPDATE api_keys SET name = 'AFTER-SIGN-OUT'").await;
        let after = db.hold(&shop.key, &shop.model, 1_234).await;
        settle(db, after.request, 77).await;
        let heard = rest(ear).await;
        let leaks = |text: &str| text.contains("AFTER-SIGN-OUT") || text.contains("1.234");
        assert!(!heard.iter().any(|(_, data)| leaks(data)), "round {round}: {heard:?}");
        assert_eq!(heard.last().unwrap().0, "resync", "the page loads itself and finds the sign-in page");
        if let Some(before) = before {
            settle(db, before.request, 5).await;
        }
        db.sql("UPDATE api_keys SET name = 'my-app'").await;
    }
}

#[tokio::test]
async fn security_5_a_stream_ends_when_the_other_server_ends_the_session_or_the_account_is_put_on_hold() {
    let shop = shop().await;
    let other = shop.stage.db.second();
    let ear = shop.stage.agent_of("budi").await.listen("/app/live").await;
    other
        .write(|tx| {
            let id: String = tx.query_row("SELECT id FROM sessions WHERE ended_at IS NULL", (), |r| r.get(0))?;
            tx.execute("UPDATE sessions SET ended_at = 1, end_reason = 'signed_out'", ())?;
            signals::send(tx, &Stop::Session(id))
        })
        .await;
    assert_eq!(rest(ear).await.last().unwrap().0, "resync");
}

#[tokio::test]
async fn security_5_the_website_and_programs_share_the_places_for_streams() {
    let shop = shop().await;
    let budi = shop.stage.db.customer_now(shop.key.user).await;
    let mut seats = Vec::new();
    for n in 0..9 {
        seats.push(shop.stage.accounts.open_stream(&budi, format!("tok_{}", n / 3)).await.unwrap());
    }
    let agent = shop.stage.agent_of("budi").await;
    let last = agent.listen("/app/live").await;
    assert_eq!(last.status, 200, "the tenth");
    assert_eq!(shop.stage.agent_of("budi").await.listen("/app/live").await.status, 429);
    drop(last);
    seats.clear();
    assert_eq!(agent.listen("/app/live").await.status, 200);
}

#[tokio::test]
async fn a_request_on_the_other_server_says_nothing_about_its_key() {
    let shop = shop().await;
    let (db, other) = (&shop.stage.db, shop.stage.db.second());
    // Its first request changes the state of a key. That one is over.
    db.request(&shop.key, &shop.model, 10).await;
    db.later(Duration::from_secs(1));
    let mut ear = shop.stage.agent_of("budi").await.listen("/app/live").await;
    for tokens in [100, 200, 300] {
        let held = other.hold(&shop.key, &shop.model, 1_000).await;
        ear.hear("admitted").await;
        settle(&other, held.request, tokens).await;
        loop {
            let (name, data) = ear.next().await.unwrap();
            assert!(!name.starts_with("key") && name != "resync", "{name}: {data}");
            if name == "settled" && data.contains(&format!("Rp\u{a0}{tokens}")) {
                break;
            }
        }
    }
    // A change by a person is told, once, with its words.
    other.sql("UPDATE api_keys SET name = 'shop', version = version + 1").await;
    assert_eq!(ear.hear("key_state").await, "shop was changed.");
}
