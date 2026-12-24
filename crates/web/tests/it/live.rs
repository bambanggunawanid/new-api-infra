//! Live updates: what an open page is told, when, and when no more.

use std::time::Duration;

use blance_money::{Micros, Usage};
use blance_shapes::{Code, Live};
use blance_store::ledger::{self, Ending, Settle};
use blance_store::refusals::{self, Refused};
use blance_testkit::{Browser, Look, TestKey, TestModel, eventually};
use blance_ui::check;
use blance_web::base::Pages;
use blance_web::live::{Pace, pages_at};

use crate::stage::{Plan, Stage};

/// The real addresses, and a stream whose times a test can wait for.
fn quick() -> Pages {
    let pace = Pace {
        beat: Duration::from_millis(300),
        longest: Duration::from_secs(3),
        between: Duration::from_millis(20),
        look: Duration::from_millis(50),
        reload: Duration::from_millis(100),
    };
    let slow = Pace { beat: Duration::from_secs(60), longest: Duration::from_secs(60), ..pace };
    blance_web::pages().join(pages_at("/test/live", pace)).join(pages_at("/test/slow", slow))
}

struct Shop {
    stage: Stage,
    key: TestKey,
    model: TestModel,
}

async fn shop() -> Shop {
    let stage = Plan { pages: quick, ..Plan::default() }.open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let key = stage.db.key_with(&budi, |new| (new.name, new.tile) = ("shop <b>".to_owned(), 3)).await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    let model = stage.db.model("example-large", provider).await;
    Shop { stage, key, model }
}

impl Shop {
    async fn settle(&self, request: blance_common::RequestId, tokens: u64) {
        let usage = Usage { output: tokens, ..Usage::default() };
        let settle = Settle { usage, ..Settle::new(request, Ending::Ok) };
        self.stage.db.write(move |tx| ledger::settle(tx, &settle)).await;
    }
}

#[tokio::test]
async fn a_request_is_told_from_its_hold_to_its_cost_with_the_parts_of_the_page() {
    let shop = shop().await;
    let agent = shop.stage.agent_of("budi").await;
    let mut ear = agent.listen("/test/slow").await;
    assert_eq!((ear.status, ear.headers["content-type"].to_str().unwrap()), (200, "text/event-stream; charset=utf-8"));
    assert_eq!(ear.headers["cache-control"], "no-store");
    let held = shop.stage.db.hold(&shop.key, &shop.model, 1_000).await;
    let row = ear.hear("admitted").await;
    assert!(row.contains("data-into=\"running\"") && row.contains("Waiting"), "{row}");
    assert!(row.contains("shop &lt;b&gt;") && !row.contains("<b>shop <b>"), "{row}");
    assert_eq!(check::fragment(&row), Vec::<String>::new());
    let id = shop.stage.db.one::<String>("SELECT public_id FROM requests").await;
    let balance = ear.hear("balance").await;
    assert!(balance.contains("id=\"held\"") && balance.contains("running request."), "{balance}");

    let progress =
        Live::Progress { request_id: id.parse().unwrap(), output_tokens: 120, cost_idr_micro: Micros::rupiah(120) };
    shop.stage.db.store.live().emit(shop.key.user, progress);
    let row = ear.hear("progress").await;
    assert!(row.contains("120 tokens so far") && row.contains(&format!("run-{id}")), "{row}");

    shop.settle(held.request, 300).await;
    let row = ear.hear("settled").await;
    assert!(row.contains(&format!("id=\"req-{id}\"")) && row.contains("data-into=\"finished\""), "{row}");
    assert!(row.contains("Rp\u{a0}300") && row.contains("Rp\u{a0}700 returned"), "{row}");
    let balance = ear.hear("balance").await;
    assert!(balance.contains("Rp\u{a0}49.700") && balance.contains("Nothing is running."), "{balance}");
}

