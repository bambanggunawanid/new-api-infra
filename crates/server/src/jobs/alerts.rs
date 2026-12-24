use std::sync::Arc;
use std::time::Duration;

use blance_accounts::people::MailState;
use blance_accounts::{Accounts, Operator};
use blance_common::{Job, Schedule, wib};
use blance_shapes::Notice;
use blance_store::jobs::finished;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use blance_views::ops::{Month, Task, today};
use rusqlite::OptionalExtension as _;

/// The row in `job_runs` that the page Today reads.
pub(super) const MAIL: &str = "mail";

/// Once a minute: whether something stands on Today that the operators should hear about without looking. Each thing is told
/// once in its day, hour or month.
pub(super) fn tell(accounts: &Arc<Accounts>) -> Job {
    let accounts = accounts.clone();
    Job::active("alerts", Schedule::Every(Duration::from_secs(60)), move |_| {
        let accounts = accounts.clone();
        async move { look(&accounts).await.map_err(|error| error.to_string()) }
    })
}

async fn look(accounts: &Accounts) -> Result<(), StoreError> {
    let store = accounts.store();
    let found = |c: &Conn| {
        let tasks = today(c, &Operator::at_the_machine())?.tasks;
        // Here and not where it is told: on a busy day this reads for a third of a second, and in the transaction that
        // writes every customer would wait for it.
        let with_reason = |task: Task| {
            let reason = match &task {
                Task::ProviderFailing { provider, .. } => most_frequent_error(c, *provider)?,
                _ => String::new(),
            };
            Ok((task, reason))
        };
        tasks.into_iter().map(with_reason).collect::<Result<Vec<_>, StoreError>>()
    };
    let tasks = store.read(found).await?;
    let mail = match accounts.mail_state().await? {
        MailState::Failing(why) => Some(why),
        MailState::Off | MailState::Working => None,
    };
    store
        .write(move |tx| {
            finished(tx, MAIL, mail.as_deref(), None)?;
            tasks.iter().try_for_each(|(task, reason)| tell_one(tx, task, reason))
        })
        .await
}

fn tell_one(tx: &Tx, task: &Task, reason: &str) -> Result<(), StoreError> {
    let (day, month) = (wib::day_start(tx.now()).get(), Month::of(tx.now()).text());
    let hour = tx.now().get() / 3_600_000;
    let (notice, dedupe) = match task {
        Task::ProviderSpend { provider, name, percent, .. } => {
            let Some(step) = [90, 75, 50].into_iter().find(|step| percent >= step) else { return Ok(()) };
            let notice = Notice::ProviderSpend { provider: name.clone(), percent: u32::from(*percent) };
            (notice, format!("spend:{provider}:{month}:{step}"))
        }
        Task::ProviderFailing { provider, name, failed, requests, .. } => {
            let few = |count: &u64| u32::try_from(*count).unwrap_or(u32::MAX);
            let (provider_name, mostly) = (name.clone(), reason.to_owned());
            let (failed, requests) = (few(failed), few(requests));
            let notice = Notice::ProviderFailing { provider: provider_name, failed, requests, mostly };
            (notice, format!("failing:{provider}:{hour}"))
        }
        Task::LossHigh { amount_idr_micro, .. } => {
            (Notice::LossHigh { amount_idr_micro: *amount_idr_micro }, format!("loss:{day}"))
        }
        // These are told where they are found.
        _ => return Ok(()),
    };
    outbox::push(tx, To::Operators, &notice, &dedupe).map(drop)
}

fn most_frequent_error(c: &Conn, provider: i64) -> Result<String, StoreError> {
    let sql = "SELECT error_code FROM requests INDEXED BY requests_time
               WHERE started_at >= ?1 AND provider_id = ?2 AND error_code IS NOT NULL
               GROUP BY error_code ORDER BY count(*) DESC LIMIT 1";
    let from = c.now().minus(Duration::from_secs(15 * 60));
    let code: Option<String> = c.prepare_cached(sql)?.query_row((from, provider), |r| r.get(0)).optional()?;
    Ok(code.unwrap_or_else(|| "no reason given".to_owned()))
}

#[cfg(test)]
mod tests {
    use blance_money::Micros;
    use blance_store::jobs::last;
    use blance_testkit::TestDb;
    use serde_json::json;

    use super::*;
    use crate::settings::Settings;

    fn accounts(db: &TestDb) -> Arc<Accounts> {
        let env = blance_common::Env::from_pairs([
            ("CORE_MASTER_KEYS", "1:AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="),
            ("SITE_URL", "https://example.com"),
            ("API_URL", "https://api.example.com"),
            ("OPS_URL", "https://box.tail.ts.net:8443"),
        ]);
        Accounts::new(db.store.clone(), Settings::read(&env).unwrap().accounts)
    }

    #[tokio::test]
    async fn a_loss_and_a_provider_that_fails_are_told_once() {
        let db = TestDb::new();
        let rina = db.customer_with("rina", |new| new.credit = Micros::rupiah(100_000)).await;
        let key = db.key(&rina).await;
        let provider = db.provider("Maker", "https://maker.example", "secret").await;
        let model = db.model("small-1", provider).await;
        for _ in 0..6 {
            db.request(&key, &model, 10).await;
        }
        db.sql("UPDATE requests SET state = 'failed', error_code = 'provider_timeout'").await;
        db.sql("UPDATE usage_hours SET absorbed = 60000000000").await;
        // Whoever reads many rows on the writer keeps every customer waiting.
        // Here it finds an empty table in place of the real one.
        db.sql("CREATE TEMP TABLE requests (empty INTEGER)").await;
        let accounts = accounts(&db);
        for _ in 0..2 {
            look(&accounts).await.unwrap();
        }
        let kinds = "SELECT group_concat(kind, ' ') FROM (SELECT kind FROM outbox ORDER BY kind)";
        assert_eq!(db.one::<String>(kinds).await, "loss_high provider_failing");
        let run = db.read(|c| last(c, MAIL)).await.unwrap();
        assert!(run.error.is_none() && run.ok_at.is_some());
    }

    #[tokio::test]
    async fn half_of_what_we_allow_ourselves_at_a_provider_is_told_and_then_the_next_step() {
        let db = TestDb::new();
        let rina = db.customer_with("rina", |new| new.credit = Micros::rupiah(100_000)).await;
        let key = db.key(&rina).await;
        let limit = |new: &mut blance_testkit::NewProvider| new.options = json!({"month_idr": 100});
        let provider = db.provider_with("Maker", limit).await;
        let model = db.model("small-1", provider).await;
        db.request(&key, &model, 10).await;
        let accounts = accounts(&db);
        for (cost, told) in [(49, 0), (50, 1), (60, 1), (76, 2), (99, 3), (120, 3)] {
            db.sql(format!("UPDATE usage_hours SET provider_cost = {cost} * 1000000")).await;
            look(&accounts).await.unwrap();
            let count = db.one::<i64>("SELECT count(*) FROM outbox WHERE kind = 'provider_spend'").await;
            assert_eq!(count, told, "{cost} %");
        }
    }
}
