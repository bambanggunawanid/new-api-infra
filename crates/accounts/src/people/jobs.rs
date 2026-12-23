//! What this half does regularly.

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Job, Schedule};
use blance_store::{StoreError, purge};

use crate::Accounts;

const SECOND: Schedule = Schedule::Every(Duration::from_secs(1));
const MINUTE: Schedule = Schedule::Every(Duration::from_secs(60));
const HOUR: Schedule = Schedule::Every(Duration::from_secs(60 * 60));

impl Accounts {
    /// The jobs for customers: mail, last visits, lost second factors, erasure, reminders and the purge of old rows.
    pub fn people_jobs(self: &Arc<Self>) -> Vec<Job> {
        let job = |run: fn(Arc<Self>) -> Doing| {
            let accounts = self.clone();
            move |_| {
                let doing = run(accounts.clone());
                async move { doing.await.map_err(|error| error.to_string()) }
            }
        };
        vec![
            Job::active("mail", SECOND, job(|a| Box::pin(async move { a.send_mail().await.map(drop) }))),
            Job::everywhere("last_seen", MINUTE, job(|a| Box::pin(async move { a.write_seen().await }))),
            Job::active("lost_codes", MINUTE, job(|a| Box::pin(async move { a.remove_lost_codes().await }))),
            Job::active("closing", HOUR, job(|a| Box::pin(async move { a.erase_due().await.map(drop) }))),
            Job::active("privacy_due", HOUR, job(|a| Box::pin(async move { a.remind_of_privacy().await }))),
            Job::active("purge", HOUR, job(|a| Box::pin(async move { a.purge().await }))),
        ]
    }

    async fn purge(&self) -> Result<(), StoreError> {
        purge::run(&self.store).await?;
        self.trim_attempts().await
    }

    /// For the end of the program: finishes what goes on after answers and writes the last visits down. `false`: some work
    /// was still going on after `most`.
    pub async fn finish(&self, most: Duration) -> bool {
        let is_done = self.people.finish(most).await;
        if let Err(error) = self.write_seen().await {
            tracing::warn!(%error, "the last visits were not written down");
        }
        is_done
    }
}

type Doing = futures_util::future::BoxFuture<'static, Result<(), StoreError>>;
