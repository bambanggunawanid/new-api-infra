use blance_common::{Job, Schedule, wib};
use blance_shapes::Notice;
use blance_store::outbox::{self, To};
use blance_store::{Store, StoreError, ledger};

/// Every night at 03:00 all sums are made again. If one does not agree, the operators are told and Today shows it.
pub(super) fn check(store: &Store) -> Job {
    let store = store.clone();
    Job::active("ledger_check", Schedule::DailyWib { hour: 3, minute: 0 }, move |_| {
        let store = store.clone();
        async move { look(&store).await }
    })
}

async fn look(store: &Store) -> Result<(), String> {
    let wrong = store.read(ledger::check).await.map_err(|error| format!("the ledger could not be checked: {error}"))?;
    let Some(first) = wrong.first().map(ToString::to_string) else { return Ok(()) };
    let violations = u32::try_from(wrong.len()).unwrap_or(u32::MAX);
    let error = format!("{violations} sums do not agree. The first one: {first}");
    let told = store.write(move |tx| {
        let day = wib::day_start(tx.now()).get();
        outbox::push(tx, To::Operators, &Notice::LedgerFailed { violations, first }, &format!("ledger:{day}"))
    });
    told.await.map_err(|error: StoreError| format!("{error}; the operators were not told: {error}"))?;
    Err(error)
}

#[cfg(test)]
mod tests {
    use blance_testkit::TestDb;

    use super::*;

    #[tokio::test]
    async fn money_3_5_a_sum_that_does_not_agree_is_told_once_a_night() {
        let db = TestDb::new();
        let buyer = db.customer("rina").await;
        db.credit(buyer.user, blance_money::Micros::rupiah(50_000)).await;
        look(&db.store).await.unwrap();
        db.sql("UPDATE wallets SET balance = balance + 1").await;
        for _ in 0..2 {
            assert!(look(&db.store).await.unwrap_err().contains("INV-"));
        }
        assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox WHERE kind = 'ledger_failed'").await, 1);
    }
}
