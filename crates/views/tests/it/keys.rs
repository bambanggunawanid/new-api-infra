//! What the pages say about keys: when one runs out, what stopped it, how it is found.

use std::time::Duration;

use blance_common::Ms;
use blance_money::Ask;
use blance_shapes::{CapPeriod, KeyState};
use blance_store::ledger::{self, Admission};
use blance_store::names::StateBy;
use blance_views::{KeyFilter, KeyOrder, Problem};
use serde_json::json;

use crate::RP;
use crate::shop::{shop, shop_with};

const HOUR: u64 = 3_600;
const DAY: u64 = 86_400;

#[tokio::test]
async fn a_key_is_found_by_its_whole_name() {
    let shop = shop_with(1_000_000).await;
    let name = "Production web shop, server 2";
    shop.db.key_with(&shop.rina, |new| new.name = name.to_owned()).await;
    let found = async |text: &str| shop.keys(KeyFilter { text: text.to_owned(), ..KeyFilter::default() }).await.found;
    assert_eq!(found("Production web shop").await, 1);
    assert_eq!(found(name).await, 1, "{} characters", name.len());
}

#[tokio::test]
async fn a_key_is_found_by_the_whole_id_of_its_model() {
    let shop = shop_with(1_000_000).await;
    let models = Some(vec!["claude-haiku-4-5-20251001".to_owned()]);
    shop.db.key_with(&shop.rina, |new| new.models = models).await;
    let found = async |text: &str| shop.keys(KeyFilter { text: text.to_owned(), ..KeyFilter::default() }).await.found;
    assert_eq!(found("claude-haiku-4-5").await, 1);
    assert_eq!(found("claude-haiku-4-5-20251001").await, 1);
}

#[tokio::test]
async fn the_floor_of_a_key_with_a_daily_cap_does_not_say_that_it_runs_out() {
    let shop = shop_with(1_000_000).await;
    let daily = shop.db.key_with(&shop.rina, |new| (new.cap, new.period) = (RP(10_000), CapPeriod::Day)).await;
    for _ in 0..6 {
        shop.db.request(&daily, &shop.model, 4_000).await;
        shop.db.later(Duration::from_secs(DAY));
    }
    shop.db.request(&daily, &shop.model, 4_000).await;
    let page = shop.page(&daily).await;
    assert_eq!((page.row.reaches_on, page.row.key.left_idr_micro), (None, RP(6_000)));
    let floor = shop.key_floor(&daily).await;
    assert_eq!(floor.lasts_until, None, "it starts again at {:?}", page.row.key.period_ends_at);
}

#[tokio::test]
async fn the_floor_of_a_paused_key_makes_no_forecast() {
    let shop = shop_with(1_000_000).await;
    shop.db.request(&shop.key, &shop.model, 14_000).await;
    shop.db.later(Duration::from_secs(3 * DAY));
    shop.db.sql(format!("UPDATE api_keys SET state = 'paused' WHERE id = {}", shop.key.row.0)).await;
    assert_eq!(shop.page(&shop.key).await.row.reaches_on, None);
    assert_eq!(shop.key_floor(&shop.key).await.lasts_until, None);
}

#[tokio::test]
async fn no_forecast_for_a_key_whose_first_spending_is_an_hour_old() {
    let shop = shop_with(1_000_000).await;
    shop.db.request(&shop.key, &shop.model, 42_000).await;
    shop.db.later(Duration::from_secs(HOUR));
    assert!(shop.key_floor(&shop.key).await.too_early);
    let row = shop.page(&shop.key).await.row;
    let problems = shop.home().await.problems;
    let Some(Problem::KeyNearCap { key, .. }) = problems.first() else { panic!("{problems:?}") };
    assert_eq!((row.reaches_on, key.reaches_on), (None, None), "the same page says that it is too early to say");
}

#[tokio::test]
async fn an_amount_to_raise_a_new_key_by_promises_no_days() {
    let shop = shop_with(1_000_000).await;
    shop.db.request(&shop.key, &shop.model, 42_000).await;
    shop.db.later(Duration::from_secs(HOUR));
    let offers = async || shop.page(&shop.key).await.raise.iter().map(|r| (r.add_idr, r.days)).collect::<Vec<_>>();
    // Rp 42.000 in an hour: less than Rp 50.000 more would not last a day.
    assert_eq!(offers().await[0], (50_000, None));
    shop.db.request(&shop.key, &shop.model, 8_000).await;
    assert_eq!(shop.page(&shop.key).await.row.key.state, KeyState::AtCap);
    assert_eq!(offers().await[0], (50_000, None), "the same key at its cap offers the same");
}

