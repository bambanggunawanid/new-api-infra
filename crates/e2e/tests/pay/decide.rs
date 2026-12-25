//! Money that comes late, and what an operator decides or takes back in the console (E23, E24).

use blance_common::random_base62;
use blance_e2e::{PATIENCE, messages, with};
use blance_money::Micros;
use blance_testkit::pay::PayState;
use blance_testkit::{Answer, Gate, eventually};

use crate::{ALL, By, MINUTE, Shop};

#[tokio::test]
async fn e23_late_money_counts_after_every_side_exit_and_only_raises_an_alert_after_closed() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let mut credit = 0;
        for exit in ["expired", "cancelled", "failed"] {
            if exit == "failed" && by == By::Oxapay {
                continue; // It knows no such state.
            }
            let order = shop.order().await;
            match exit {
                "expired" => {
                    eventually(PATIENCE, || async {
                        shop.advance(15 * MINUTE).await;
                        shop.state(&order).await == "expired"
                    })
                    .await;
                }
                "cancelled" => {
                    shop.visitor.get(&format!("/app/money/{order}")).await;
                    shop.visitor.send(&format!("/app/money/{order}/cancel"), &[]).await.leads_to();
                }
                _ => {
                    shop.till().set(&order, PayState::Failed);
                    shop.tell(&order).await;
                }
            }
            shop.is_state(&order, exit).await;
            shop.advance(10 * MINUTE).await;
            shop.till().pay(&order);
            assert_eq!(shop.tell(&order).await.body, by.thanks(), "{by:?} {exit}");
            credit += 100_000;
            assert_eq!(
                (shop.state(&order).await.as_str(), shop.balance().await),
                ("credited", credit),
                "{by:?} {exit}"
            );
        }

        // An operator has closed an order. Money for it changes nothing any more, and somebody hears of it once.
        let order = shop.order().await;
        eventually(PATIENCE, || async {
            shop.advance(15 * MINUTE).await;
            shop.state(&order).await == "expired"
        })
        .await;
        let mut desk = shop.stack.desk("dian").await;
        desk.page(&format!("/money/{order}")).await;
        desk.act_at(&format!("/money/{order}/decide"), &[("decision", "close"), ("note", "never paid")]).await;
        assert_eq!(shop.state(&order).await, "closed");
        shop.till().pay(&order);
        for _ in 0..3 {
            assert_eq!(shop.tell(&order).await.status, 200);
        }
        assert_eq!((shop.state(&order).await.as_str(), shop.balance().await), ("closed", credit), "{by:?}");
        assert_eq!(shop.count("outbox WHERE kind = 'order_alert'").await, 1, "{by:?}");
        shop.is_sound().await;
    }
}

/// An order for which too little has arrived.
async fn short(shop: &mut Shop) -> String {
    let order = shop.order().await;
    if shop.by == By::Oxapay {
        shop.outside.oxapay.receives(&order, 9_000);
    } else {
        shop.till().reads_as(&order, |body| body["amount"] = 90_000.into());
    }
    shop.till().pay(&order);
    shop.tell(&order).await;
    shop.is_state(&order, "needs_review").await;
    order
}

#[tokio::test]
async fn e23_a_review_ends_with_what_arrived_with_the_whole_order_or_with_nothing() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let (arrived, whole, nothing) = (short(&mut shop).await, short(&mut shop).await, short(&mut shop).await);
        let mut desk = shop.stack.desk("dian").await;
        for (order, decision, state, balance) in [
            (&arrived, "arrived", "credited", 90_000),
            (&whole, "whole", "credited", 190_000),
            (&nothing, "close", "closed", 190_000),
        ] {
            desk.page(&format!("/money/{order}")).await;
            let decide = format!("/money/{order}/decide");
            // Without a reason nothing happens.
            let got = desk.visitor.send(&decide, &[("decision", decision), ("note", ""), ("go", "review")]).await;
            assert_eq!((got.status, shop.state(order).await.as_str()), (422, "needs_review"), "{by:?} {decision}");
            desk.page(&format!("/money/{order}")).await;
            desk.act_at(&decide, &[("decision", decision), ("note", "seen in the portal")]).await;
            assert_eq!(shop.state(order).await, state, "{by:?} {decision}");
            // OxaPay reports dollars with two digits, so a few rupiah can be missing in what arrived.
            let missing = balance - shop.balance().await;
            assert!(missing == 0 || by == By::Oxapay && (0..200).contains(&missing), "{by:?} {decision}: {missing}");
        }
        shop.is_sound().await;
    }
}

