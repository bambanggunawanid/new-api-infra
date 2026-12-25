//! Messages that are forged, about somebody else, or not true (E22).

use blance_testkit::pay::PayState;
use blance_testkit::{Fault, pay::Operation};

use crate::{ALL, By, Shop};

#[tokio::test]
async fn e22_nothing_that_is_forged_wrong_or_unknown_adds_credit_and_every_answer_is_the_right_one() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        let paid = shop.till().callback(&order).state(PayState::Paid);
        let merchant = if by == By::Duitku { "merchantCode" } else { "type" };
        // A wrong signature is refused, in the way in which each provider wants to hear it.
        let refused = match by {
            By::Tripay => 200,
            By::Duitku => 401,
            By::Oxapay => 400,
        };
        for (what, callback, status) in [
            ("forged", paid.clone().forged(), refused),
            ("unsigned", paid.clone().unsigned(), refused),
            ("altered on the way", paid.clone().altered_after_signing(), refused),
            ("the provider itself says: not paid", paid.clone(), 200),
            ("another amount", paid.clone().amount(1), 200),
            ("an order that nobody knows", paid.clone().order("TU-20261223-222222"), 200),
            ("no order number", paid.clone().order("hello"), 200),
            ("another reference", paid.clone().reference("T-OTHER"), 200),
        ] {
            let reply = callback.send().await;
            assert_eq!(reply.status, status, "{by:?}, {what}: {}", reply.body);
            // Whoever forges must not read that it worked. Each provider has a word for that, also where the status is 200.
            let is_forged = ["forged", "unsigned", "altered on the way"].contains(&what);
            if is_forged {
                assert_eq!((reply.body.as_str(), reply.content_type.as_str()), by.no_signature(), "{by:?}, {what}");
            }
            assert_eq!((shop.state(&order).await.as_str(), shop.balance().await), ("pending", 0), "{by:?}, {what}");
        }
        // Of another merchant, or not about a payment at all.
        let foreign = paid.clone().change(move |body| body[merchant] = "DS2".into()).send().await;
        let wanted = if by == By::Duitku { refused } else { 200 };
        assert_eq!(foreign.status, wanted, "{by:?}: {foreign:?}");
        assert_eq!((shop.state(&order).await.as_str(), shop.balance().await), ("pending", 0), "{by:?}");

        // The answer of the provider itself is about something else: never credited.
        for (what, field) in [("another order", 0), ("another reference", 1)] {
            let field = match (by, field) {
                (By::Tripay, 0) => "merchant_ref",
                (By::Tripay, _) => "reference",
                (By::Duitku, 0) => "merchantOrderId",
                (By::Duitku, _) => "reference",
                (By::Oxapay, 0) => "order_id",
                (By::Oxapay, _) => "track_id",
            };
            shop.till().pay(&order);
            shop.till().reads_as(&order, move |body| body[field] = "TU-20261223-222222".into());
            let reply = shop.tell(&order).await;
            // It would say the same again, so it is not asked to repeat itself.
            assert_eq!((reply.status, reply.body.as_str()), (200, by.thanks()), "{by:?}, {what}");
            assert_eq!((shop.state(&order).await.as_str(), shop.balance().await), ("pending", 0), "{by:?}, {what}");
        }
        assert_eq!(shop.count("ledger").await, 0, "{by:?}");
        shop.is_sound().await;
    }
}

#[tokio::test]
async fn e22_another_amount_or_currency_waits_for_an_operator() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        shop.till().pay(&order);
        let amount = if by == By::Oxapay { "currency" } else { "amount" };
        let value: serde_json::Value = if by == By::Oxapay { "USD".into() } else { 40_000.into() };
        shop.till().reads_as(&order, move |body| body[amount] = value.clone());
        assert_eq!(shop.tell(&order).await.body, by.thanks(), "{by:?}");
        shop.is_state(&order, "needs_review").await;
        // The operator reads what is wrong.
        let why = shop.text(format!("SELECT review_reason FROM orders WHERE id = '{order}'")).await;
        assert_eq!(why, format!("{amount}_mismatch"), "{by:?}");
        assert_eq!((shop.balance().await, shop.count("ledger").await), (0, 0), "{by:?}");
        assert_eq!(shop.count("outbox WHERE kind = 'order_review'").await, 1, "{by:?}: an operator is told");
        shop.is_sound().await;
    }
}

#[tokio::test]
async fn e22_while_a_provider_does_not_answer_it_is_asked_to_repeat_itself_and_nothing_is_lost() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let order = shop.order().await;
        shop.till().pay(&order);
        shop.till().fault(Operation::Read, Fault::Status(500, String::new()));
        let reply = shop.tell(&order).await;
        assert!(![502, 504].contains(&reply.status), "{by:?}: {reply:?}");
        assert_ne!(reply.body, by.thanks(), "{by:?}: it has to send the message again");
        assert_eq!(shop.balance().await, 0, "{by:?}: a message alone is worth nothing");
        assert_eq!(shop.tell(&order).await.body, by.thanks());
        shop.is_state(&order, "credited").await;
        assert_eq!(shop.balance().await, 100_000, "{by:?}");
        shop.is_sound().await;
    }
}
