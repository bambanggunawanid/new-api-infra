use std::sync::Arc;
use std::time::Duration;

use blance_common::{Job, Schedule};
use blance_store::StoreError;

use super::{events, telegram};
use crate::Accounts;

const MINUTE: Schedule = Schedule::Every(Duration::from_secs(60));

impl Accounts {
    /// The work of this half that has to be done regularly. The server runs it.
    pub fn house_jobs(self: &Arc<Self>) -> Vec<Job> {
        let (seen, mails, links, programs, reseal) =
            (self.clone(), self.clone(), self.clone(), self.clone(), self.clone());
        let said = |error: StoreError| error.to_string();
        vec![
            Job::everywhere("last_used", MINUTE, move |_| {
                let accounts = seen.clone();
                async move { accounts.write_last_used().await.map_err(said) }
            }),
            Job::active("key_mails", MINUTE, move |_| {
                let accounts = mails.clone();
                async move { accounts.tell_key_changes().await.map_err(said) }
            }),
            Job::active("telegram_links", MINUTE, move |_| {
                let accounts = links.clone();
                async move { accounts.store().write(telegram::tidy).await.map_err(said) }
            }),
            Job::active("programs_end", MINUTE, move |_| {
                let accounts = programs.clone();
                async move { accounts.end_programs_in_time().await.map_err(said) }
            }),
            Job::active("reseal", MINUTE, move |_| {
                let accounts = reseal.clone();
                async move { accounts.reseal_when_due().await.map_err(said) }
            }),
        ]
    }

    /// Sends the mails about changed keys that had to wait for their hour.
    async fn tell_key_changes(&self) -> Result<(), StoreError> {
        for user in self.store().read(events::untold).await? {
            self.store().write(move |tx| events::tell_changes(tx, user)).await?;
        }
        Ok(())
    }
}