#[tokio::test]
async fn e24_credit_is_taken_back_in_parts_never_twice_and_never_what_a_request_holds() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        shop.till().pay(&order);
        shop.tell(&order).await;
        shop.is_state(&order, "credited").await;
        let mut desk = shop.stack.desk("dian").await;
        let path = format!("/money/{order}/take-back");
        let page = desk.page(&path).await;
        // Too much is refused.
        let fields = [("amount", "100.001"), ("note", "they want it back"), ("go", "review")];
        let got = desk.visitor.send(&path, &fields).await;
        assert_eq!(
            (got.status, got.words().contains("Only Rp 100.000") || got.words().contains("Only Rp\u{a0}100.000")),
            (422, true)
        );
        // A page that two operators have open: the second one comes too late, and nothing is taken twice.
        desk.act(&path, &[("amount", "20.000"), ("note", "a part went back")]).await;
        assert_eq!(shop.balance().await, 80_000, "{by:?}");
        desk.visitor.page = page.body;
        let code = desk.code().await;
        let again = [("amount", "20.000"), ("note", "again"), ("go", "do"), ("code", code.as_str())];
        assert_eq!(desk.visitor.send(&path, &again).await.status, 409, "{by:?}");
        assert_eq!(shop.balance().await, 80_000, "{by:?}");

        // A request holds Rp 30.000 of it, so only the rest is free.
        let gate = Gate::new();
        shop.outside.model.next(Answer::text("satu").status_at(&gate));
        let caller = shop.caller(&shop.db.key(&shop.budi.buyer).await);
        let body = with(messages("halo"), "max_tokens", 8_000);
        let running = tokio::spawn(caller.post("/v1/messages", &body).send());
        gate.reached().await;
        let held = shop.db.one::<Micros>("SELECT held FROM wallets WHERE held > 0").await;
        assert!(held > Micros::rupiah(8_000), "{held:?}");
        let said = desk.act(&path, &[("amount", "80.000"), ("note", "all of it")]).await;
        assert!(said.contains("More was not free any more."), "{said}");
        assert_eq!(shop.db.one::<Micros>("SELECT balance FROM wallets WHERE held > 0").await, held, "{by:?}");
        assert_eq!(shop.count(&format!("ledger WHERE kind = 'reversal' AND ref LIKE '{order}/%'")).await, 2);
        gate.open();
        assert_eq!(running.await.unwrap().unwrap().status(), 200);
        shop.is_clean().await;
        shop.is_sound().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e24_two_operators_who_click_at_the_same_moment_take_back_only_once() {
    let mut shop = Shop::open(By::Tripay).await;
    let order = shop.order().await;
    shop.till().pay(&order);
    shop.tell(&order).await;
    shop.is_state(&order, "credited").await;
    let (mut dian, mut eko) = (shop.stack.desk("dian").await, shop.stack.desk("eko").await);
    let path = format!("/money/{order}/take-back");
    for round in 1..=6 {
        // Both have read the same review and type their own codes.
        let fields = |go, once, code| {
            [("amount", "10.000"), ("note", "they want it back"), ("go", go), ("_once", once), ("code", code)]
        };
        let forms = [random_base62(22), random_base62(22)];
        for (desk, once) in [&mut dian, &mut eko].into_iter().zip(&forms) {
            desk.page(&path).await;
            let review = desk.visitor.send(&path, &fields("review", once, "")).await;
            assert_eq!((review.status, review.count("#code")), (200, 1), "{}", review.words());
        }
        let codes = [dian.code().await, eko.code().await];
        let [one, other] = [0, 1].map(|at: usize| fields("do", &forms[at], &codes[at]));
        let (one, other) = tokio::join!(dian.visitor.send(&path, &one), eko.visitor.send(&path, &other));
        let mut statuses = [one.status, other.status];
        statuses.sort_unstable();
        assert_eq!(statuses, [303, 409], "round {round}: {} {}", one.words(), other.words());
        assert_eq!(shop.balance().await, 100_000 - round * 10_000, "round {round}");
    }
    assert_eq!(shop.count("ledger WHERE kind = 'reversal'").await, 6);
    shop.is_sound().await;
}

#[tokio::test]
async fn e24_a_refund_that_the_provider_reports_is_one_alert_and_changes_no_balance() {
    // Duitku reports no refunds.
    for by in [By::Tripay, By::Oxapay] {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        shop.till().pay(&order);
        shop.tell(&order).await;
        shop.is_state(&order, "credited").await;
        shop.till().set(&order, PayState::Refunded);
        for _ in 0..3 {
            assert_eq!(shop.tell(&order).await.status, 200, "{by:?}");
        }
        eventually(PATIENCE, || async { shop.count("outbox WHERE kind = 'order_alert'").await == 1 }).await;
        shop.advance(30 * MINUTE).await;
        assert_eq!(shop.count("outbox WHERE kind = 'order_alert'").await, 1, "{by:?}");
        assert_eq!((shop.state(&order).await.as_str(), shop.balance().await), ("credited", 100_000), "{by:?}");
        shop.is_sound().await;
    }
}
