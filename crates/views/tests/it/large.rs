//! A service with forty days of work: sums, speed and pages on 100 000 requests. One test, because it takes a while to
//! make them.

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use blance_accounts::Customer;
use blance_common::{Id, Ms, OrderId, Req, wib};
use blance_money::Micros;
use blance_shapes::OrderState;
use blance_store::StoreError;
use blance_testkit::{Large, TestDb};
use blance_views::{
    Cursor, Entry, GroupBy, KeyFilter, Period, RequestFilter, RequestPage, StateFilter, ops, receipt, request,
    request_rows, requests,
};

use crate::speed::fast;

#[tokio::test]
async fn a_hundred_thousand_requests() {
    let db = TestDb::new();
    let start = Instant::now();
    let large = db.large(100_000).await;
    println!("100 000 requests in {:?}", start.elapsed());
    db.is_sound().await;
    for buyer in &large.buyers[..5] {
        sums(&db, &db.customer_now(buyer.user).await).await;
    }
    let who = db.customer_now(large.buyers[0].user).await;
    customer(&db, &large, &who).await;
    pages(&db, &large, &who).await;
    operators(&db, &large).await;
}

/// Every sum of a customer equals the rows it stands for, in the time zone of the account.
async fn sums(db: &TestDb, who: &Customer) {
    let name = who.username.clone();
    for period in [Period::Last(1), Period::WEEK, Period::Last(30), Period::All] {
        let me = who.clone();
        let list =
            db.read(move |c| requests(c, &me, &RequestFilter { period, ..RequestFilter::default() }, None, 10)).await;
        let (from, to) = (list.span.from.get(), list.span.to.get());
        let of = format!("FROM requests WHERE user_id = {} AND started_at >= {from} AND started_at < {to}", who.user.0);
        let count = db.one::<i64>(format!("SELECT count(*) {of} AND state <> 'running'")).await.unsigned_abs();
        let cost = db.one::<Micros>(format!("SELECT coalesce(sum(cost), 0) {of}")).await;
        assert_eq!((list.totals.usage.requests, list.totals.usage.cost_idr_micro), (count, cost), "{name} {period:?}");
        let refused = format!(
            "SELECT coalesce(sum(count), 0) FROM refusals WHERE user_id = {} AND hour >= {from} AND hour < {to}",
            who.user.0
        );
        assert_eq!(list.totals.refused, db.one::<i64>(refused).await.unsigned_abs());
        let days: Micros = list.days.iter().map(|d| d.usage.cost_idr_micro).sum();
        let bars: Micros = list.bars.iter().map(|b| b.cost_idr_micro).sum();
        assert_eq!((days, bars), (cost, cost));
        assert_eq!(list.bars.iter().map(|b| b.requests).sum::<u64>(), count + list.totals.refused);

        // States together are everything.
        let mut parts = 0;
        for state in [StateFilter::Ok, StateFilter::Cut, StateFilter::Left, StateFilter::Stopped, StateFilter::Failed] {
            let me = who.clone();
            let filter = RequestFilter { period, state: Some(state), ..RequestFilter::default() };
            parts += db.read(move |c| requests(c, &me, &filter, None, 1)).await.totals.usage.requests;
        }
        assert_eq!(parts, count, "{name} {period:?}");

        for by in [GroupBy::Day, GroupBy::Model, GroupBy::Key] {
            let me = who.clone();
            let report = db.read(move |c| blance_views::usage(c, &me, period, by, None, None)).await;
            assert_eq!((report.total.cost_idr_micro, report.total.requests), (cost, count), "{by:?}");
        }
        // Balance before and after, and everything between.
        let me = who.clone();
        let statement = db.read(move |c| blance_views::statement(c, &me, period)).await;
        let balance = db.one::<Micros>(format!("SELECT balance FROM wallets WHERE user_id = {}", who.user.0)).await;
        assert_eq!(statement.closing_idr_micro, balance);
        assert_eq!(statement.spent_idr_micro, cost);
        let ledger = db
            .one::<Micros>(format!(
                "SELECT coalesce(sum(amount), 0) FROM ledger WHERE user_id = {} AND at < {from}",
                who.user.0
            ))
            .await;
        let before = db
            .one::<Micros>(format!(
                "SELECT coalesce(sum(cost), 0) FROM requests WHERE user_id = {} AND started_at < {from}",
                who.user.0
            ))
            .await;
        assert_eq!(statement.opening_idr_micro, ledger - before, "{name} {period:?}");
        assert!(statement.lines.iter().all(|line| !line.balance_idr_micro.is_negative()));
    }
    let me = who.clone();
    let floor = db.read(move |c| blance_views::floor(c, &me)).await;
    assert_eq!(floor.difference(), Micros::ZERO, "{name}");
    let spent: Micros = floor.days.iter().flat_map(|d| &d.spent).map(|s| s.amount_idr_micro).sum();
    let sql = format!(
        "SELECT sum(cost) FROM requests WHERE user_id = {} AND started_at >= {}",
        who.user.0,
        floor.start.get()
    );
    assert_eq!(spent, db.one::<Micros>(sql).await, "{name}");
}

