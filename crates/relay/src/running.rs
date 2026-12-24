//! The requests that run on this server now, so that they can be stopped: by the customer, by an operator, by a switch, or
//! because the server has to end. A request stands here before its reservation is queued, and its flag is looked at after
//! the reservation has committed and before anything is sent. So a stop that comes at any moment is never lost
//! (30-accounts.md 5).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use blance_common::{Country, Id, Key, ModelId, ProviderId, Req, RequestId, Usr};
use blance_store::signals::Stop;
use tokio::sync::watch;

/// Why a request was ended by us.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// Somebody asked for it.
    Signal(Stop),
    /// It has run for as long as any request may.
    TooLong,
    /// The server ends and has waited long enough.
    Shutdown,
}

/// One running request.
#[derive(Debug)]
struct Entry {
    user: Id<Usr>,
    key: Id<Key>,
    model: ModelId,
    provider: AtomicI64,
    country: Option<Country>,
    /// The row in `requests`; 0 until it is reserved.
    row: AtomicI64,
    stop: watch::Sender<Option<Why>>,
}

impl Entry {
    fn is_meant(&self, id: Id<Req>, stop: &Stop) -> bool {
        let provider = ProviderId(self.provider.load(Ordering::Relaxed));
        match stop {
            Stop::Request(request) => *request == id,
            Stop::Key(key) => *key == self.key,
            Stop::User(user) => *user == self.user,
            Stop::Provider(id) => *id == provider,
            Stop::Model(model) => *model == self.model,
            Stop::Country(country) => Some(*country) == self.country,
            Stop::CustomerProvider(user, id) => *user == self.user && *id == provider,
            Stop::All => true,
            // Those end live streams of pages and programs, not model requests.
            Stop::Session(_) | Stop::Device(_) => false,
        }
    }
}

type List = Arc<Mutex<HashMap<Id<Req>, Arc<Entry>>>>;

/// All of them.
#[derive(Debug, Default)]
pub(crate) struct Running(List);

/// The place of one request in the list. It is left when this is dropped.
#[derive(Debug)]
pub(crate) struct Place {
    id: Id<Req>,
    entry: Arc<Entry>,
    list: List,
}

/// Who runs what.
#[derive(Clone, Copy, Debug)]
pub(crate) struct What {
    pub user: Id<Usr>,
    pub key: Id<Key>,
    pub model: ModelId,
    pub provider: ProviderId,
    pub country: Option<Country>,
}

impl Running {
    pub fn enter(&self, id: Id<Req>, what: What) -> Place {
        let entry = Arc::new(Entry {
            user: what.user,
            key: what.key,
            model: what.model,
            provider: AtomicI64::new(what.provider.0),
            country: what.country,
            row: AtomicI64::new(0),
            stop: watch::Sender::new(None),
        });
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(id, entry.clone());
        Place { id, entry, list: self.0.clone() }
    }

    /// Ends every request that a signal means. Returns how many there were.
    pub fn stop(&self, stop: &Stop) -> usize {
        let list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let meant = list.iter().filter(|(id, entry)| entry.is_meant(**id, stop));
        meant.map(|(_, entry)| entry.end(Why::Signal(stop.clone()))).count()
    }

    /// Ends everything that is left, also what was stopped before and still waits for its numbers.
    pub fn end_all(&self) {
        let list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        list.values().for_each(|entry| _ = entry.stop.send_replace(Some(Why::Shutdown)));
    }

    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// The rows of all of them that hold credit.
    pub fn rows(&self) -> HashSet<RequestId> {
        let list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let rows = list.values().map(|entry| entry.row.load(Ordering::Relaxed));
        rows.filter(|row| *row > 0).map(RequestId).collect()
    }
}

impl Entry {
    /// The first reason counts.
    fn end(&self, why: Why) {
        self.stop.send_if_modified(|stop| {
            let is_first = stop.is_none();
            if is_first {
                *stop = Some(why);
            }
            is_first
        });
    }
}

