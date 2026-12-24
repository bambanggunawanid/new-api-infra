//! Money: adding credit, one payment from its code to its receipt, top-up codes, the books.

use std::time::Duration;

use blance_accounts::Role;
use blance_common::OrderId;
use blance_money::Micros;
use blance_pay::NewCodes;
use blance_testkit::{Browser, Look, eventually};

use crate::stage::{Agent, Got, Plan, Stage};

const QRIS: [(&str, &str); 2] = [("amount", "100000"), ("method", "QRIS")];

/// Starts a payment and opens its page.
async fn started(agent: &mut Agent, fields: &[(&str, &str)]) -> (OrderId, Got) {
    agent.get("/app/money").await;
    let got = agent.send("/app/money", fields).await;
    let id = got.leads_to().strip_prefix("/app/money/").unwrap().parse().unwrap();
    (id, agent.follow(got).await)
}

/// The customer pays, and the provider tells us.
async fn paid(stage: &Stage, id: OrderId) {
    stage.tripay.pay(id.as_str());
    stage.tripay.callback(id.as_str()).send().await;
}

#[tokio::test]
async fn the_page_has_what_waits_the_ways_to_pay_and_books_that_add_up() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let page = agent.get("/app/money").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Rp\u{a0}50.000 is not paid yet.");
    assert_eq!(page.count("details.another"), 1, "the form is folded while a payment waits (PAR-086)");
    let words = page.words();
    for text in ["17 to 23\u{a0}Dec", "QRIS payment", "Balance now", "Any amount from", "BNI", "ShopeePay"] {
        assert!(words.contains(text), "{text}");
    }
    assert!(!words.contains("USDT"), "crypto is not even mentioned in Indonesia (PAR-240)");
    // The last line of the books is the balance.
    assert!(page.text(".statement tfoot td.num").ends_with("202.268"));
    let last = page.text(".statement tbody tr:last-child td:last-child");
    assert_eq!(last, "Rp\u{a0}202.268");
    let month = agent.get("/app/money?days=30").await;
    month.keeps_the_rules();
    assert!(month.count(".statement tbody tr") > page.count(".statement tbody tr"));
    // An amount from a link, and one while it is typed.
    let page = agent.get("/app/money?amount=250000").await;
    assert_eq!(page.attr("input[name=amount][checked]", "value").as_deref(), Some("250000"));
    let page = agent.get("/app/money?amount=75000").await;
    assert_eq!(page.attr("input[name=own]", "value").as_deref(), Some("75.000"));
    assert!(page.text("#own-promise").contains("75.000"));
    assert_eq!(agent.get("/app/money?amount=5").await.count("#own-picture svg"), 0);
    assert_eq!(agent.get("/app/money?amount=x&days=y&cursor=z").await.status, 200);
}

/// PAR-084, and PAR-092: the statement names the payment and leads to it.
/// E01, E02, E21: from the amount to the credit, without a script.
#[tokio::test]
async fn e21_a_payment_by_qris_shows_its_code_and_becomes_credit_once() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let (id, page) = started(&mut agent, &QRIS).await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Pay Rp\u{a0}100.000 with QRIS.");
    assert_eq!((page.count("svg.qr"), page.count(".steps li")), (1, 3));
    assert!(page.attr("body", "data-live").unwrap().starts_with("/app/live?view=parts&from="));
    assert!(page.attr(".pay-time b", "data-until").is_some());
    let own = format!("/app/money/{id}");
    assert_eq!(page.attr(".pay-now a.button[href^='/app/money/']", "href").as_ref(), Some(&own), "Check again");
    assert_eq!(page.count(&format!("form[action='{own}/cancel']")), 1);
    let waiting = agent.get("/app/money").await;
    assert_eq!(waiting.text("h1"), "Rp\u{a0}100.000 is not paid yet.");

    stage.tripay.pay(id.as_str());
    stage.tripay.callback(id.as_str()).send_at_once(64).await;
    let page = agent.get(&format!("/app/money/{id}")).await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Rp\u{a0}100.000 is in your balance.");
    assert_eq!(page.text("#balance"), "Rp\u{a0}100.000");
    let receipt = page.text(".pay-facts");
    for text in ["budi@example.com", "Example 1", id.as_str(), "QRIS", "Credit addedRp\u{a0}100.000"] {
        assert!(receipt.contains(text), "{text} in {receipt}");
    }
    let rows: i64 = stage.db.one(format!("SELECT count(*) FROM ledger WHERE user_id = {}", budi.user.0)).await;
    assert_eq!(rows, 1);
    let money = agent.get("/app/money").await;
    let line = money.text(".statement tbody tr:last-child");
    assert!(line.contains("QRIS payment") && line.contains("+\u{a0}Rp\u{a0}100.000"), "{line}");
    assert_eq!(money.attr(".statement a", "href"), Some(format!("/app/money/{id}")));
}