async fn customer(db: &TestDb, large: &Large, who: &Customer) {
    let me = who.clone();
    let home = fast(db, "home", move |c| blance_views::home(c, &me)).await;
    assert_eq!((home.floor.difference(), home.running.len()), (Micros::ZERO, 2));
    let me = who.clone();
    fast(db, "frame", move |c| blance_views::frame(c, &me)).await;
    let me = who.clone();
    let keys = fast(db, "keys", move |c| blance_views::keys(c, &me, &KeyFilter::default())).await;
    assert_eq!(keys.found, 6, "the seventh was deleted");
    let (me, id) = (who.clone(), large.keys[0][0].id);
    for days in [7, 30] {
        let me = me.clone();
        fast(db, "one key", move |c| blance_views::key(c, &me, id, days)).await;
    }
    let me = who.clone();
    fast(db, "floor of a key", move |c| blance_views::key_floor(c, &me, id)).await;

    let me = who.clone();
    let month = RequestFilter { period: Period::Last(30), ..RequestFilter::default() };
    let filter = month.clone();
    let bars = db.read(move |c| Ok(blance_views::requests(c, &me, &filter, None, 1)?.bars)).await;
    let (me, filter) = (who.clone(), month.clone());
    fast(db, "keys used", move |c| blance_views::keys_used(c, &me, &filter, &bars, 4)).await;
    let me = who.clone();
    fast(db, "models used", move |c| blance_views::models_used(c, &me, &month)).await;
    let me = who.clone();
    fast(db, "status", move |c| blance_views::status(c, &me)).await;
    let me = who.clone();
    fast(db, "news", move |c| blance_views::changed_since(c, &me, c.now())).await;
    let me = who.clone();
    fast(db, "refused just now", move |c| blance_views::refused_since(c, &me, c.now())).await;

    let gone = large.keys[0][6].id;
    let model = |name: &str| Some(name.to_owned());
    let base = RequestFilter::default;
    let cause = Some("provider_timeout".to_owned());
    for (name, filter) in [
        ("requests, week", base()),
        ("requests, all", RequestFilter { period: Period::All, ..base() }),
        ("requests, today", RequestFilter { period: Period::Last(1), ..base() }),
        ("requests of a key", RequestFilter { period: Period::All, key: Some(id), ..base() }),
        ("requests of a deleted key", RequestFilter { period: Period::All, key: Some(gone), ..base() }),
        ("requests of a model", RequestFilter { period: Period::All, model: model("text-embedding-3"), ..base() }),
        ("key and model", RequestFilter { period: Period::All, key: Some(id), model: model("gpt-5"), ..base() }),
        (
            "deleted key and model",
            RequestFilter { period: Period::All, key: Some(gone), model: model("gpt-5"), ..base() },
        ),
        ("finished", RequestFilter { period: Period::All, state: Some(StateFilter::Ok), ..base() }),
        ("failed", RequestFilter { period: Period::All, state: Some(StateFilter::Failed), ..base() }),
        ("left", RequestFilter { period: Period::All, state: Some(StateFilter::Left), ..base() }),
        ("refused", RequestFilter { period: Period::All, state: Some(StateFilter::Refused), ..base() }),
        ("running", RequestFilter { state: Some(StateFilter::Running), ..base() }),
        ("one cause", RequestFilter { period: Period::All, cause: cause.clone(), ..base() }),
        ("one cause of a key", RequestFilter { period: Period::All, key: Some(id), cause, ..base() }),
        ("a model that does not exist", RequestFilter { model: model("no-such-model"), ..base() }),
    ] {
        let me = who.clone();
        let page = fast(db, name, move |c| requests(c, &me, &filter, None, 50)).await;
        let rows: usize = page.groups.iter().map(|g| g.rows.len()).sum();
        assert_eq!(rows == 0, name == "a model that does not exist", "{name}");
    }
    let me = who.clone();
    let one = db
        .one::<Id<Req>>(format!("SELECT public_id FROM requests WHERE user_id = {} LIMIT 1 OFFSET 40000", who.user.0))
        .await;
    fast(db, "one request", move |c| request(c, &me, one)).await;
    let me = who.clone();
    let refused =
        db.one::<Id<Req>>(format!("SELECT last_request FROM refusals WHERE user_id = {} LIMIT 1", who.user.0)).await;
    let found = fast(db, "a refused request", move |c| request(c, &me, refused)).await;
    assert!(matches!(found, RequestPage::Refused(_)));
    let me = who.clone();
    assert!(matches!(db.store.read(move |c| receipt(c, &me, refused)).await, Err(StoreError::NotFound(_))));

    for (name, period, by) in [
        ("usage by day, all", Period::All, GroupBy::Day),
        ("usage by model, month", Period::Last(30), GroupBy::Model),
        ("usage by key, month", Period::Last(30), GroupBy::Key),
    ] {
        let me = who.clone();
        fast(db, name, move |c| blance_views::usage(c, &me, period, by, None, None)).await;
    }
    let me = who.clone();
    fast(db, "statement, month", move |c| blance_views::statement(c, &me, Period::Last(30))).await;
    let me = who.clone();
    fast(db, "payments", move |c| blance_views::payments(c, &me, None, 10)).await;
    let me = who.clone();
    fast(db, "find", move |c| blance_views::find(c, &me, "gpt")).await;
    let me = who.clone();
    fast(db, "prices", move |c| blance_views::models(c, &me, me.country)).await;
    let me = who.clone();
    fast(db, "account", move |c| blance_views::account(c, &me)).await;
}

