//! Whatever happened in an account, its floor and its statement add up.

use std::time::Duration;

use blance_common::{Ms, Zone, random_base62};
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_store::StoreError;
use blance_store::ledger::{self, Debit, DebitFor};
use blance_testkit::TestDb;
use blance_views::{Period, date};
use proptest::prelude::*;

use crate::RP;

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Whole rupiah.
    Credit(i64),
    /// As much of this as is free.
    Take(i64),
    /// Which key, and what it costs.
    Request(usize, u64),
    /// Which key, and what it holds.
    Hold(usize, u64),
    /// Hours.
    Wait(u64),
    /// Which key gets which cap.
    Cap(usize, i64),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => (1_i64..200_000).prop_map(Step::Credit),
        1 => (1_i64..50_000).prop_map(Step::Take),
        6 => (0_usize..3, 1_u64..5_000).prop_map(|(key, cost)| Step::Request(key, cost)),
        1 => (0_usize..3, 1_u64..3_000).prop_map(|(key, hold)| Step::Hold(key, hold)),
        5 => prop_oneof![1_u64..30, 100_u64..400].prop_map(Step::Wait),
        1 => (0_usize..3, 1_i64..90_000).prop_map(|(key, cap)| Step::Cap(key, cap)),
    ]
}

const ZONES: [&str; 4] = ["Asia/Jakarta", "America/New_York", "Pacific/Auckland", "Pacific/Honolulu"];

async fn run(zone: &str, steps: Vec<Step>) {
    let db = TestDb::new();
    let buyer = db.customer_with("rina", |new| new.zone = zone.to_owned()).await;
    let provider = db.provider_with("Anthropic", |_| ()).await;
    let model = db.model("m", provider).await;
    let mut keys = Vec::new();
    for period in [CapPeriod::Total, CapPeriod::Day, CapPeriod::Month] {
        keys.push(db.key_with(&buyer, |new| (new.cap, new.period) = (RP(400_000), period)).await);
    }
    for step in steps {
        let money = {
            let user = buyer.user;
            db.read(move |c| ledger::wallet(c, user)).await
        };
        let free = u64::try_from((money.balance - money.held).whole_rupiah()).unwrap();
        match step {
            Step::Credit(rupiah) => db.credit(buyer.user, RP(rupiah)).await,
            Step::Take(rupiah) => {
                let (user, amount) = (buyer.user, RP(rupiah.min(i64::try_from(free).unwrap())));
                if amount.is_positive() {
                    db.write(move |tx| {
                        tx.execute("INSERT INTO notes (at, text) VALUES (?1, 'for a test')", [tx.now()])?;
                        let why = DebitFor::Take { form: random_base62(22), note: tx.last_insert_rowid() };
                        ledger::debit(tx, &Debit { user, why, amount, actor: "operator:test".to_owned() })
                            .map_err(|error| StoreError::Unreadable(error.to_string()))
                    })
                    .await;
                }
            }
            Step::Request(key, cost) | Step::Hold(key, cost) => {
                let id = keys[key].row;
                let left = db.read(move |c| ledger::key_money(c, id, c.now())).await.left.whole_rupiah();
                let cost = cost.min(free).min(u64::try_from(left).unwrap());
                if cost > 0 && matches!(step, Step::Request(..)) {
                    db.request(&keys[key], &model, cost).await;
                } else if cost > 0 {
                    db.hold(&keys[key], &model, cost).await;
                }
            }
            Step::Wait(hours) => {
                db.later(Duration::from_secs(hours * 3_600 + 61));
            }
            Step::Cap(key, cap) => {
                let id = keys[key].row;
                db.write(move |tx| ledger::set_cap(tx, id, RP(cap), CapPeriod::Total, tx.now())).await;
            }
        }
    }
    check(&db, &buyer.customer, keys.iter().map(|key| key.id).collect()).await;
}

