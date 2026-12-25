//! Money in a real browser: payments that change while their page is open, the keyboard alone, and no scripts.

use std::time::Duration;

use blance_accounts::Role;
use blance_common::OrderId;
use blance_money::Micros;
use blance_testkit::pay::Operation;
use blance_testkit::{Browser, Fault, Look, Page};

use crate::stage::Stage;

/// Starts a payment from the page Money, with what is chosen there.
pub async fn started(page: &Page, stage: &Stage) -> OrderId {
    page.goto(&format!("{}/app/money", stage.url)).await;
    page.click(".pay-sum .button").await;
    page.wait_for("svg.qr").await;
    page.url().await.rsplit('/').next().unwrap().parse().unwrap()
}

/// The customer pays, and the provider tells us.
pub async fn paid(stage: &Stage, id: OrderId) {
    stage.tripay.pay(id.as_str());
    stage.tripay.callback(id.as_str()).send().await;
}

async fn open(browser: &Browser) -> (Stage, Page) {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let page = stage.page(browser, Look::desktop(), Some("budi")).await;
    (stage, page)
}

/// The end of the time is a reason to look once, not once a second.
#[tokio::test]
async fn a_payment_whose_time_ends_while_the_page_is_open_is_loaded_once() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    let id = started(&page, &stage).await;
    // Three seconds before the end. The clock of the tests stands still, the one of the browser goes on.
    stage.db.later(Duration::from_secs(3_600 - 3));
    page.goto(&format!("{}/app/money/{id}", stage.url)).await;
    let count = "window.asked = 0; const open = XMLHttpRequest.prototype.open; XMLHttpRequest.prototype.open = \
         function (...all) { window.asked++; return open.apply(this, all); }; 0";
    page.run(count).await;
    stage.db.later(Duration::from_secs(10));
    page.wait_for_text("h1", "The time to pay ran out.").await;
    assert_eq!((page.count("svg.qr").await, page.count("[data-until]").await), (0, 0));
    // Four more seconds of the clock in the page.
    page.run("new Promise(done => setTimeout(() => done(0), 4000))").await;
    assert!(page.run("window.asked").await.as_i64().unwrap() <= 2, "the page asks again and again");
    // The last look at the provider comes five minutes later, and the open page tells it.
    stage.db.later(Duration::from_secs(400));
    stage.web.pay.poll_due().await;
    page.wait_for_text(".pay-facts", "Expired").await;
    page.assert_clean().await;
}

/// The code is stored, and nobody has to wait until the provider says that nothing was paid yet.
#[tokio::test]
async fn the_code_to_scan_comes_although_the_provider_is_slow() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    stage.tripay.always(Operation::Read, Fault::Slow(Duration::from_secs(20)));
    // `started` waits ten seconds at most, less than the provider takes.
    started(&page, &stage).await;
}

#[tokio::test]
async fn a_credited_payment_that_is_taken_back_changes_the_open_page() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    let owner = stage.db.operator("ayu", Role::Owner).await;
    let id = started(&page, &stage).await;
    paid(&stage, id).await;
    page.wait_for_text("h1", "is in your balance.").await;
    let (part, none) = (Micros::rupiah(30_000), Micros::ZERO);
    stage.web.pay.reverse(id, part, none, "sent back", &owner.visit, owner.step_up(), "once-take-1").await.unwrap();
    page.wait_for_text("h1", "was taken back.").await;
    page.wait_for_text("#balance", "70.000").await;
    page.assert_clean().await;
}

/// Back after paying: the page that the browser kept shows the new balance and has a new form.
#[tokio::test]
async fn the_button_back_after_paying_shows_the_new_balance_and_pays_nothing_twice() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    page.click(".pay-sum .button").await;
    page.wait_for("svg.qr").await;
    let id: OrderId = page.url().await.rsplit('/').next().unwrap().parse().unwrap();
    paid(&stage, id).await;
    page.wait_for_text("h1", "is in your balance.").await;
    page.run("history.back()").await;
    page.wait_for("form.pay").await;
    page.wait_for_text("#balance", "100.000").await;
    // Paying again is a wish of its own.
    page.click(".pay-sum .button").await;
    page.wait_for("svg.qr").await;
    assert!(!page.url().await.ends_with(id.as_str()));
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM orders").await, 2);
    page.assert_clean().await;
}

