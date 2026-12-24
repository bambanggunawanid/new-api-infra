//! Money when something outside is slow, late or odd, and when two forms come at once.

use std::time::{Duration, Instant};

use blance_accounts::Role;
use blance_common::OrderId;
use blance_money::Micros;
use blance_testkit::pay::Operation;
use blance_testkit::{Fault, Gate};

use crate::stage::{Agent, Got, Stage};

const QRIS: [(&str, &str); 2] = [("amount", "100000"), ("method", "QRIS")];
/// Longer than any page may take when a provider hangs, and far below the fifteen seconds of the provider's own limit.
const SOON: Duration = Duration::from_secs(5);

async fn open() -> (Stage, Agent) {
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let agent = stage.agent_of("budi").await;
    (stage, agent)
}

/// Starts a payment and returns its address.
async fn start(agent: &mut Agent) -> String {
    agent.get("/app/money").await;
    agent.send("/app/money", &QRIS).await.leads_to().to_owned()
}

async fn timed(agent: &mut Agent, path: &str) -> (Got, Duration) {
    let began = Instant::now();
    let got = agent.get(path).await;
    (got, began.elapsed())
}

/// Without JavaScript nothing chooses "Other" for somebody who types beside it.
#[tokio::test]
async fn an_amount_typed_beside_the_presets_is_never_ignored() {
    let (stage, mut budi) = open().await;
    budi.get("/app/money").await;
    let got = budi.send("/app/money", &[("own", "75.000"), ("method", "BNIVA")]).await;
    got.keeps_the_rules();
    assert_eq!((got.status, stage.db.one::<i64>("SELECT count(*) FROM orders").await), (422, 0));
    assert!(
        got.error("own").starts_with("Rp\u{a0}100.000 was chosen, and another amount typed."),
        "{}",
        got.error("own")
    );
    assert_eq!(got.attr("input[name=amount][checked]", "value").as_deref(), Some("own"));
    assert_eq!(got.attr("input[name=method][checked]", "value").as_deref(), Some("BNIVA"));
    let got = budi.send("/app/money", &[]).await;
    assert_eq!(got.status, 303);
    assert_eq!(stage.db.one::<i64>("SELECT max(rupiah) FROM orders").await, 75_000);
}

/// PAR-081 while the provider is still busy with the first one.
#[tokio::test]
async fn a_double_click_while_the_provider_is_slow_makes_one_payment() {
    let (stage, mut budi) = open().await;
    budi.get("/app/money").await;
    let form = budi.form("/app/money", &[("amount", "100000"), ("method", "QRIS")]);
    let gate = Gate::new();
    stage.tripay.fault(Operation::Create, Fault::Hold(gate.clone()));
    let (mut a, mut b) = (budi.clone(), budi.clone());
    let (one, body) = (form.clone(), form.clone());
    let first = tokio::spawn(async move { a.post("/app/money", &one).await });
    gate.reached().await;
    let second = b.post("/app/money", &body).await;
    let page = b.get(second.leads_to()).await;
    page.keeps_the_rules();
    gate.open();
    let first = first.await.unwrap();
    assert_eq!(first.leads_to(), second.leads_to());
    assert_eq!(stage.tripay.deals().len(), 1);
    let page = b.get(second.leads_to()).await;
    assert_eq!(page.count("svg.qr"), 1);
}

#[tokio::test]
async fn sixteen_forms_at_once_pass_neither_the_open_orders_nor_the_day() {
    let (stage, mut budi) = open().await;
    let mut all = Vec::new();
    for _ in 0..16 {
        budi.get("/app/money").await;
        let form = budi.form("/app/money", &[("amount", "own"), ("own", "4000000"), ("method", "QRIS")]);
        let mut agent = budi.clone();
        all.push(tokio::spawn(async move { agent.post("/app/money", &form).await.status }));
    }
    for one in all {
        assert!(matches!(one.await.unwrap(), 303 | 422 | 429));
    }
    let sum: i64 = stage.db.one("SELECT sum(rupiah) FROM orders").await;
    assert!(sum <= 10_000_000, "{sum}");
}