#[tokio::test]
async fn a_page_that_missed_something_is_told_to_load_again() {
    let shop = shop().await;
    let agent = shop.stage.agent_of("budi").await;
    let before = shop.stage.db.store.now().get();
    shop.stage.db.later(Duration::from_secs(5));
    let after = shop.stage.db.store.now().get();
    shop.stage.db.request(&shop.key, &shop.model, 10).await;
    let mut ear = agent.listen(&format!("/test/slow?from={before}")).await;
    assert_eq!(ear.next().await.unwrap().0, "resync");
    shop.stage.db.later(Duration::from_secs(5));
    let now = shop.stage.db.store.now().get();
    let mut agent = agent;
    agent.headers.push(("last-event-id", now.to_string()));
    let mut ear = agent.listen(&format!("/test/live?from={after}")).await;
    assert_eq!(ear.next().await.unwrap().0, "beat", "a browser that comes back says what it heard last");
}

#[tokio::test]
async fn a_request_on_another_server_is_found_in_the_database() {
    let shop = shop().await;
    let mut ear = shop.stage.agent_of("budi").await.listen("/test/slow").await;
    let other = shop.stage.db.second();
    let held = other.hold(&shop.key, &shop.model, 1_000).await;
    ear.hear("admitted").await;
    let usage = Usage { output: 200, ..Usage::default() };
    let settle = Settle { usage, ..Settle::new(held.request, Ending::Ok) };
    other.write(move |tx| ledger::settle(tx, &settle)).await;
    assert!(ear.hear("settled").await.contains("Rp\u{a0}200"));
}

#[tokio::test]
async fn refused_requests_come_as_one_row_that_counts() {
    let shop = shop().await;
    let mut ear = shop.stage.agent_of("budi").await.listen("/test/slow").await;
    let refuse = || {
        let refused = Refused {
            user: shop.key.user,
            key: shop.key.row,
            key_id: shop.key.id,
            code: Code::ModelNotAllowed,
            http_status: 403,
            model: "example-large",
            request: blance_common::Id::random(),
            tokens: None,
            limit: None,
            needed: None,
            left: None,
        };
        refusals::count(&shop.stage.db.store, &refused);
    };
    refuse();
    let first = ear.hear("refused").await;
    refuse();
    let second = ear.hear("refused").await;
    assert!(second.contains("Refused 2\u{a0}times") || second.contains("Refused 2 times"), "{second}");
    let id = |row: &str| row.split('"').nth(1).unwrap().to_owned();
    assert_eq!(id(&first), id(&second), "the row stays the same");
}

#[tokio::test]
async fn a_page_that_knows_only_its_balance_is_loaded_again_after_requests() {
    let shop = shop().await;
    let agent = shop.stage.agent_of("budi").await;
    let mut ear = agent.listen("/test/slow?view=whole").await;
    shop.stage.db.request(&shop.key, &shop.model, 100).await;
    let mut heard = Vec::new();
    while !heard.iter().any(|name| name == "resync") {
        heard.push(ear.next().await.unwrap().0);
    }
    assert!(heard.iter().all(|name| ["balance", "key_state", "resync"].contains(&name.as_str())), "{heard:?}");
}

#[tokio::test]
async fn security_5_a_stream_ends_with_its_session_and_needs_one() {
    let shop = shop().await;
    let mut agent = shop.stage.agent_of("budi").await;
    let mut ear = agent.listen("/test/slow").await;
    assert_eq!(agent.listen("/app/live").await.status, 200);
    agent.get("/app").await;
    let old = agent.clone();
    let got = agent.send("/logout", &[]).await;
    assert_eq!(got.status, 303);
    ear.hear("resync").await; // The page loads itself and finds the sign-in page.
    assert!(ear.next().await.is_none());
    assert_eq!(old.listen("/app/live").await.status, 401);
}

#[tokio::test]
async fn security_5_three_streams_of_a_session_and_each_ends_by_time() {
    let shop = shop().await;
    let agent = shop.stage.agent_of("budi").await;
    let mut open = Vec::new();
    for _ in 0..3 {
        open.push(agent.listen("/test/live").await);
    }
    let full = agent.listen("/app/live").await;
    assert_eq!((full.status, full.headers["retry-after"].to_str().unwrap()), (429, "15"));
    let mut first = open.remove(0);
    assert_eq!(first.next().await.unwrap(), ("beat".to_owned(), "1".to_owned()));
    while let Some((name, _)) = first.next().await {
        assert!(["beat", "resync"].contains(&name.as_str()), "{name}");
    }
    drop(first);
    assert_eq!(agent.listen("/app/live").await.status, 200, "its place is free again");
}