#[tokio::test]
async fn an_amount_added_to_a_daily_cap_is_not_used_up_after_some_days() {
    let shop = shop_with(1_000_000).await;
    let daily = shop.db.key_with(&shop.rina, |new| (new.cap, new.period) = (RP(10_000), CapPeriod::Day)).await;
    for n in 0..5 {
        if n > 0 {
            shop.db.later(Duration::from_secs(DAY));
        }
        shop.db.request(&daily, &shop.model, 10_000).await;
    }
    let page = shop.page(&daily).await;
    assert_eq!(page.row.key.state, KeyState::AtCap);
    let days: Vec<_> = page.raise.iter().map(|raise| (raise.add_idr, raise.days)).collect();
    assert!(days.iter().all(|(_, days)| days.is_none()), "the cap starts again every midnight: {days:?}");
}

#[tokio::test]
async fn what_keys_may_spend_leaves_out_keys_that_cannot() {
    let shop = shop_with(1_000_000).await;
    let add = async |cap: i64, change: &str| {
        let key = shop.db.key_with(&shop.rina, |new| new.cap = RP(cap)).await;
        shop.db.sql(format!("UPDATE api_keys SET {change} WHERE id = {}", key.row.0)).await;
    };
    add(900_000, "state = 'paused'").await;
    add(800_000, "state = 'blocked'").await;
    add(700_000, "expires_at = 5").await;
    let keys = shop.keys(KeyFilter::default()).await;
    assert_eq!(keys.may_spend_idr_micro, RP(50_000), "one key works, with a cap of Rp 50.000");
}

#[tokio::test]
async fn refused_since_it_stopped_does_not_count_what_was_refused_before() {
    let shop = shop_with(1_000_000).await;
    let key = shop.db.key_with(&shop.rina, |new| new.cap = RP(1_000)).await;
    shop.db.request(&key, &shop.model, 1_000).await;
    let start = shop.db.store.now();
    shop.refuse(&key, (0..5).map(|n| Ms::new(start.get() + n)).collect()).await;
    shop.db.later(Duration::from_secs(600));
    let row = key.row;
    shop.db.write(move |tx| ledger::set_cap(tx, row, RP(2_000), CapPeriod::Total, tx.now())).await;
    shop.db.request(&key, &shop.model, 1_000).await;
    shop.db.later(Duration::from_secs(600));
    let ask = Ask { input: RP(100), output_rate: 1, asked: 10, floor: 10 };
    assert!(matches!(shop.ask(&key, ask).await, Admission::Refused(_)));
    shop.refuse(&key, vec![shop.db.store.now()]).await;
    let page = shop.page(&key).await;
    assert_eq!(page.row.stopped_at, Some(shop.db.store.now()));
    let story = page.story.unwrap();
    assert_eq!(
        (page.row.refused, story.refused_count),
        (1, 1),
        "first shown refusal at {:?}, stopped at {:?}",
        story.refused[0].first_at,
        story.stopped_at
    );
}

#[tokio::test]
async fn a_key_whose_cap_was_lowered_today_did_not_stop_five_days_ago() {
    let shop = shop_with(1_000_000).await;
    shop.db.request(&shop.key, &shop.model, 5_000).await;
    let used = shop.db.store.now();
    shop.db.later(Duration::from_secs(5 * DAY));
    let row = shop.key.row;
    shop.db.write(move |tx| ledger::set_cap(tx, row, RP(4_000), CapPeriod::Total, tx.now())).await;
    let page = shop.page(&shop.key).await;
    assert_eq!(page.row.key.state, KeyState::AtCap);
    assert_eq!((page.row.stopped_at, page.story), (None, None), "no request stopped it, the last one was at {used:?}");
}