#[tokio::test]
async fn a_bank_transfer_has_a_number_and_a_wallet_its_own_page() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let (_, page) = started(&mut agent, &[("amount", "own"), ("own", "Rp 75.000"), ("method", "BNIVA")]).await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Pay Rp\u{a0}75.000 with BNI.");
    assert!(page.text("#pay-number").len() >= 10 && page.count("svg.qr") == 0);
    let (_, page) = started(&mut agent, &[("amount", "50000"), ("method", "SHOPEEPAY")]).await;
    page.keeps_the_rules();
    assert_eq!(page.text(".pay-door .button"), "Open the payment page");
    assert_eq!(page.attr(".pay-door .button", "rel").as_deref(), Some("noreferrer"));
}

/// PAR-082, tables 4.8: every mistake has its sentence, at its field, and the form keeps what was typed.
#[tokio::test]
async fn par_082_every_mistake_has_its_own_sentence_at_its_field() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    for (fields, place, says) in [
        (vec![("amount", "own"), ("own", "5.000")], "#own-error", "The smallest amount is Rp\u{a0}20.000."),
        (vec![("amount", "own"), ("own", "9000000")], "#own-error", "The largest amount is Rp\u{a0}5.000.000."),
        (vec![("amount", "own"), ("own", "")], "#own-error", "Enter a whole rupiah amount."),
        (vec![("amount", "own"), ("own", "99999999999999999999")], "#own-error", "The largest amount is"),
        (vec![("amount", "100000"), ("method", "")], "#method-error", "Choose a bank, QRIS or an e-wallet."),
        (vec![("amount", "100000"), ("method", "NONE")], "#method-error", "This way of paying is not available"),
        (vec![("amount", "100000"), ("method", "CRYPTO")], ".pay-problem", "Crypto payment is not available"),
        (vec![("amount", "100000"), ("method", "OVO")], "#phone-error", "Enter the phone number"),
        (vec![("amount", "100000"), ("method", "OVO"), ("phone", "12")], "#phone-error", "Enter a valid phone number"),
    ] {
        agent.get("/app/money").await;
        let got = agent.send("/app/money", &fields).await;
        assert_eq!(got.status, 422, "{fields:?}");
        assert!(got.text(place).starts_with(says), "{fields:?}: {:?} in {}", got.text(place), got.text(".pay"));
        got.keeps_the_rules();
        for (name, value) in fields.iter().filter(|(name, value)| *name == "own" && !value.is_empty()) {
            assert_eq!(got.attr(&format!("input[name={name}]"), "value").as_deref(), Some(*value));
        }
    }
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM orders").await, 0);
    stage.tripay.always(blance_testkit::pay::Operation::Create, blance_testkit::Fault::Status(500, String::new()));
    agent.get("/app/money").await;
    let got = agent.send("/app/money", &QRIS).await;
    assert_eq!(got.status, 503);
    assert!(got.text(".pay-problem").contains("Nothing was charged."));
    let state: String = stage.db.one("SELECT state FROM orders").await;
    assert_eq!(state, "failed", "a start that failed leaves its trace (PAR-194)");
}