fn id_of(entry: &Entry) -> String {
    match entry {
        Entry::Request(line) => line.request.id.to_string(),
        Entry::Refused(group) => {
            format!("{:?} {} {} {}", group.key_id, group.first_at.get(), group.code, group.model)
        }
    }
}

/// Pages follow each other without a gap or a double, while new requests arrive and running ones end.
async fn pages(db: &TestDb, large: &Large, who: &Customer) {
    for (name, filter) in [
        ("everything", RequestFilter { period: Period::Last(2), ..RequestFilter::default() }),
        ("one model", RequestFilter { model: Some("gpt-5".to_owned()), ..RequestFilter::default() }),
        (
            "finished",
            RequestFilter { period: Period::Last(2), state: Some(StateFilter::Ok), ..RequestFilter::default() },
        ),
        ("failed", RequestFilter { state: Some(StateFilter::Failed), ..RequestFilter::default() }),
    ] {
        let read = async |after: Option<Cursor>| {
            let (me, filter) = (who.clone(), filter.clone());
            db.read(move |c| requests(c, &me, &filter, after.as_ref(), 137)).await
        };
        let first = read(None).await;
        let expected = first.totals.usage.requests + first.totals.running;
        let mut next = first.next.clone();
        let mut seen: Vec<Entry> = first.groups.into_iter().flat_map(|g| g.rows).collect();
        while let Some(cursor) = next {
            let cursor = Cursor::parse(&cursor.to_string());
            // Something new arrives between any two pages.
            db.request(&large.keys[0][1], &large.models[4], 7).await;
            let page = read(cursor).await;
            seen.extend(page.groups.into_iter().flat_map(|g| g.rows));
            next = page.next;
        }
        let ids: HashSet<String> = seen.iter().map(id_of).collect();
        assert_eq!(ids.len(), seen.len(), "{name}: a row came twice");
        let rows = seen.iter().filter(|e| matches!(e, Entry::Request(_))).count();
        assert_eq!(u64::try_from(rows).unwrap(), expected, "{name}: a row is missing");
        assert!(expected > 137, "{name} has only {expected} rows");
        let mut by_time: BTreeMap<Ms, usize> = BTreeMap::new();
        for entry in &seen {
            if let Entry::Request(line) = entry {
                *by_time.entry(line.request.at).or_default() += 1;
            }
        }
        if name == "everything" {
            assert!(by_time.values().any(|n| *n > 30), "many requests begin at the same moment");
        }
    }
    let me = who.clone();
    let rows = db.read(move |c| request_rows(c, &me, &RequestFilter::default(), None, 500)).await;
    assert_eq!((rows.rows.len(), rows.next.is_some()), (200, true), "a page has at most 200 rows");
}

