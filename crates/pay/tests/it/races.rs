//! Two things at the same moment, on two servers with one database.

use blance_accounts::Role;
use blance_common::OrderId;
use blance_money::Micros;
use blance_pay::Decision;
use blance_testkit::pay::{Operation, PayState};
use blance_testkit::{Buyer, Fault, Gate};
use futures_util::future::join_all;

use crate::common::{MINUTE, Shop, new_form};

const WHY: &str = "The bank shows the transfer.";
/// "Paid" is on its way to one server while something else happens. Whatever it is, the money counts once.
#[tokio::test]
async fn paid_on_its_way_counts_once_whatever_happens_in_between() {
    async fn race(name: &str, act: impl AsyncFn(&Shop, &Shop, &Buyer, OrderId), state: &str, balance: i64) {
        let shop = Shop::new().await;
        let other = shop.second().await;
        let budi = shop.customer("budi").await;
        let id = shop.waiting(&budi).await;
        shop.tills.tripay.pay(id.as_str());
        let gate = Gate::new();
        shop.tills.tripay.fault(Operation::Read, Fault::Hold(gate.clone()));
        let callback = shop.tills.tripay.callback(id.as_str()).to(&shop.webhook("tripay"));
        let task = tokio::spawn(async move { callback.send().await });
        gate.reached().await;
        act(&shop, &other, &budi, id).await;
        gate.open();
        task.await.unwrap();
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), (state, balance), "{name}");
        other.a_day_of_polls().await;
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), (state, balance), "{name}, a day later");
        shop.is_sound().await;
    }
    race(
        "cancel",
        async |_, other, budi, id| drop(other.pay.cancel(&budi.customer, id).await.unwrap()),
        "credited",
        100_000,
    )
    .await;
    race(
        "poll elsewhere",
        async |_, other, _, _| {
            other.later(3 * MINUTE);
            other.pay.poll_due().await;
        },
        "credited",
        100_000,
    )
    .await;
    race(
        "eight callbacks elsewhere",
        async |_, other, _, id| {
            join_all((0..8).map(|_| other.notify(other.tills.tripay.callback(id.as_str()), "tripay"))).await;
        },
        "credited",
        100_000,
    )
    .await;
    race(
        "expired elsewhere",
        async |_, other, _, id| {
            other.tills.tripay.set(id.as_str(), PayState::Expired);
            other.later(66 * MINUTE);
            other.pay.poll_due().await;
            assert_eq!(other.state(id).await, "expired");
        },
        "credited",
        100_000,
    )
    .await;
    race(
        "closed by an operator",
        async |_, other, _, id| {
            other.tills.tripay.set(id.as_str(), PayState::Expired);
            other.later(66 * MINUTE);
            other.pay.poll_due().await;
            let rina = other.operator("rina", Role::Staff).await;
            other.pay.decide(id, Decision::Close { linked: None }, WHY, &rina.visit, None, new_form()).await.unwrap();
        },
        "closed",
        0,
    )
    .await;
    race(
        "given by an operator",
        async |_, other, _, id| {
            other.tills.tripay.set(id.as_str(), PayState::Expired);
            other.later(66 * MINUTE);
            other.pay.poll_due().await;
            let rina = other.operator("rina", Role::Staff).await;
            other.pay.decide(id, Decision::Whole, WHY, &rina.visit, Some(rina.step_up()), new_form()).await.unwrap();
        },
        "credited",
        100_000,
    )
    .await;
    race(
        "credited and taken back",
        async |_, other, _, id| {
            other.paid(id).await;
            let ayu = other.operator("ayu", Role::Owner).await;
            other
                .pay
                .reverse(id, Micros::rupiah(100_000), Micros::ZERO, WHY, &ayu.visit, ayu.step_up(), new_form())
                .await
                .unwrap();
        },
        "reversed",
        0,
    )
    .await;
    race(
        "erased",
        async |_, other, _, _| {
            other.sql("UPDATE users SET state = 'erased'").await;
        },
        "needs_review",
        0,
    )
    .await;
}

