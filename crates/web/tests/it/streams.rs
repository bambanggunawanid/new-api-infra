//! The live updates of open pages in a real browser: how many streams a browser keeps, and what is never taken away.

use blance_testkit::{Browser, Look};

use crate::money_browser::{paid, started};
use crate::stage::Stage;

/// Browsers keep pages that were left for the button Back. A session has three streams: if those pages kept theirs, the
/// fourth page would get none, and a payment page would never change.
#[tokio::test]
async fn a_page_that_was_left_keeps_no_stream_and_the_fourth_one_still_hears_everything() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    for path in ["/app/build", "/app/account/telegram", "/app/money?days=30", "/app/build?lang=node"] {
        page.goto(&format!("{}{path}", stage.url)).await;
    }
    let id = started(&page, &stage).await;
    paid(&stage, id).await;
    page.wait_for_text("h1", "is in your balance.").await;
    // Back: the page that the browser kept opens its stream again.
    page.run("history.back()").await;
    page.wait_for("form.pay").await;
    page.wait_for_text("#balance", "100.000").await;
    page.assert_clean().await;
}

/// The code for Telegram exists once. Something else that happens must not take it off the page, and the claim must.
#[tokio::test]
async fn the_link_for_telegram_stays_until_somebody_pressed_connect() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
    let id = stage.db.order(&budi).await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/account/telegram", stage.url)).await;
    page.click(".account-task form .button").await;
    page.wait_for("svg.qr").await;
    page.run(
        "window.looked = 0; const send = XMLHttpRequest.prototype.send; XMLHttpRequest.prototype.send = \
              function (...all) { this.addEventListener('loadend', () => setTimeout(() => window.looked++)); \
              return send.apply(this, all); }; 0",
    )
    .await;
    // The customer cancels an old payment on the phone.
    let mut phone = stage.agent_of("budi").await;
    phone.get(&format!("/app/money/{id}")).await;
    assert_eq!(phone.send(&format!("/app/money/{id}/cancel"), &[]).await.status, 303);
    page.run("new Promise(done => { const wait = () => window.looked ? done(0) : setTimeout(wait, 20); wait(); })")
        .await;
    assert_eq!(page.count("svg.qr").await, 1, "the only copy of the link is gone");
    let code = page.attribute(".steps a", "href").await.unwrap().rsplit('=').next().unwrap().to_owned();
    let (name, username) = ("Budi".to_owned(), Some("budi_k".to_owned()));
    let claim = blance_shapes::LinkClaim { code, telegram_user_id: 77, name, username, language: "en".to_owned() };
    stage.accounts.claim_telegram(claim).await.unwrap();
    page.wait_for_text("h1", "“Budi” wants to connect.").await;
    page.assert_clean().await;
}
