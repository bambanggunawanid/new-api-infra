//! What the pages say about one request and about failures: receipts that add up, causes that can be clicked.

use blance_common::Id;
use blance_money::{Ask, Micros, Usage};
use blance_shapes::{Code, LineKind, Receipt};
use blance_store::ledger::{self, Admission, Ending, Settle};
use blance_testkit::NewRefusals;
use blance_views::{RequestFilter, RequestPage, StateFilter};

use crate::RP;
use crate::shop::{out, shop, shop_with};

/// The lines of a receipt, after a look at their sum (PAR-066).
fn lines(receipt: &Receipt) -> Vec<(LineKind, Micros)> {
    let lines: Vec<_> = receipt.lines.iter().map(|line| (line.kind, line.cost_idr_micro)).collect();
    assert_eq!(lines.iter().map(|line| line.1).sum::<Micros>(), receipt.request.cost_idr_micro);
    lines
}

#[tokio::test]
async fn the_lines_of_a_receipt_add_up_when_we_absorbed_a_part() {
    let shop = shop_with(1_000_000).await;
    let small = shop.db.key_with(&shop.rina, |new| new.cap = RP(1_000)).await;
    let held = shop.db.hold(&small, &shop.model, 500).await;
    let settled = shop.end(Settle { usage: out(2_000), ..Settle::new(held.request, Ending::Ok) }).await;
    assert_eq!((settled.cost, settled.absorbed), (RP(1_000), RP(1_000)));
    let lines = lines(&shop.detail(held.request).await.receipt);
    assert_eq!(lines, [(LineKind::Output, RP(2_000)), (LineKind::NotCharged, RP(-1_000))]);
}

#[tokio::test]
async fn the_lines_of_a_receipt_add_up_when_parts_were_priced_one_by_one() {
    let shop = shop_with(1_000_000).await;
    let held = shop.db.hold(&shop.key, &shop.model, 5_000).await;
    let settle = Settle { usage: out(600), parts: vec![out(600), out(900)], ..Settle::new(held.request, Ending::Ok) };
    let settled = shop.end(settle).await;
    assert_eq!(settled.cost, RP(1_500));
    let lines = lines(&shop.detail(held.request).await.receipt);
    assert_eq!(lines, [(LineKind::Output, RP(600)), (LineKind::Parts, RP(900))]);
}

#[tokio::test]
async fn a_lowered_answer_names_the_side_that_was_short() {
    let shop = shop_with(1_000_000).await;
    // Rp 1.000.000 of credit, of which another key holds Rp 990.000. This key has its whole Rp 600.000.
    let other = shop.db.key_with(&shop.rina, |new| new.cap = RP(990_000)).await;
    shop.db.hold(&other, &shop.model, 990_000).await;
    let key = shop.db.key_with(&shop.rina, |new| new.cap = RP(600_000)).await;
    let ask = Ask { input: RP(1_000), output_rate: 1_000_000, asked: 64_000, floor: 4_096 };
    let Admission::Reserved(reserved) = shop.ask(&key, ask).await else { panic!("refused") };
    assert!(reserved.limit < 64_000);
    let settle = Settle {
        usage: out(reserved.limit),
        stop_reason: Some("max_tokens".to_owned()),
        ..Settle::new(reserved.request, Ending::Ok)
    };
    shop.end(settle).await;
    let lowered = shop.detail(reserved.request).await.lowered.unwrap();
    assert_eq!(lowered.left_idr_micro, RP(10_000));
    assert!(!lowered.by_key, "'because the key had Rp 10.000 left': it had Rp 600.000, the balance was short");
}

#[tokio::test]
async fn a_click_on_a_cause_shows_as_many_requests_as_the_cause_says() {
    let shop = shop_with(1_000_000).await;
    for _ in 0..4 {
        let held = shop.db.hold(&shop.key, &shop.model, 1_000).await;
        shop.end(Settle { usage: out(700), ..Settle::new(held.request, Ending::Left) }).await;
    }
    let held = shop.db.hold(&shop.key, &shop.model, 1_000).await;
    shop.end(Settle::new(held.request, Ending::Failed)).await;
    let all = shop.requests(RequestFilter::default()).await;
    let cause = &all.causes[0];
    assert_eq!((all.causes.len(), cause.code.as_str(), cause.times), (1, "internal_error", 1));
    let page = shop.requests(RequestFilter { cause: Some(cause.code.clone()), ..RequestFilter::default() }).await;
    assert_eq!(
        (page.totals.usage.requests, page.totals.usage.cost_idr_micro),
        (cause.times, Micros::ZERO),
        "requests that the customer left were charged and are no internal error"
    );
}

