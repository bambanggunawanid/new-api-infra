//! Credit that is nearly gone, and what Home and the list of keys say about it.

use std::time::Duration;

use blance_common::Zone;
use blance_shapes::{Code, KeyState};
use blance_testkit::NewRefusals;
use blance_views::{KeyFilter, Low, MoreKeys, StatusWord};

use crate::shop::{Shop, shop};
use crate::{RP, shown};

/// Refuses a request of `my-app` for want of credit, as the relay does: it could have cost `needed`.
async fn refuse(shop: &Shop, needed: i64) {
    let at = vec![shop.db.store.now()];
    let (key, code, model) = (Some(shop.key.row), Code::BalanceExhausted, shop.model.slug.clone());
    let new = NewRefusals { key, code, model, at, tokens: None, limit: None, needed: Some(RP(needed)), left: None };
    shop.db.refusals(shop.rina.user, new).await;
}

#[tokio::test]
async fn a_few_rupiah_are_no_credit_when_the_last_request_did_not_fit() {
    let shop = shop().await;
    // Rp 7.142 a day, and Rp 2 are left.
    let more = shop.db.key(&shop.rina).await;
    shop.db.request(&shop.key, &shop.model, 49_998).await;
    shop.db.request(&more, &shop.model, 50_000).await;
    let home = shop.home().await;
    assert_eq!((home.status.is, shown(home.balance.balance_idr_micro)), (StatusWord::Working, "Rp 2".to_owned()));
    shop.db.later(Duration::from_secs(60));
    refuse(&shop, 1_076).await;
    let home = shop.home().await;
    assert_eq!((home.status.is, home.status.needed_idr_micro), (StatusWord::Refusing, Some(RP(1_076))));
    assert_eq!(home.low, Some(Low::TooLow));
    let keys = shop.keys(KeyFilter::default()).await;
    assert!(keys.rows.iter().filter(|row| row.works()).all(|row| row.waits && row.reaches_on.is_none()));
    assert!(keys.counts.waiting > 0);
    // Enough for that request again.
    shop.db.credit(shop.rina.user, RP(1_074)).await;
    let home = shop.home().await;
    assert_eq!((home.status.is, home.status.needed_idr_micro), (StatusWord::Working, None));
    assert_eq!(shop.keys(KeyFilter::default()).await.counts.waiting, 0);
}

#[tokio::test]
async fn one_large_request_that_did_not_fit_stops_no_key() {
    let shop = shop().await;
    shop.db.request(&shop.key, &shop.model, 7_000).await;
    shop.db.later(Duration::from_secs(60));
    refuse(&shop, 500_000).await;
    let home = shop.home().await;
    assert_eq!((home.status.is, home.low), (StatusWord::Short, None));
    assert_eq!(shop.keys(KeyFilter::default()).await.counts.waiting, 0);
    shop.db.later(Duration::from_secs(60));
    shop.db.request(&shop.key, &shop.model, 10).await;
    assert_eq!(shop.home().await.status.is, StatusWord::Working, "a smaller one was answered since");
}

#[tokio::test]
async fn home_says_how_many_keys_it_leaves_out() {
    let shop = shop().await;
    for n in 0..7 {
        let key = shop.db.key_with(&shop.rina, |new| (new.name, new.cap) = (format!("k{n}"), RP(1_000))).await;
        shop.db.request(&key, &shop.model, if n == 0 { 1_000 } else { 900 }).await;
    }
    let home = shop.home().await;
    assert_eq!(home.problems.len(), 5);
    assert_eq!(home.more_keys, Some(MoreKeys { count: 2, state: Some(KeyState::NearCap) }));
}

#[tokio::test]
async fn a_key_that_ends_before_its_cap_is_reached_says_so() {
    let shop = shop().await;
    let end = Zone::jakarta().day_start_plus(shop.db.store.now(), 4);
    let key = shop.db.key_with(&shop.rina, |new| (new.cap, new.expires_at) = (RP(80_000), Some(end))).await;
    shop.db.request(&key, &shop.model, 30_000).await;
    shop.db.later(Duration::from_secs(2 * 86_400));
    shop.db.request(&key, &shop.model, 100).await;
    let row = shop.page(&key).await.row;
    assert!(row.ends_first && row.reaches_on.is_none(), "{row:?}");
}