/// The balance, the statement and the codes do not need the provider.
#[tokio::test]
async fn money_opens_while_the_provider_does_not_answer() {
    let (stage, mut budi) = open().await;
    stage.tripay.always(Operation::Channels, Fault::Hang);
    let (page, took) = timed(&mut budi, "/app/money").await;
    page.keeps_the_rules();
    assert!(took < SOON, "{took:?}");
    // Nothing was started, so nothing is said about a payment, and there is no button without a way to pay.
    assert!(page.words().contains("The ways to pay cannot be loaded now. Try again in a minute."));
    assert!(!page.words().contains("could not be started"));
    assert_eq!((page.count("input[name=method]"), page.count(".pay-sum .button")), (0, 0));
    let (_, again) = timed(&mut budi, "/app/money").await;
    assert!(again < SOON, "{again:?}");
}

/// The code to scan is stored already.
#[tokio::test]
async fn a_payment_opens_while_the_provider_does_not_answer() {
    let (stage, mut budi) = open().await;
    let to = start(&mut budi).await;
    stage.tripay.always(Operation::Read, Fault::Hang);
    for _ in 0..2 {
        let (page, took) = timed(&mut budi, &to).await;
        assert_eq!(page.count("svg.qr"), 1);
        assert!(took < SOON, "{took:?}");
        stage.db.later(Duration::from_secs(16));
    }
}

/// The time is over, and the last look at the provider comes five minutes later.
#[tokio::test]
async fn a_payment_whose_time_is_over_shows_no_code_and_waits_for_the_last_check() {
    let (stage, mut budi) = open().await;
    let to = start(&mut budi).await;
    stage.db.later(Duration::from_secs(61 * 60));
    let page = budi.get(&to).await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "The time to pay ran out.");
    assert_eq!((page.count("svg.qr"), page.count("[data-until]")), (0, 0));
    assert!(page.text(".pay-facts").contains("Time is over"), "{}", page.text(".pay-facts"));
    let money = budi.get("/app/money").await;
    money.keeps_the_rules();
    assert_eq!((money.count(".waiting"), money.count("[data-until]")), (0, 0), "nothing waits to be paid");
    assert!(money.text(".payment-row").contains("one last check"), "{}", money.text(".payment-row"));
    stage.db.later(Duration::from_secs(6 * 60));
    stage.web.pay.poll_due().await;
    let page = budi.get(&to).await;
    assert!(page.text(".pay-facts").contains("Expired"), "{}", page.text(".pay-facts"));
    assert!(page.text(".pay-facts").contains("nothing that we know of"));
}

/// The money of a payment that is checked is on its way: whoever does not see that pays twice.
#[tokio::test]
async fn a_payment_that_is_checked_stands_on_top_and_the_form_is_folded() {
    let (stage, mut budi) = open().await;
    let to = start(&mut budi).await;
    let id = to.rsplit('/').next().unwrap();
    stage.tripay.reads_as(id, |data| data["amount"] = 40_000.into());
    stage.tripay.pay(id);
    stage.tripay.callback(id).send().await;
    let page = budi.get("/app/money").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "Rp\u{a0}100.000 is being checked.");
    assert!(page.text(".waiting .lead").contains("You do not have to pay again."));
    assert_eq!(page.attr(".waiting .button", "href").as_deref(), Some(to.as_str()));
    assert_eq!((page.count("h1"), page.count("details.another form.pay")), (1, 1));
    let page = budi.get(&to).await;
    assert!(page.text(".pay-facts").contains("You paidRp\u{a0}40.000"), "{}", page.text(".pay-facts"));
}