#[tokio::test]
async fn one_form_makes_one_payment_and_three_may_wait() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    agent.get("/app/money").await;
    let form = agent.form("/app/money", &QRIS);
    let first = agent.post("/app/money", &form).await.leads_to().to_owned();
    assert_eq!(agent.post("/app/money", &form).await.leads_to(), first, "a double click (PAR-081)");
    let other = form.replace("100000", "250000");
    let got = agent.post("/app/money", &other).await;
    assert!(got.text(".pay-problem").starts_with("This form was already used."), "{}", got.words());
    for _ in 0..2 {
        started(&mut agent, &QRIS).await;
    }
    let page = agent.get("/app/money").await;
    page.keeps_the_rules();
    assert!(page.text("h1").starts_with("3 payments are not paid yet,"), "{}", page.text("h1"));
    assert_eq!(page.count("form.pay"), 0);
    agent.get(&first).await;
    let got = agent.send(&format!("{first}/cancel"), &[]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash"), "The payment of Rp\u{a0}100.000 is cancelled.");
    assert_eq!(page.count("form.pay"), 1);
}

/// PAR-083: cancelled ones count too, and the sentence says so.
#[tokio::test]
async fn par_083_the_daily_limit_names_what_is_left() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    let large = [("amount", "own"), ("own", "4900000"), ("method", "QRIS")];
    for _ in 0..2 {
        let (id, _) = started(&mut agent, &large).await;
        agent.send(&format!("/app/money/{id}/cancel"), &[]).await;
    }
    let page = agent.get("/app/money").await;
    assert!(page.words().contains("You can add Rp\u{a0}200.000 more in these 24 hours, of Rp\u{a0}10.000.000."));
    let got = agent.send("/app/money", &[("amount", "250000"), ("method", "QRIS")]).await;
    assert!(got.text("#amount-error").contains("You can add up to Rp\u{a0}200.000 now."), "{}", got.words());
    started(&mut agent, &[("amount", "own"), ("own", "190000"), ("method", "QRIS")]).await;
    let page = agent.get("/app/money").await;
    page.keeps_the_rules();
    assert_eq!(page.text(".waiting ~ .pay-shut a"), "Contact us for a larger amount");
    let says = page.text(".pay-shut");
    // The two cancelled ones stop counting a quarter of an hour after their pages end.
    assert!(says.starts_with("You can add credit again today at"), "{says}");
    assert!(says.contains("Rp\u{a0}10.000.000 is the most that can be added in 24 hours."), "{says}");
}

/// PAR-079: word for word, with the box; version, time and country are stored.
/// E26: only where it is allowed, only with the notice, and the notice is stored.
#[tokio::test]
async fn e26_crypto_needs_the_country_and_the_notice() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    agent.headers.push(("cf-ipcountry", "SG".to_owned()));
    let page = agent.get("/app/money").await;
    page.keeps_the_rules();
    let said: Vec<&str> = blance_pay::CRYPTO_NOTICE.split_whitespace().collect();
    let shown = page.text(".crypto-notice ul");
    assert_eq!(shown, said.join(" "), "the notice stands there word for word");
    let tick = "I have read this notice. I do not live in Indonesia, and paying with crypto is allowed where I live.";
    assert!(page.text(".crypto-notice").ends_with(tick), "{}", page.text(".crypto-notice"));
    let crypto = [("amount", "100000"), ("method", "CRYPTO")];
    let got = agent.send("/app/money", &crypto).await;
    assert_eq!(got.error("crypto_notice"), "Read and accept the crypto payment notice first.");
    let got = agent.send("/app/money", &[crypto[0], crypto[1], ("crypto_notice", "yes")]).await;
    let page = agent.follow(got).await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Pay Rp\u{a0}100.000 with crypto.");
    let stored: String =
        stage.db.one("SELECT notice_version FROM orders WHERE notice_at IS NOT NULL AND country = 'SG'").await;
    assert!(!stored.is_empty());
}