/// Sums of everybody equal the rows, and the lists of the operators are as fast as those of the customers.
async fn operators(db: &TestDb, large: &Large) {
    let ayu = large.owner.operator.clone();
    let me = ayu.clone();
    let today = fast(db, "ops today", move |c| ops::today(c, &me)).await;
    let now = db.store.now();
    let day = wib::day_start(now).get();
    let cost = db.one::<Micros>(format!("SELECT sum(cost) FROM requests WHERE started_at >= {day}")).await;
    assert_eq!(today.today.spent_idr_micro, cost);
    let cost =
        db.one::<Micros>(format!("SELECT sum(cost) FROM requests WHERE started_at >= {}", day - 6 * 86_400_000)).await;
    assert_eq!(today.week.spent_idr_micro, cost);
    assert_eq!((today.customers, today.work.running), (8, 2));
    let me = ayu.clone();
    let margin = fast(db, "ops margin", move |c| ops::margin(c, &me, ops::Month::of(now))).await;
    let month = margin.month.from.get();
    for (sum, sql) in [
        (margin.total.spent_idr_micro, format!("SELECT sum(cost) FROM requests WHERE started_at >= {month}")),
        (margin.total.cost_idr_micro, format!("SELECT sum(provider_cost) FROM requests WHERE started_at >= {month}")),
        (margin.paid_in_idr_micro, format!("SELECT sum(credited) FROM orders WHERE credited_at >= {month}")),
        (margin.refunds_idr_micro, format!("SELECT sum(taken_back) FROM orders WHERE credited_at >= {month}")),
        (margin.fees_idr_micro, format!("SELECT sum(fee) FROM orders WHERE credited_at >= {month}")),
    ] {
        assert_eq!(sum, db.one::<Micros>(sql.clone()).await, "{sql}");
    }
    assert_eq!(margin.kept_idr_micro, margin.total.kept() - margin.fees_idr_micro - margin.refunds_idr_micro);
    assert_eq!(
        (today.month_sums.spent_idr_micro, today.fees_idr_micro),
        (margin.total.spent_idr_micro, margin.fees_idr_micro)
    );
    let me = ayu.clone();
    let providers =
        fast(db, "ops providers of a month", move |c| ops::provider_month(c, &me, ops::Month::of(now))).await;
    assert_eq!(providers.iter().map(|p| p.total.cost_idr_micro).sum::<Micros>(), margin.total.cost_idr_micro);
    let me = ayu.clone();
    let money = fast(db, "ops money", move |c| ops::money(c, &me)).await;
    let since = day - 29 * 86_400_000;
    let paid = db.one::<Micros>(format!("SELECT sum(credited) FROM orders WHERE credited_at >= {since}")).await;
    assert_eq!(money[2].came_in_idr_micro, paid);

    let base = ops::LogFilter::default;
    let month = Period::Last(30);
    for (name, filter) in [
        ("ops log, today", base()),
        ("ops log, month", ops::LogFilter { period: month, ..base() }),
        ("ops log of a customer", ops::LogFilter { period: month, customer: "Niaga@Example.com".to_owned(), ..base() }),
        ("ops log of a model", ops::LogFilter { period: month, model: Some("gpt-5".to_owned()), ..base() }),
        ("ops log of a provider", ops::LogFilter { period: month, provider: Some(large.providers[1].id.0), ..base() }),
        ("ops log, failed", ops::LogFilter { period: month, state: Some(StateFilter::Failed), ..base() }),
        ("ops log of a key", ops::LogFilter { period: month, key: Some(large.keys[1][0].id), ..base() }),
        ("ops log, running", ops::LogFilter { state: Some(StateFilter::Running), ..base() }),
        ("ops log, cause", ops::LogFilter { period: month, cause: Some("provider_busy".to_owned()), ..base() }),
    ] {
        let me = ayu.clone();
        let page = fast(db, name, move |c| ops::log(c, &me, &filter, None, 50)).await;
        assert!(!page.rows.is_empty(), "{name}");
        let (from, to) = (page.span.from.get(), page.span.to.get());
        if name == "ops log, month" {
            let sql = format!(
                "SELECT count(*) FROM requests WHERE started_at >= {from} AND started_at < {to} AND state <> 'running'"
            );
            assert_eq!(page.totals.usage.requests, db.one::<i64>(sql).await.unsigned_abs());
        }
    }
    let (me, id) = (ayu.clone(), large.buyers[0].id);
    let page = fast(db, "ops customer", move |c| ops::customer(c, &me, id)).await;
    assert_eq!((page.keys.len(), page.latest.len(), page.ledger.len()), (6, 10, 12));
    for order in [
        ops::CustomerOrder::Newest,
        ops::CustomerOrder::Balance,
        ops::CustomerOrder::LastSignIn,
        ops::CustomerOrder::Spent,
    ] {
        let me = ayu.clone();
        let filter = ops::CustomerFilter { order, ..ops::CustomerFilter::default() };
        let list = fast(db, "ops customers", move |c| ops::customers(c, &me, &filter)).await;
        assert_eq!((list.all, list.found, list.on_hold), (8, 8, 1));
    }
    let me = ayu.clone();
    let filter = ops::CustomerFilter { text: "brook".to_owned(), ..ops::CustomerFilter::default() };
    let found = fast(db, "ops customers by name", move |c| ops::customers(c, &me, &filter)).await;
    assert_eq!((found.found, found.rows[0].who.name.as_str()), (1, "brooklyn"));
    for (name, filter) in [
        ("ops orders", ops::OrderFilter::default()),
        ("ops orders to decide", ops::OrderFilter { state: Some(OrderState::NeedsReview), ..Default::default() }),
        ("ops orders credited", ops::OrderFilter { state: Some(OrderState::Credited), ..Default::default() }),
        ("ops orders of a customer", ops::OrderFilter { text: "kiwi".to_owned(), ..Default::default() }),
    ] {
        let me = ayu.clone();
        assert!(!fast(db, name, move |c| ops::orders(c, &me, &filter, None, 50)).await.rows.is_empty(), "{name}");
    }
    let id = db.one::<OrderId>("SELECT id FROM orders WHERE state = 'reversed'").await;
    let me = ayu.clone();
    let order = fast(db, "ops order", move |c| ops::order(c, &me, id)).await;
    assert_eq!((order.ledger.len(), order.row.payment.partly), (2, true));
    let me = ayu.clone();
    fast(db, "ops unknown payments", move |c| ops::unknown(c, &me)).await;
    let me = ayu.clone();
    assert_eq!(fast(db, "ops codes", move |c| ops::codes(c, &me, None, None, None, 50)).await.sums.open, 300);
    let me = ayu.clone();
    fast(db, "ops health", move |c| ops::health(c, &me)).await;
    let me = ayu.clone();
    fast(db, "ops switches", move |c| ops::switches(c, &me)).await;
    let me = ayu.clone();
    fast(db, "ops ledger", move |c| ops::ledger(c, &me, None, 50)).await;
    let me = ayu.clone();
    let filter = ops::AuditFilter::default();
    let lines = fast(db, "ops audit", move |c| ops::audit(c, &me, &filter, None, 50)).await;
    assert_eq!((lines.rows.len(), lines.next.is_some()), (50, true));
}