#[tokio::test]
async fn an_error_402_that_brought_nothing_is_among_the_causes() {
    let shop = shop_with(1_000_000).await;
    let held = shop.db.hold(&shop.key, &shop.model, 1_000).await;
    let settle = Settle {
        usage: Usage { input: 3_000, ..Usage::default() },
        bill: ledger::Bill::Us,
        http_status: Some(402),
        error_code: Some(Code::InputLarger.as_str().to_owned()),
        ..Settle::new(held.request, Ending::Stopped)
    };
    shop.end(settle).await;
    let page = shop.requests(RequestFilter::default()).await;
    assert_eq!(page.totals.usage.cost_idr_micro, Micros::ZERO);
    let codes: Vec<_> = page.causes.iter().map(|cause| cause.code.as_str()).collect();
    assert_eq!(codes, ["input_larger_than_reserved"], "the customer got 402 and no answer");
}

#[tokio::test]
async fn a_receipt_tells_of_a_lowered_limit_only_when_the_answer_ended_there() {
    let shop = shop().await;
    let db = &shop.db;
    let ask = blance_money::Ask { input: RP(10), output_rate: 1_000_000, asked: 64_000, floor: 4_096 };
    let play = async |stop: &str| {
        let reserve = ledger::Reserve {
            id: Id::random(),
            key: shop.key.row,
            model: shop.model.id,
            provider: shop.model.provider,
            price: shop.model.price,
            endpoint: blance_shapes::Endpoint::Messages,
            streamed: true,
            ask,
            country: None,
            ip: None,
            client: None,
        };
        let id = reserve.id;
        let ledger::Admission::Reserved(held) = db.write(move |tx| ledger::reserve(tx, &reserve)).await else {
            panic!("refused")
        };
        assert!(held.is_lowered());
        let usage = blance_money::Usage { output: 5, ..Default::default() };
        let settle = Settle { usage, stop_reason: Some(stop.to_owned()), ..Settle::new(held.request, Ending::Ok) };
        db.write(move |tx| ledger::settle(tx, &settle)).await;
        let who = shop.rina.customer.clone();
        let RequestPage::Request(page) = db.read(move |c| blance_views::request(c, &who, id)).await else {
            panic!("it ran")
        };
        (page, held)
    };
    let (page, _) = play("end_turn").await;
    assert_eq!(page.lowered, None);
    assert!(page.receipt.limit_sent < page.receipt.limit_asked);
    let (page, held) = play("max_tokens").await;
    let lowered = page.lowered.unwrap();
    assert_eq!((lowered.asked, lowered.sent), (64_000, held.limit));
    assert_eq!((lowered.left_idr_micro, lowered.by_key), (held.left, true));
}

#[tokio::test]
async fn failures_without_a_code_and_mixed_refusals_have_a_cause_too() {
    let shop = shop().await;
    let db = &shop.db;
    let now = db.store.now();
    let old = blance_store::new_instance();
    let held = db.hold(&shop.key, &shop.model, 100).await;
    db.sql(format!("UPDATE holds SET instance = '{old}' WHERE request_id = {}", held.request.0)).await;
    db.write(move |tx| ledger::release_lost(tx, &old)).await;
    let refused = NewRefusals {
        key: None,
        code: Code::RateLimited,
        model: String::new(),
        at: vec![now, now, now],
        tokens: None,
        limit: None,
        needed: None,
        left: None,
    };
    db.refusals(shop.rina.user, refused).await;
    db.sql("UPDATE refusals SET code = 'other'").await;
    let list = shop.requests(RequestFilter { state: Some(StateFilter::Failed), ..RequestFilter::default() }).await;
    let causes: Vec<_> = list.causes.iter().map(|c| (c.code.as_str(), c.times, c.key_id.is_some())).collect();
    assert_eq!(causes, [("other", 3, false), ("internal_error", 1, true)]);
    assert!(list.causes.iter().all(|cause| !cause.says.is_empty()));
    let filter = RequestFilter { cause: Some("internal_error".to_owned()), ..RequestFilter::default() };
    let one = shop.requests(filter).await;
    assert_eq!((one.totals.usage.requests, one.totals.usage.failed, one.totals.refused), (1, 1, 0));
    let lost = shop.requests(RequestFilter { state: Some(StateFilter::Lost), ..RequestFilter::default() }).await;
    assert_eq!(lost.totals.usage.requests, 1);
    for state in [StateFilter::Ok, StateFilter::Running, StateFilter::Refused] {
        let filter =
            RequestFilter { state: Some(state), cause: Some("internal_error".to_owned()), ..RequestFilter::default() };
        let none = shop.requests(filter).await;
        assert_eq!((none.totals.sent(), none.groups.len()), (0, 0), "{state:?}");
    }
}