/// PAR-087
/// PAR-088: every state says what happened to the money.
#[tokio::test]
async fn par_088_every_state_of_a_payment_has_its_words() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let mut agent = stage.agent_of("budi").await;
    for (state, head) in [
        ("expired", "The time to pay ran out."),
        ("cancelled", "You cancelled this payment."),
        ("failed", "This payment did not go through."),
        ("needs_review", "Rp\u{a0}50.000 is being checked."),
        ("closed", "This payment was closed without credit."),
    ] {
        let id = stage.db.order_with(&budi, |new| new.state = state).await;
        let page = agent.get(&format!("/app/money/{id}")).await;
        page.keeps_the_rules();
        assert_eq!(page.text("h1"), head);
        let word = match state {
            "needs_review" => "Being checked".to_owned(),
            word => word[..1].to_uppercase() + &word[1..],
        };
        assert!(page.text(".pay-facts").starts_with(&format!("State{word} ")), "{}", page.text(".pay-facts"));
        assert!(page.count(".pay-says") == 1 && page.count("form[action$=cancel]") == 0);
    }
    let id = stage.db.order_with(&budi, |new| (new.state, new.provider_ref) = ("failed", None)).await;
    assert_eq!(agent.get(&format!("/app/money/{id}")).await.text("h1"), "This payment could not be started.");

    let (id, _) = started(&mut agent, &QRIS).await;
    paid(&stage, id).await;
    let owner = stage.db.operator("ayu", Role::Owner).await;
    for (amount, taken, head) in [(60_000, 0, "60.000"), (40_000, 60_000, "100.000")] {
        let (amount, taken) = (Micros::rupiah(amount), Micros::rupiah(taken));
        let once = format!("take-back-{head}");
        let pay = &stage.web.pay;
        pay.reverse(id, amount, taken, "sent back", &owner.visit, owner.step_up(), &once).await.unwrap();
        let page = agent.get(&format!("/app/money/{id}")).await;
        page.keeps_the_rules();
        assert_eq!(page.text("h1"), format!("Rp\u{a0}{head} was taken back."));
        let word = if taken == Micros::ZERO { "Partly reversed" } else { "Reversed" };
        assert!(page.text(".pay-facts").contains(&format!("State{word} ")), "{}", page.text(".pay-facts"));
    }
    let books = agent.get("/app/money").await.text(".statement");
    assert!(books.contains("Payment taken back"), "{books}");
}

#[tokio::test]
async fn par_089_a_payment_of_somebody_else_does_not_exist() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.customer("tono").await;
    let id = stage.db.order(&budi).await;
    let mut other = stage.agent_of("tono").await;
    for path in [format!("/app/money/{id}"), "/app/money/TU-20261223-222222".into(), "/app/money/x".into()] {
        assert_eq!(other.get(&path).await.status, 404, "{path}");
    }
    other.get("/app/money").await;
    let token = other.form("/logout", &[]);
    assert_eq!(other.post(&format!("/app/money/{id}/cancel"), &token).await.status, 404);
    // A payment that was paid in the meantime is not cancelled; its page says how it stands.
    let mut agent = stage.agent_of("budi").await;
    let (id, _) = started(&mut agent, &QRIS).await;
    let form = agent.form(&format!("/app/money/{id}/cancel"), &[]);
    paid(&stage, id).await;
    let got = agent.post(&format!("/app/money/{id}/cancel"), &form).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash"), "This payment can no longer be cancelled.");
    assert_eq!(page.text("h1"), "Rp\u{a0}100.000 is in your balance.");
}

/// E28
#[tokio::test]
async fn e28_a_top_up_code_counts_once() {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let owner = stage.db.operator("ayu", Role::Owner).await;
    let new = NewCodes { name: "Workshop".into(), count: 1, rupiah: 25_000, expires_at: None };
    let made = stage.web.pay.create_codes(new, &owner.visit, owner.step_up(), "codes-1234567").await.unwrap();
    let code = made.codes[0].expose().to_lowercase().replace('-', " ");
    let mut agent = stage.agent_of("budi").await;
    agent.get("/app/money").await;
    let got = agent.send("/app/money/redeem", &[("code", &code)]).await;
    let page = agent.follow(got).await;
    assert_eq!(page.text(".flash"), "Rp\u{a0}25.000 added to your balance.");
    assert!(page.text(".statement").contains("Top-up code redeemed"));
    for (typed, says) in [(code.as_str(), "This code is not valid or was already used."), ("", "Enter the code.")] {
        let got = agent.send("/app/money/redeem", &[("code", typed)]).await;
        assert_eq!((got.status, got.error("code").as_str()), (422, says));
        got.keeps_the_rules();
    }
}