/// Of a payment only a part arrived and was credited.
#[tokio::test]
async fn a_part_that_was_credited_is_named_as_a_part_everywhere() {
    let (stage, mut budi) = open().await;
    let owner = stage.db.operator("ayu", Role::Owner).await;
    let to = start(&mut budi).await;
    let id: OrderId = to.rsplit('/').next().unwrap().parse().unwrap();
    stage.tripay.reads_as(id.as_str(), |data| data["amount"] = 40_000.into());
    stage.tripay.pay(id.as_str());
    stage.tripay.callback(id.as_str()).send().await;
    let decision = blance_pay::Decision::Arrived { rupiah: 40_000 };
    let by = Some(owner.step_up());
    stage.web.pay.decide(id, decision, "checked by hand", &owner.visit, by, "once-decide-1").await.unwrap();
    let page = budi.get(&to).await;
    let says = page.text(".pay-says");
    assert!(says.starts_with("Rp\u{a0}40.000 of Rp\u{a0}100.000 arrived on"), "{says}");
    assert!(says.ends_with(", and all of it became credit."), "{says}");
    let row = budi.get("/app/money").await.text(".payment-row");
    assert!(row.ends_with("Credit addedRp\u{a0}40.000 of Rp\u{a0}100.000"), "{row}");
}

/// Each one is paid or cancelled where it is named.
#[tokio::test]
async fn several_unpaid_payments_are_listed_on_top_with_their_buttons() {
    let (stage, mut budi) = open().await;
    let first = start(&mut budi).await;
    for _ in 0..2 {
        start(&mut budi).await;
    }
    let page = budi.get("/app/money").await;
    page.keeps_the_rules();
    assert_eq!(page.text("h1"), "3 payments are not paid yet, Rp\u{a0}300.000 together.");
    assert_eq!((page.count(".waiting-list li"), page.count("form.pay"), page.count(".notice")), (3, 0, 0));
    let got = budi.send(&format!("{first}/cancel"), &[]).await;
    assert_eq!(got.leads_to(), "/app/money");
    let page = budi.get("/app/money").await;
    assert_eq!(page.text("h1"), "2 payments are not paid yet, Rp\u{a0}200.000 together.");
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM orders WHERE state = 'cancelled'").await, 1);
}

/// E26 for every way in which a country can be missing.
#[tokio::test]
async fn crypto_is_neither_shown_nor_made_from_a_blocked_or_unknown_country() {
    let (stage, mut budi) = open().await;
    let at = |agent: &Agent, country: Option<&str>| {
        let mut agent = agent.clone();
        // The stage reads a missing header as Indonesia, so an empty one stands for "unknown".
        agent.headers.push(("cf-ipcountry", country.unwrap_or("").to_owned()));
        agent
    };
    let mut sg = at(&budi, Some("SG"));
    sg.get("/app/money").await;
    let fields = [("amount", "100000"), ("method", "CRYPTO"), ("crypto_notice", "yes")];
    let form = sg.form("/app/money", &fields);
    for country in [Some("ID"), Some("XX"), Some("T1"), None, Some("id")] {
        let mut there = at(&budi, country);
        let page = there.get("/app/money").await;
        let words = page.words();
        assert!(!words.to_lowercase().contains("crypto") && !words.contains("USDT"), "{country:?}");
        let got = there.post("/app/money", &form).await;
        assert_eq!(got.status, 422);
    }
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM orders").await, 0);
    budi.get("/app/money").await;
}

