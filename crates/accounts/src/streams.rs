//! Places for live streams (35-security.md 5): at most 3 for a session, device or token, 10 for an account, 2.000 for a
//! server. The website and the account API take them from the same counter.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::sync::{Arc, Mutex, PoisonError};

use blance_common::{Id, UserId, Usr};
use blance_store::StoreError;
use blance_store::signals::{Signals, Stop};

use crate::{Accounts, Customer};

/// Streams that one session, device or token can have open.
const FOR_ONE: u32 = 3;
/// Streams of one account.
const FOR_ACCOUNT: u32 = 10;
/// Streams of this server.
const FOR_ALL: usize = 2_000;

/// Why a live stream cannot be opened.
#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    /// The sentence says who has too many.
    #[error("{0}")]
    Full(&'static str),
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

/// Who has streams open. In memory: another server counts its own.
#[derive(Default)]
pub(crate) struct Streams(Mutex<Counts>);

#[derive(Default)]
struct Counts {
    all: usize,
    accounts: HashMap<UserId, u32>,
    holders: HashMap<String, u32>,
}

/// The place of one open stream. Dropping it makes room for the next.
pub struct StreamSeat {
    accounts: Arc<Accounts>,
    user: UserId,
    customer: Id<Usr>,
    holder: String,
    signals: Signals,
}

impl Accounts {
    /// Takes a place for a live stream. `holder` is what the stream belongs to:
    /// [`SessionId::as_str`](crate::SessionId::as_str) or [`Holder::id`](crate::programs::Holder::id).
    ///
    /// Ask [`Accounts::is_signed_in`] or [`Accounts::token_lives`] once more afterwards: from then on
    /// [`StreamSeat::called`] and, before each event is passed on, [`StreamSeat::was_called`] say when it may have ended.
    pub async fn open_stream(self: &Arc<Self>, who: &Customer, holder: String) -> Result<StreamSeat, StreamError> {
        let signals = self.store.signals().await?;
        self.streams.enter(who.user, &holder)?;
        Ok(StreamSeat { accounts: self.clone(), user: who.user, customer: who.id, holder, signals })
    }
}

impl StreamSeat {
    /// Returns when this session, device or token, or the whole account, was told to stop. Then ask whether it still
    /// opens the stream. Dropping the future loses nothing.
    pub async fn called(&mut self) {
        loop {
            match self.signals.next().await {
                Ok(signal) if self.is_meant(&signal.stop) => return,
                Ok(_) => {}
                // The store is closed: the bus ends every stream by itself.
                Err(_) => std::future::pending().await,
            }
        }
    }

    /// The same for what was told before now, without waiting. Ask it with every event in the hand, before passing it on:
    /// [`StreamSeat::called`] has to read the file first, and an event that came after the end can be faster.
    pub async fn was_called(&mut self) -> bool {
        loop {
            match self.signals.next_of_now().await {
                Ok(Some(signal)) if self.is_meant(&signal.stop) => return true,
                Ok(Some(_)) => {}
                Ok(None) => return false,
                // Nobody knows. Then the stream is looked at again.
                Err(_) => return true,
            }
        }
    }

    fn is_meant(&self, stop: &Stop) -> bool {
        match stop {
            Stop::Session(id) => *id == self.holder,
            Stop::Device(id) => id.to_string() == self.holder,
            Stop::User(id) => *id == self.customer,
            _ => false,
        }
    }
}

impl Drop for StreamSeat {
    fn drop(&mut self) {
        self.accounts.streams.leave(self.user, &self.holder);
    }
}

impl Streams {
    fn enter(&self, user: UserId, holder: &str) -> Result<(), StreamError> {
        let mut counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let full = if counts.all >= FOR_ALL {
            Some("Too many live streams are open here. Try again in a moment.")
        } else if counts.holders.get(holder).is_some_and(|n| *n >= FOR_ONE) {
            Some("3 live streams are open already. Close one first.")
        } else if counts.accounts.get(&user).is_some_and(|n| *n >= FOR_ACCOUNT) {
            Some("This account has 10 live streams open already. Close one first.")
        } else {
            None
        };
        if let Some(says) = full {
            return Err(StreamError::Full(says));
        }
        counts.all += 1;
        *counts.accounts.entry(user).or_default() += 1;
        *counts.holders.entry(holder.to_owned()).or_default() += 1;
        Ok(())
    }

    fn leave(&self, user: UserId, holder: &str) {
        let mut counts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        counts.all = counts.all.saturating_sub(1);
        one_less(&mut counts.accounts, user);
        one_less(&mut counts.holders, holder.to_owned());
    }
}

fn one_less<K: Eq + Hash>(counts: &mut HashMap<K, u32>, key: K) {
    if let Entry::Occupied(mut count) = counts.entry(key) {
        *count.get_mut() -= 1;
        if *count.get() == 0 {
            count.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_full(streams: &Streams, user: i64, holder: &str) -> bool {
        streams.enter(UserId(user), holder).is_err()
    }

    #[test]
    fn security_5_three_for_a_token_ten_for_an_account_and_room_again_when_one_closes() {
        let streams = Streams::default();
        for _ in 0..3 {
            assert!(!is_full(&streams, 1, "tok_a"));
        }
        assert!(is_full(&streams, 1, "tok_a"));
        streams.leave(UserId(1), "tok_a");
        assert!(!is_full(&streams, 1, "tok_a"));
        for n in 0..7 {
            assert!(!is_full(&streams, 1, &format!("dev_{n}")));
        }
        assert!(is_full(&streams, 1, "dev_new") && !is_full(&streams, 2, "dev_other"));
    }

    #[test]
    fn security_5_two_thousand_for_a_server_and_nothing_stays_behind() {
        let streams = Streams::default();
        for n in 0..2_000 {
            assert!(!is_full(&streams, n, &n.to_string()));
        }
        assert!(is_full(&streams, 5_000, "x"));
        for n in 0..2_000 {
            streams.leave(UserId(n), &n.to_string());
        }
        let counts = streams.0.lock().unwrap();
        assert!(counts.all == 0 && counts.accounts.is_empty() && counts.holders.is_empty());
    }
}