/// What somebody types is not taken away by something that happens elsewhere.
#[tokio::test]
async fn an_amount_that_is_being_typed_stays_when_a_payment_arrives() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, other) = open(&browser).await;
    let id = started(&other, &stage).await;
    let page = other.another(Look::desktop()).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    page.click("details.another summary").await;
    page.fill("[name=own]", "325000").await;
    page.wait_for("#own-picture svg").await;
    paid(&stage, id).await;
    page.wait_for_text("#balance", "100.000").await;
    page.wait_for("#newer").await;
    assert_eq!(page.run("document.querySelector('[name=own]').value").await, "325.000");
    page.assert_clean().await;
}

/// From the menu to the paid code with the keyboard alone. Tab passes the field for another amount.
#[tokio::test]
async fn money_can_be_paid_with_the_keyboard_alone() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    let at = "(() => { const a = document.activeElement; return a.name || (a.innerText || '').trim(); })()";
    let mut passed = Vec::new();
    for _ in 0..40 {
        page.press("Tab").await;
        let now = page.run(at).await.as_str().unwrap_or_default().to_owned();
        passed.push(now.clone());
        if now.starts_with("Pay") {
            break;
        }
    }
    assert!(passed.iter().any(|name| name == "own"), "{passed:?}");
    assert_eq!(page.run("document.querySelector('[name=amount]:checked').value").await, "100000", "{passed:?}");
    page.press("Enter").await;
    page.wait_for("svg.qr").await;
    assert_eq!(stage.db.one::<i64>("SELECT rupiah FROM orders").await, 100_000);
    page.assert_clean().await;
}

/// PAR-080: a sum only for an amount that can be paid.
#[tokio::test]
async fn nothing_is_promised_for_an_amount_that_cannot_be_paid() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    let seen = "(() => { const shown = q => { const e = document.querySelector(q); return !!e && e.checkVisibility(); }; \
                return [shown('.pay-sum dl'), shown('.own-limits'), document.querySelector('.pay-sum .button').innerText].join('|'); })()";
    let seen = async || page.run(seen).await.as_str().unwrap().replace('\u{a0}', " ");
    assert_eq!(seen().await, "true|false|Pay Rp 100.000 with QRIS");
    page.type_text("[name=own]", "5000").await;
    assert_eq!(seen().await, "false|true|Pay with QRIS");
    page.type_text("[name=own]", "0").await;
    assert_eq!(seen().await, "true|false|Pay Rp 50.000 with QRIS");
    // An amount of the list again: the typed one is gone.
    page.click(".amount:first-child").await;
    assert_eq!(page.run("document.querySelector('[name=own]').value").await, "");
    assert_eq!(seen().await, "true|false|Pay Rp 50.000 with QRIS");
    page.assert_clean().await;
}

/// The button for a cap of one's own names the cap while it is typed, and has words again when the field is empty.
#[tokio::test]
async fn the_button_that_raises_a_cap_follows_what_is_typed() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app/keys", stage.url)).await;
    let button = async || page.text(".raise .button").await.replace('\u{a0}', " ");
    page.type_text(".raise-own [name=own]", "325000").await;
    assert_eq!(button().await, "Raise the cap to Rp 325.000");
    for _ in 0..7 {
        page.press("Backspace").await;
    }
    assert_eq!(button().await, "Raise the cap to this amount");
    page.assert_clean().await;
}

/// Without scripts the typed amount and the chosen one stand side by side, and the page asks which one counts.
#[tokio::test]
async fn an_amount_can_be_typed_without_scripts() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    page.look(&Look::phone().without_script()).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    page.type_text("[name=own]", "325000").await;
    page.click(".pay-sum .button").await;
    page.wait_for("#own-error").await;
    page.click(".pay-sum .button").await;
    page.wait_for_text("h1", "Pay Rp\u{a0}325.000 with QRIS.").await;
}

/// The only button that matters is on the first screen, on a phone too.
#[tokio::test]
async fn the_way_to_the_page_of_the_provider_is_on_the_first_screen() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, page) = open(&browser).await;
    let mut agent = stage.agent_of("budi").await;
    for amount in ["20000", "250000", "5000000"] {
        agent.get("/app/money").await;
        let form = [("amount", "own"), ("own", amount), ("method", "DANA")];
        let to = agent.send("/app/money", &form).await.leads_to().to_owned();
        for (look, most) in [(Look::phone(), 780.0), (Look::size(1_360, 860), 860.0)] {
            page.look(&look).await;
            page.goto(&format!("{}{to}", stage.url)).await;
            let foot = page.run("document.querySelector('.pay-door .button').getBoundingClientRect().bottom").await;
            assert!(foot.as_f64().unwrap() < most, "{amount} at {} px: {foot}", look.width);
        }
        agent.get(&to).await;
        agent.send(&format!("{to}/cancel"), &[]).await;
    }
}