#[tokio::test]
async fn the_largest_request_of_what_stopped_a_key_fits_under_its_cap() {
    let shop = shop_with(1_000_000).await;
    let key = shop.db.key_with(&shop.rina, |new| (new.cap, new.period) = (RP(90_000), CapPeriod::Day)).await;
    shop.db.request(&key, &shop.model, 80_000).await;
    shop.db.later(Duration::from_secs(DAY));
    let row = key.row;
    shop.db.write(move |tx| ledger::set_cap(tx, row, RP(10_000), CapPeriod::Day, tx.now())).await;
    for _ in 0..10 {
        shop.db.request(&key, &shop.model, 1_000).await;
    }
    let story = shop.page(&key).await.story.unwrap();
    assert_eq!((story.requests, story.steps.last().unwrap().spent_idr_micro), (10, RP(10_000)));
    assert_eq!(story.largest_idr_micro, RP(1_000), "of the ten requests that the line stands for");
}

#[tokio::test]
async fn every_state_of_a_key_has_its_place_in_the_list() {
    let shop = shop().await;
    let db = &shop.db;
    let named = async |name: &str, cap: i64| {
        db.key_with(&shop.rina, |new| (new.name, new.cap) = (name.to_owned(), RP(cap))).await
    };
    let near = named("near", 1_000).await;
    db.request(&near, &shop.model, 900).await;
    let full = named("full", 1_000).await;
    db.request(&full, &shop.model, 1_000).await;
    let old = named("old", 1_000).await;
    db.sql(format!("UPDATE api_keys SET expires_at = {} WHERE id = {}", db.store.now().get(), old.row.0)).await;
    let paused = named("paused", 1_000).await;
    db.sql(format!("UPDATE api_keys SET state = 'paused' WHERE id = {}", paused.row.0)).await;
    let blocked = named("blocked", 1_000).await;
    db.sql(format!("UPDATE api_keys SET state = 'blocked', state_at = 5 WHERE id = {}", blocked.row.0)).await;
    let gone = named("gone", 1_000).await;
    db.write(move |tx| ledger::close_key(tx, gone.row, StateBy::Customer, None)).await;
    db.request(&shop.key, &shop.model, 10).await;

    let keys = shop.keys(KeyFilter::default()).await;
    let names: Vec<_> = keys.rows.iter().map(|row| row.key.name.as_str()).collect();
    assert_eq!(
        names,
        ["blocked", "full", "near", "old", "my-app", "paused"],
        "an expired key refuses requests, so it stands before those that work"
    );
    assert_eq!((keys.counts.stopped(), keys.counts.expired, keys.counts.paused, keys.counts.all), (2, 1, 1, 6));
    assert_eq!(keys.rows[1].stopped_at, keys.rows[1].key.last_used_at, "nothing was refused yet");
    assert!(keys.rows[0].needs_me() && !keys.rows[3].needs_me());
    let newest = shop.keys(KeyFilter { order: KeyOrder::Newest, ..KeyFilter::default() }).await;
    assert_eq!(newest.rows[0].key.name, "blocked");
    let only = shop.keys(KeyFilter { state: Some(KeyState::NearCap), ..KeyFilter::default() }).await;
    assert_eq!((only.found, only.counts.all), (1, 6));
    let found = shop.keys(KeyFilter { text: " NEA ".to_owned(), ..KeyFilter::default() }).await;
    assert_eq!(found.rows[0].key.id, near.id);
    let last = shop.keys(KeyFilter { page: 99, per_page: 4, ..KeyFilter::default() }).await;
    assert_eq!((last.page, last.pages, last.rows.len()), (2, 2, 2), "PAR-073: past the end is the last page");
    let kinds: Vec<_> = shop.home().await.problems.iter().map(|p| json!(p)["is"].clone()).collect();
    assert_eq!(kinds, ["key_blocked", "key_at_cap", "key_near_cap"]);
}

#[tokio::test]
async fn a_key_reaches_its_cap_only_if_its_period_does_not_start_again_first() {
    let shop = shop().await;
    let period = blance_shapes::CapPeriod::Day;
    let daily = shop.db.key_with(&shop.rina, |new| (new.cap, new.period) = (RP(10_000), period)).await;
    shop.db.request(&daily, &shop.model, 5_000).await;
    shop.db.request(&shop.key, &shop.model, 20_000).await;
    shop.db.later(Duration::from_secs(2 * DAY));
    shop.db.request(&daily, &shop.model, 5_000).await;
    let keys = shop.keys(KeyFilter::default()).await;
    let row = |id| keys.rows.iter().find(|row| row.key.id == id).unwrap();
    assert_eq!(row(daily.id).reaches_on, None, "tomorrow it has a whole cap again");
    assert!(row(shop.key.id).reaches_on.is_some());
}