#[tokio::test]
async fn an_old_answer_does_not_bring_back_money_that_went_back() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.reads_as(id.as_str(), |data| data["amount"] = 100_001.into());
    shop.paid(id).await;
    let gate = Gate::new();
    shop.tills.tripay.fault(Operation::Read, Fault::Hold(gate.clone()));
    let callback = shop.tills.tripay.callback(id.as_str()).to(&shop.webhook("tripay"));
    let task = tokio::spawn(async move { callback.send().await });
    gate.reached().await;
    shop.tills.tripay.set(id.as_str(), PayState::Refunded);
    other.notify(other.tills.tripay.callback(id.as_str()), "tripay").await;
    let before = shop.pay.file(id, &rina.visit).await.unwrap().order.arrived();
    gate.open();
    task.await.unwrap();
    let after = shop.pay.file(id, &rina.visit).await.unwrap().order;
    assert_eq!((before, after.arrived()), (None, None), "{:?}", after.alert);
}

#[tokio::test]
async fn two_operators_at_once_give_and_take_once() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let (rina, ayu) = (shop.operator("rina", Role::Staff).await, shop.operator("ayu", Role::Owner).await);
    for round in 0..10 {
        shop.sql("UPDATE wallets SET balance = 0").await;
        shop.sql("UPDATE operators SET created_at = created_at").await;
        let id = shop.order_with(&budi, |new| (new.rupiah, new.state) = (50_000, "expired")).await;
        let work = (0..8).map(|n| {
            let (shop, who) = if n % 2 == 0 { (&shop, &rina) } else { (&other, &ayu) };
            async move {
                let decision = if n < 6 { Decision::Whole } else { Decision::Close { linked: None } };
                shop.pay.decide(id, decision, WHY, &who.visit, Some(who.step_up()), new_form()).await.is_ok()
            }
        });
        join_all(work).await;
        let given = shop.one::<i64>(format!("SELECT count(*) FROM ledger WHERE ref = '{id}'")).await;
        assert!(given <= 1, "round {round}: {given}");
        if given == 0 {
            continue;
        }
        let take = (0..8).map(|n| {
            let (shop, who) = if n % 2 == 0 { (&shop, &rina) } else { (&other, &ayu) };
            async move {
                let amount = Micros::rupiah(30_000);
                shop.pay.reverse(id, amount, Micros::ZERO, WHY, &who.visit, who.step_up(), new_form()).await.is_ok()
            }
        });
        assert_eq!(join_all(take).await.iter().filter(|ok| **ok).count(), 1);
        assert_eq!(shop.balance(&budi).await, 20_000);
        shop.sql("DELETE FROM once").await;
    }
}

#[tokio::test]
async fn a_message_that_comes_while_an_older_question_is_on_its_way_stays_to_be_asked_about() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let gate = Gate::new();
    shop.tills.tripay.fault(Operation::Read, Fault::Hold(gate.clone()));
    let (pay, customer) = (shop.pay.clone(), budi.customer.clone());
    let look = tokio::spawn(async move { pay.view(&customer, id, true).await });
    gate.reached().await;
    // The other server is told, but cannot ask. Then the old answer comes: nothing was paid when it was written.
    shop.tills.tripay.fault(Operation::Read, Fault::Close);
    other.notify(other.tills.tripay.callback(id.as_str()).state(PayState::Paid), "tripay").await;
    gate.open();
    assert!(look.await.unwrap().unwrap().told_at.is_some());
    shop.later(MINUTE);
    shop.pay.poll_due().await;
    assert_eq!(shop.pay.view(&budi.customer, id, false).await.unwrap().told_at, None);
}

#[tokio::test]
async fn an_old_paid_after_a_refund_adds_no_credit() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let gate = Gate::new();
    shop.tills.tripay.pay(id.as_str());
    shop.tills.tripay.fault(Operation::Read, Fault::Hold(gate.clone()));
    let callback = shop.tills.tripay.callback(id.as_str()).to(&shop.webhook("tripay"));
    let task = tokio::spawn(async move { callback.send().await });
    gate.reached().await;
    shop.tills.tripay.set(id.as_str(), PayState::Refunded);
    other.notify(other.tills.tripay.callback(id.as_str()), "tripay").await;
    gate.open();
    task.await.unwrap();
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("pending", 0));
    // Paid again after the refund: that is new.
    shop.paid(id).await;
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", 100_000));
}