async fn check(db: &TestDb, who: &blance_accounts::Customer, keys: Vec<blance_common::Id<blance_common::Key>>) {
    let (now, me) = (db.store.now(), who.clone());
    let floor = db.read(move |c| blance_views::floor(c, &me)).await;
    assert_eq!(floor.difference(), Micros::ZERO, "{floor:#?}");
    assert!(!floor.opening_idr_micro.is_negative() && !floor.before_idr_micro.is_negative(), "{floor:#?}");
    assert!((1..=31).contains(&floor.days.len()));
    assert_eq!(floor.start, floor.days[0].starts_at);
    assert!(floor.days.is_sorted_by_key(|day| day.starts_at));
    assert_eq!(floor.days.last().unwrap().date, date(&who.zone, now), "today is the last day");
    for spend in floor.days.iter().flat_map(|day| &day.spent) {
        assert!(floor.keys.iter().any(|key| key.id == spend.key_id), "a key without a name");
    }
    // From the other side: what the ledger and the requests say about the first moment.
    let start = floor.start.get();
    let before = db.one::<Micros>(format!("SELECT coalesce(sum(amount), 0) FROM ledger WHERE at < {start}")).await
        - db.one::<Micros>(format!("SELECT coalesce(sum(cost), 0) FROM requests WHERE started_at < {start}")).await;
    assert_eq!(floor.opening_idr_micro, before + floor.before_idr_micro);

    // The tile engine has the same rule for the first day; every client draws from the same facts.
    let day = async |sql: &str| {
        let at = db.one::<Option<Ms>>(format!("SELECT {sql}(at) FROM ledger WHERE amount > 0")).await;
        at.map(|at| tile_day(&date(&who.zone, at)))
    };
    if let Some(first) = day("min").await {
        let today = tile_day(&date(&who.zone, now));
        let begins = blance_tiles::first_day(today, Some(first), day("max").await);
        assert_eq!(tile_day(&floor.days[0].date), begins);
    }

    for key in keys {
        let me = who.clone();
        let floor = db.read(move |c| blance_views::key_floor(c, &me, key)).await;
        assert_eq!(floor.difference(), Micros::ZERO, "{floor:#?}");
        assert!(!floor.free_idr_micro.is_negative() && !floor.before_idr_micro.is_negative(), "{floor:#?}");
        assert!((1..=31).contains(&floor.days.len()));
    }
    for period in [Period::Last(1), Period::WEEK, Period::All] {
        let me = who.clone();
        let statement = db.read(move |c| blance_views::statement(c, &me, period)).await;
        assert_eq!(statement.closing_idr_micro, db.one::<Micros>("SELECT balance FROM wallets").await);
        assert!(!statement.opening_idr_micro.is_negative());
        assert!(statement.lines.iter().all(|line| !line.balance_idr_micro.is_negative()), "{statement:#?}");
        assert_eq!(
            statement.opening_idr_micro + statement.came_in_idr_micro
                - statement.taken_idr_micro
                - statement.spent_idr_micro,
            statement.closing_idr_micro
        );
    }
}

fn tile_day(date: &str) -> blance_tiles::Day {
    let parts: Vec<u32> = date.split('-').map(|n| n.parse().unwrap()).collect();
    blance_tiles::Day::from_ymd(i32::try_from(parts[0]).unwrap(), parts[1], parts[2])
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    #[test]
    fn a_floor_always_adds_up(zone in 0..ZONES.len(), steps in prop::collection::vec(step(), 1..30)) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(run(ZONES[zone], steps));
    }
}

#[tokio::test]
async fn the_floor_begins_with_the_last_credit_and_never_more_than_31_days_ago() {
    let day = Duration::from_secs(86_400);
    let start = async |waits: &[u32]| {
        let db = TestDb::new();
        let buyer = db.customer("rina").await;
        for wait in waits {
            db.credit(buyer.user, RP(10_000)).await;
            db.later(day * *wait);
        }
        let floor = db.read(move |c| blance_views::floor(c, &buyer.customer)).await;
        floor.days.len()
    };
    assert_eq!(start(&[]).await, 1, "nothing to look back at");
    assert_eq!(start(&[0]).await, 1, "credit of today");
    assert_eq!(start(&[3]).await, 4, "the first credit was three days ago");
    assert_eq!(start(&[20, 2]).await, 7, "a week, although there was credit before");
    assert_eq!(start(&[5, 12]).await, 13, "back to the last credit");
    assert_eq!(start(&[50]).await, 31, "never more than 31 days");
}

#[tokio::test]
async fn a_forecast_needs_two_days_and_looks_no_further_than_thirty() {
    let db = TestDb::new();
    let buyer = db.customer_with("rina", |new| new.credit = RP(100_000)).await;
    let provider = db.provider_with("Anthropic", |_| ()).await;
    let model = db.model("m", provider).await;
    let key = db.key(&buyer).await;
    let floor = async || {
        let who = buyer.customer.clone();
        db.read(move |c| blance_views::floor(c, &who)).await
    };
    let first = floor().await;
    assert!(first.too_early && first.lasts_until.is_none() && first.pace_idr_micro.is_zero());
    db.request(&key, &model, 7_000).await;
    db.later(Duration::from_secs(47 * 3_600));
    let young = floor().await;
    assert_eq!((young.too_early, young.lasts_until, young.pace_idr_micro), (true, None, RP(1_000)));
    db.later(Duration::from_secs(3_600));
    let old = floor().await;
    assert_eq!((old.too_early, old.lasts_until), (false, None), "93 days is more than anybody knows");
    db.request(&key, &model, 23_000).await;
    let fast = floor().await;
    let days = fast.lasts_until.map(|at| (at.get() - Zone::jakarta().day_start(fast.now).get()) / 86_400_000);
    assert_eq!(days, Some(70_000 * 7 / 30_000));
    db.later(Duration::from_secs(8 * 86_400));
    let quiet = floor().await;
    assert_eq!((quiet.pace_idr_micro, quiet.lasts_until), (RP(0), None::<Ms>));
}