#[tokio::test]
async fn a_stopping_server_sends_every_page_to_the_other_one() {
    let shop = shop().await;
    let agent = shop.stage.agent_of("budi").await;
    let mut ear = agent.listen("/test/slow").await;
    shop.stage.db.store.live().hang_up();
    ear.hear("resync").await;
    while ear.next().await.is_some() {}
    // A page that still lands here is not refused: a browser would give up. It looks at the page again and comes back.
    let mut again = agent.listen("/app/live").await;
    assert_eq!(
        (again.status, again.headers["content-type"].to_str().unwrap()),
        (200, "text/event-stream; charset=utf-8")
    );
    assert_eq!(again.next().await, Some(("resync".to_owned(), String::new())));
    assert_eq!(again.next().await, None);
}

/// PAR-044: spending shows at once.
#[tokio::test]
async fn e01_an_open_page_shows_the_hold_then_the_cost_and_what_somebody_typed_stays() {
    let Some(browser) = Browser::start().await else { return };
    let shop = shop().await;
    shop.stage.db.request(&shop.key, &shop.model, 10).await;
    let page = shop.stage.page(&browser, Look::desktop(), Some("budi")).await;
    shop.stage.db.later(Duration::from_secs(5));
    page.goto(&format!("{}/app", shop.stage.url)).await;
    // The page listens before anything happens: whatever came earlier would only make it load itself again.
    eventually(Duration::from_secs(5), || async { shop.stage.db.store.live().listeners() == 1 }).await;
    page.run("document.querySelector('main').dataset.old = 'yes'; 0").await;
    shop.stage.db.later(Duration::from_secs(1));
    let held = shop.stage.db.hold(&shop.key, &shop.model, 2_000).await;
    page.wait_for("#running .running-row").await;
    page.wait_for_text("#held", "is held by").await;
    assert_eq!(page.count("main[data-old]").await, 1, "this came as a part, and the page did not load itself again");
    shop.stage.picture(&page, "home-first-request").await;
    page.look(&Look::desktop()).await;
    shop.settle(held.request, 700).await;
    page.wait_for_text("#finished li", "Rp\u{a0}700").await;
    page.wait_for_text("#hero-number", "Rp\u{a0}49.290").await;
    // Whoever has the page read aloud hears the same amount.
    page.wait_for_text(".credit", "Rp\u{a0}49.290").await;
    page.wait_until_gone("#running .running-row").await;

    // Another tab pauses the key while somebody chooses here.
    page.goto(&format!("{}/app/keys/{}/raise", shop.stage.url, shop.key.id)).await;
    page.goto(&format!("{}/app/keys?key=", shop.stage.url)).await;
    let mut other = shop.stage.agent_of("budi").await;
    let address = format!("/app/keys/{}", shop.key.id);
    other.get(&address).await;
    let got = other.send(&format!("{address}/pause"), &[]).await;
    assert_eq!(got.status, 303);
    page.wait_for_text(".key-row .state", "Paused by you").await;
    page.assert_clean().await;
}

#[tokio::test]
async fn e34_signing_out_in_another_tab_leads_an_open_page_to_the_sign_in() {
    let Some(browser) = Browser::start().await else { return };
    let shop = shop().await;
    let page = shop.stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app", shop.stage.url)).await;
    page.wait_for("[data-find]").await;
    // The stream has to be open before the session ends.
    let opened = || shop.stage.db.store.live().listeners();
    eventually(Duration::from_secs(5), || async { opened() == 1 }).await;
    let ended = "UPDATE sessions SET ended_at = 1, end_reason = 'signed_out'";
    shop.stage.db.sql(ended).await;
    shop.stage
        .db
        .write(|tx| {
            let id: String = tx.query_row("SELECT id FROM sessions", (), |r| r.get(0))?;
            blance_store::signals::send(tx, &blance_store::signals::Stop::Session(id))
        })
        .await;
    page.wait_for_url("/login").await;
}