impl Place {
    /// The reservation has committed.
    pub fn is_reserved(&self, row: RequestId) {
        self.entry.row.store(row.0, Ordering::Relaxed);
    }

    /// The request goes to another provider.
    pub fn moves_to(&self, provider: ProviderId) {
        self.entry.provider.store(provider.0, Ordering::Relaxed);
    }

    /// The customer has heard everything and the settlement was handed over: from now on only the ledger works on it.
    pub fn leave(&self) {
        self.list.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.id);
    }

    /// For waiting on it.
    pub fn listen(&self) -> watch::Receiver<Option<Why>> {
        self.entry.stop.subscribe()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Waits until the request is stopped. `is_over`: nobody takes its answer any more, so only the end of the server is news.
pub(crate) async fn stopped(listener: &mut watch::Receiver<Option<Why>>, is_over: bool) -> Why {
    let is_news = |why: &Option<Why>| if is_over { *why == Some(Why::Shutdown) } else { why.is_some() };
    let why = listener.wait_for(is_news).await.map(|why| why.clone());
    match why {
        Ok(why) => why.unwrap_or(Why::Shutdown),
        // Nobody can stop it any more.
        Err(_) => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn what() -> What {
        What {
            user: Id::random(),
            key: Id::random(),
            model: ModelId(1),
            provider: ProviderId(2),
            country: Country::parse("ID"),
        }
    }

    #[tokio::test]
    async fn accounts_5_a_signal_ends_exactly_what_it_means() {
        let running = Running::default();
        let (id, mine) = (Id::random(), what());
        let hits = |stop: &Stop| {
            let place = running.enter(id, mine);
            assert_eq!((running.len(), place.listen().borrow().clone()), (1, None));
            let count = running.stop(stop);
            assert_eq!(place.listen().borrow().is_some(), count == 1);
            count == 1
        };
        for stop in [
            Stop::Request(id),
            Stop::Key(mine.key),
            Stop::User(mine.user),
            Stop::Provider(ProviderId(2)),
            Stop::Model(ModelId(1)),
            Stop::Country(Country::parse("ID").unwrap()),
            Stop::CustomerProvider(mine.user, ProviderId(2)),
            Stop::All,
        ] {
            assert!(hits(&stop), "{stop:?}");
        }
        for stop in [
            Stop::Request(Id::random()),
            Stop::Key(Id::random()),
            Stop::User(Id::random()),
            Stop::Provider(ProviderId(1)),
            Stop::Model(ModelId(2)),
            Stop::Country(Country::parse("SG").unwrap()),
            Stop::CustomerProvider(mine.user, ProviderId(3)),
            Stop::CustomerProvider(Id::random(), ProviderId(2)),
            Stop::Session("s".to_owned()),
            Stop::Device(Id::random()),
        ] {
            assert!(!hits(&stop), "{stop:?}");
        }
        assert_eq!(running.len(), 0, "whoever has ended is not in the list");
    }

    #[tokio::test]
    async fn a_request_that_moved_belongs_to_its_new_provider() {
        let running = Running::default();
        let place = running.enter(Id::random(), what());
        assert!(running.rows().is_empty(), "nothing is held yet");
        place.is_reserved(RequestId(41));
        assert_eq!(running.rows(), HashSet::from([RequestId(41)]));
        place.moves_to(ProviderId(9));
        assert_eq!(running.stop(&Stop::Provider(ProviderId(2))), 0);
        assert_eq!(running.stop(&Stop::Provider(ProviderId(9))), 1);
        assert_eq!(running.stop(&Stop::All), 1);
        let mut listener = place.listen();
        assert_eq!(stopped(&mut listener, false).await, Why::Signal(Stop::Provider(ProviderId(9))), "the first reason");
        // It still waits for its numbers. Only the end of the server can shorten that.
        assert!(futures_util::poll!(std::pin::pin!(stopped(&mut listener, true))).is_pending());
        running.end_all();
        assert_eq!(stopped(&mut listener, true).await, Why::Shutdown);
    }
}
