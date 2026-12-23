use std::time::Duration;

use blance_common::{Job, Ms, Schedule, wib};
use blance_money::Micros;
use blance_shapes::Notice;
use blance_store::outbox::{self, To};
use blance_store::{Conn, Store, StoreError, jobs};

/// Every morning at 08:05: what yesterday was like, in one message to the operators.
pub(super) fn send(store: &Store) -> Job {
    let store = store.clone();
    Job::active("daily_summary", Schedule::DailyWib { hour: 8, minute: 5 }, move |_| {
        let store = store.clone();
        async move { tell(&store).await.map_err(|error| error.to_string()) }
    })
}

async fn tell(store: &Store) -> Result<(), StoreError> {
    store
        .write(|tx| {
            let to = wib::day_start(tx.now());
            let from = wib::day_start(to.minus(Duration::from_secs(1)));
            let notice = yesterday(tx, from, to)?;
            outbox::push(tx, To::Operators, &notice, &format!("summary:{}", from.get()))
        })
        .await
        .map(drop)
}

fn yesterday(c: &Conn, from: Ms, to: Ms) -> Result<Notice, StoreError> {
    let sql =
        "SELECT coalesce(sum(requests), 0), count(DISTINCT user_id), coalesce(sum(cost), 0), coalesce(sum(failed), 0)
               FROM usage_hours WHERE hour >= ?1 AND hour < ?2";
    let (requests, accounts, spent, failed): (i64, i64, Micros, i64) =
        c.query_row(sql, (from, to), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    let sql = "SELECT count(*), coalesce(sum(amount), 0) FROM ledger WHERE kind = 'topup' AND at >= ?1 AND at < ?2";
    let (orders, paid): (i64, Micros) = c.query_row(sql, (from, to), |r| Ok((r.get(0)?, r.get(1)?)))?;
    let backup = match jobs::last(c, "backup")?.and_then(|run| run.ok_at) {
        Some(at) => {
            let hours = c.now().since(at).as_secs() / 3600;
            format!("{hours} hours ago")
        }
        None => "never".to_owned(),
    };
    Ok(Notice::DailySummary {
        requests: requests.unsigned_abs(),
        accounts: accounts.unsigned_abs(),
        spent_idr_micro: spent,
        paid_in_idr: paid.whole_rupiah(),
        orders: orders.unsigned_abs(),
        failed: failed.unsigned_abs(),
        backup,
    })
}

#[cfg(test)]
mod tests {
    use blance_testkit::TestDb;

    use super::*;

    #[tokio::test]
    async fn the_summary_counts_yesterday_and_goes_out_once() {
        let db = TestDb::new();
        db.sample().await;
        let (from, to) =
            (wib::day_start(db.store.now().minus(Duration::from_secs(86_400))), wib::day_start(db.store.now()));
        let notice = db.read(move |c| yesterday(c, from, to)).await;
        let Notice::DailySummary { requests, accounts, spent_idr_micro, ref backup, .. } = notice else { panic!() };
        assert!(requests > 0 && accounts > 0 && spent_idr_micro > Micros::ZERO);
        assert_eq!(backup, "never");
        for _ in 0..2 {
            tell(&db.store).await.unwrap();
        }
        assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox WHERE kind = 'daily_summary'").await, 1);
    }
}
