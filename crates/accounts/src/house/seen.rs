//! When devices and tokens were used last. Collected in memory and written once a minute (80-server.md 2): a client that
//! asks every second must not cause a commit every second.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use blance_common::Ms;
use blance_store::StoreError;

use super::programs::Holder;
use crate::Accounts;

/// More than this many different devices and tokens in one minute are not remembered.
const MOST: usize = 50_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Who {
    Device(i64),
    Token(i64),
}

#[derive(Default)]
pub(crate) struct Seen {
    latest: Mutex<HashMap<Who, (Ms, Option<String>)>>,
}

impl Seen {
    pub(crate) fn note(&self, holder: &Holder, at: Ms, ip: Option<String>) {
        let who = match holder {
            Holder::Device { row, .. } => Who::Device(*row),
            Holder::Token { row, .. } => Who::Token(*row),
        };
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        if latest.len() < MOST || latest.contains_key(&who) {
            latest.insert(who, (at, ip));
        }
    }

    fn take(&self) -> HashMap<Who, (Ms, Option<String>)> {
        std::mem::take(&mut *self.latest.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Accounts {
    /// Writes down when devices and tokens were used last. Every server does it once a minute and before it stops.
    pub(crate) async fn write_last_used(&self) -> Result<(), StoreError> {
        let mut rest: Vec<_> = self.house.seen.take().into_iter().collect();
        while !rest.is_empty() {
            let portion = rest.split_off(rest.len().saturating_sub(500));
            self.store()
                .write(move |tx| {
                    for (who, (at, ip)) in portion {
                        match who {
                            Who::Device(row) => tx
                                .prepare_cached(
                                    "UPDATE devices SET last_seen_at = max(last_seen_at, ?2), last_ip = coalesce(?3, last_ip)
                                     WHERE id = ?1 AND ended_at IS NULL",
                                )?
                                .execute((row, at, ip))?,
                            Who::Token(row) => tx
                                .prepare_cached(
                                    "UPDATE personal_tokens SET last_used_at = max(coalesce(last_used_at, 0), ?2)
                                     WHERE id = ?1 AND ended_at IS NULL",
                                )?
                                .execute((row, at))?,
                        };
                    }
                    Ok::<_, StoreError>(())
                })
                .await?;
        }
        Ok(())
    }
}
