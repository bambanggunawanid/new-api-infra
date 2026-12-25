//! What is done regularly, and what is left to do when the program stops.

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Job, Schedule};
use blance_store::{StoreError, purge};
use futures_util::future::BoxFuture;

use crate::Accounts;
use crate::house::{events, telegram};

const SECOND: Schedule = Schedule::Every(Duration::from_secs(1));
const MINUTE: Schedule = Schedule::Every(Duration::from_secs(60));
const HOUR: Schedule = Schedule::Every(Duration::from_secs(60 * 60));

impl Accounts {
    /// The regular work of this crate. The server runs it. The job `purge` also empties the tables of the store: do not run
    /// that a second time.
    pub fn jobs(self: &Arc<Self>) -> Vec<Job> {
        let job = |run: fn(Arc<Self>) -> BoxFuture<'static, Result<(), StoreError>>| {
            let accounts = self.clone();
            move |_| {
                let doing = run(accounts.clone());
                async move { doing.await.map_err(|error| error.to_string()) }
            }
        };
        vec![
            Job::active("mail", SECOND, job(|a| Box::pin(async move { a.send_mail().await.map(drop) }))),
            Job::everywhere("last_seen", MINUTE, job(|a| Box::pin(async move { a.write_seen().await }))),
            Job::everywhere("last_used", MINUTE, job(|a| Box::pin(async move { a.write_last_used().await }))),
            Job::active("lost_codes", MINUTE, job(|a| Box::pin(async move { a.remove_lost_codes().await }))),
            Job::active("key_mails", MINUTE, job(|a| Box::pin(async move { a.tell_key_changes().await }))),
            Job::active(
                "telegram_links",
                MINUTE,
                job(|a| Box::pin(async move { a.store.write(telegram::tidy).await })),
            ),
            Job::active("programs_end", MINUTE, job(|a| Box::pin(async move { a.end_programs_in_time().await }))),
            Job::active("stolen_keys", MINUTE, job(|a| Box::pin(async move { a.look_for_stolen_keys().await }))),
            Job::active("reseal", MINUTE, job(|a| Box::pin(async move { a.reseal_when_due().await }))),
            Job::active("closing", HOUR, job(|a| Box::pin(async move { a.erase_due().await.map(drop) }))),
            Job::active("privacy_due", HOUR, job(|a| Box::pin(async move { a.remind_of_privacy().await }))),
            Job::active("purge", HOUR, job(|a| Box::pin(async move { a.purge().await }))),
        ]
    }

    /// Sends the mails about changed keys that had to wait for their hour.
    async fn tell_key_changes(&self) -> Result<(), StoreError> {
        for user in self.store.read(events::untold).await? {
            self.store.write(move |tx| events::tell_changes(tx, user)).await?;
        }
        Ok(())
    }

    async fn purge(&self) -> Result<(), StoreError> {
        purge::run(&self.store).await?;
        self.trim_attempts().await
    }

    /// For the end of the program: finishes what goes on after answers, and writes down who was seen in the last minute.
    /// `false`: some work was still going on after `most`.
    pub async fn finish(&self, most: Duration) -> bool {
        let is_done = self.people.finish(most).await;
        for written in [self.write_seen().await, self.write_last_used().await] {
            if let Err(error) = written {
                tracing::warn!(%error, "the last visits were not written down");
            }
        }
        is_done
    }
}