/// The lines of the statement after a payment and after a part of it was taken back.
#[tokio::test]
async fn the_statement_adds_up_after_a_part_was_taken_back() {
    let (stage, mut budi) = open().await;
    let owner = stage.db.operator("ayu", Role::Owner).await;
    let to = start(&mut budi).await;
    let id: OrderId = to.rsplit('/').next().unwrap().parse().unwrap();
    stage.tripay.pay(id.as_str());
    stage.tripay.callback(id.as_str()).send().await;
    let (part, none) = (Micros::rupiah(30_000), Micros::ZERO);
    stage.web.pay.reverse(id, part, none, "sent back", &owner.visit, owner.step_up(), "once-take-1").await.unwrap();
    for days in ["", "?days=30"] {
        let page = budi.get(&format!("/app/money{days}")).await;
        assert_eq!(page.text(".statement tbody tr:last-child td:last-child"), "Rp\u{a0}70.000");
        assert!(page.text(".statement tfoot td.num").ends_with("70.000"));
    }
    let page = budi.get(&to).await;
    assert!(page.text(".pay-facts").contains("Rp\u{a0}30.000 taken back"), "{}", page.text(".pay-facts"));
    assert_eq!(page.text("#balance"), "Rp\u{a0}70.000");
}

/// PAR-091
/// Every number of the statement against ledger, requests and wallet, over two weeks and thirty days.
#[tokio::test]
async fn the_books_of_the_sample_agree_with_the_ledger_to_the_micro_rupiah() {
    let stage = Stage::with_sample().await;
    let user = stage.sample.as_ref().unwrap().rina.user;
    let customer = stage.db.customer_now(user).await;
    let (ledger, spent, balance): (i64, i64, i64) = (
        stage.db.one(format!("SELECT sum(amount) FROM ledger WHERE user_id = {}", user.0)).await,
        stage.db.one(format!("SELECT coalesce(sum(cost), 0) FROM requests WHERE user_id = {}", user.0)).await,
        stage.db.one(format!("SELECT balance FROM wallets WHERE user_id = {}", user.0)).await,
    );
    for days in [7, 30] {
        let who = customer.clone();
        let books = stage.db.read(move |c| blance_views::statement(c, &who, blance_views::Period::Last(days))).await;
        let lines: i64 = books.lines.iter().map(|line| line.amount_idr_micro.get()).sum();
        // The first line from the tables themselves: what came in before the span, less what was spent before it.
        let from = books.span.from.get();
        let before: i64 = stage
            .db
            .one(format!(
                "SELECT (SELECT coalesce(sum(amount), 0) FROM ledger WHERE user_id = {0} AND at < {from})
                      - (SELECT coalesce(sum(cost), 0) FROM usage_hours WHERE user_id = {0} AND hour < {from})",
                user.0
            ))
            .await;
        assert_eq!(books.opening_idr_micro.get(), before, "{days} days");
        assert_eq!(books.closing_idr_micro.get(), balance, "{days} days");
        assert_eq!(books.opening_idr_micro.get() + lines, balance);
    }
    assert_eq!(ledger - spent, balance);
}

#[tokio::test]
async fn closing_with_a_payment_open_and_coming_back() {
    let (stage, mut budi) = open().await;
    let to = start(&mut budi).await;
    let id: OrderId = to.rsplit('/').next().unwrap().parse().unwrap();
    budi.get("/app/account/close").await;
    let form = budi.form("/app/account/close", &[]);
    // The money arrives between the page and the button.
    stage.tripay.pay(id.as_str());
    stage.tripay.callback(id.as_str()).send().await;
    let got = budi.post("/app/account/close", &form).await;
    assert_eq!(got.status, 422, "it asks about credit that was not there before");
    let got = budi.send("/app/account/close", &[("credit", "give")]).await;
    assert_eq!(got.text("h1"), "Your account is closed");
    assert!(got.words().contains("Rp\u{a0}100.000 of credit is given up."), "{}", got.words());
    assert_eq!((got.count(".auth-side.is-example"), got.count("form[action='/logout']")), (0, 0), "a visitor now");
    let mut again = stage.agent();
    again.get("/login").await;
    let got = again.send("/login", &[("login", "budi"), ("password", crate::stage::PASSWORD)]).await;
    again.follow(got).await;
    let page = again.get(&to).await;
    assert_eq!(page.status, 200);
    assert_eq!(page.text("#balance"), "Rp\u{a0}100.000");
}