/// PAR-094
#[tokio::test]
async fn par_094_without_online_payment_the_page_says_whom_to_write_to() {
    let stage = Plan { sample: true, payments: false, ..Plan::default() }.open().await;
    stage.set("pay.note", serde_json::json!("We answer on working days.")).await;
    let mut agent = stage.agent_of("rina").await;
    stage.db.sql("UPDATE orders SET state = 'cancelled' WHERE state = 'pending'").await;
    let page = agent.get("/app/money").await;
    page.keeps_the_rules();
    assert!(page.text("h1").starts_with("Contact us to buy credit."));
    assert!(page.words().contains("We answer on working days."));
    let offer = page.attr(".offer", "href").unwrap();
    assert!(offer.starts_with("mailto:help@example.com?subject=") && offer.contains("rina"), "{offer}");
    assert!(page.text(".offers").contains("about") && page.count("form.pay") == 0);
    assert_eq!(page.count("form.redeem"), 1);
}

/// PAR-090
#[tokio::test]
async fn payments_come_ten_at_a_time() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    for _ in 0..12 {
        stage.db.order_with(&budi, |new| new.state = "cancelled").await;
        stage.db.later(Duration::from_secs(60));
    }
    let mut agent = stage.agent_of("budi").await;
    let page = agent.get("/app/money").await;
    assert_eq!(page.count(".payment-row"), 10);
    let older = agent.get(&page.attr("#payments-head + a, .head > a", "href").unwrap()).await;
    older.keeps_the_rules();
    assert_eq!(older.count(".payment-row"), 2);
}

/// PAR-085
/// E01, E21: the page changes by itself when the money arrives. And every state fits every size.
#[tokio::test]
async fn e01_the_payment_page_changes_to_credited_by_itself() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    stage.picture(&page, "money-first").await;
    page.look(&Look::desktop()).await;
    page.click(".pay-sum .button").await;
    page.wait_for("svg.qr").await;
    let id: OrderId = page.url().await.rsplit('/').next().unwrap().parse().unwrap();
    page.assert_clean().await;
    stage.picture(&page, "payment-qris").await;
    // The page listens before the money comes: otherwise it would only find out that it is old.
    let listeners = || stage.db.store.live().listeners();
    page.goto("about:blank").await;
    stage.db.later(Duration::from_secs(5));
    eventually(Duration::from_secs(5), || async { listeners() == 0 }).await;
    page.goto(&format!("{}/app/money/{id}", stage.url)).await;
    eventually(Duration::from_secs(5), || async { listeners() == 1 }).await;
    paid(&stage, id).await;
    page.wait_for_text("h1", "Rp\u{a0}100.000 is in your balance.").await;
    page.wait_for_text("#balance", "Rp\u{a0}100.000").await;
    page.assert_clean().await;
    stage.picture(&page, "payment-credited").await;
    stage.walk(&page, &format!("/app/money/{id}"), 200).await;
}

#[tokio::test]
async fn money_fits_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    stage.walk(&page, "/app/money", 200).await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    stage.picture(&page, "money-waiting").await;
    let mut agent = stage.agent_of("rina").await;
    let (id, _) = started(&mut agent, &[("amount", "50000"), ("method", "MANDIRIVA")]).await;
    let (wallet, _) = started(&mut agent, &[("amount", "250000"), ("method", "DANA")]).await;
    for (id, name) in [(id, "payment-number"), (wallet, "payment-page")] {
        stage.walk(&page, &format!("/app/money/{id}"), 200).await;
        page.goto(&format!("{}/app/money/{id}", stage.url)).await;
        stage.picture(&page, name).await;
    }
    page.goto(&format!("{}/app/money", stage.url)).await;
    stage.picture(&page, "money-full").await;
    stage.db.sql("UPDATE orders SET state = 'cancelled' WHERE state = 'pending'").await;
    page.goto(&format!("{}/app/money", stage.url)).await;
    stage.picture(&page, "money").await;
    // While somebody types an amount the picture follows.
    page.look(&Look::desktop()).await;
    page.fill("[name=own]", "325000").await;
    page.wait_for("#own-picture svg").await;
    assert_eq!(page.attribute("[name=amount][value=own]", "type").await.as_deref(), Some("radio"));
    page.assert_clean().await;
}
