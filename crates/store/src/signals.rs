//! "Stop running requests of …": rows of the table `signals`, read by every live server within a second.
//!
//! The change that causes a stop writes the signal in the same transaction. Each server remembers the number of the last
//! signal it has seen; the numbers are never used again, also after old rows were deleted.

use std::collections::VecDeque;

use blance_common::{Country, Dev, Id, Key, ModelId, Ms, ProviderId, Req, Usr};
use rusqlite::Connection;
use tokio::sync::watch;

use crate::names::SignalKind;
use crate::store::Store;
use crate::{StoreError, Tx};

/// What has to stop.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Stop {
    Request(Id<Req>),
    Key(Id<Key>),
    /// Everything of a customer.
    User(Id<Usr>),
    /// The live streams of a session: `sessions.id`
    Session(String),
    /// The live streams of a device.
    Device(Id<Dev>),
    Provider(ProviderId),
    Model(ModelId),
    Country(Country),
    CustomerProvider(Id<Usr>, ProviderId),
    All,
}

impl Stop {
    pub const fn kind(&self) -> SignalKind {
        match self {
            Self::Request(_) => SignalKind::Request,
            Self::Key(_) => SignalKind::Key,
            Self::User(_) => SignalKind::User,
            Self::Session(_) => SignalKind::Session,
            Self::Device(_) => SignalKind::Device,
            Self::Provider(_) => SignalKind::Provider,
            Self::Model(_) => SignalKind::Model,
            Self::Country(_) => SignalKind::Country,
            Self::CustomerProvider(..) => SignalKind::CustomerProvider,
            Self::All => SignalKind::All,
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Request(id) => id.to_string(),
            Self::Key(id) => id.to_string(),
            Self::User(id) => id.to_string(),
            Self::Session(id) => id.clone(),
            Self::Device(id) => id.to_string(),
            Self::Provider(id) => id.0.to_string(),
            Self::Model(id) => id.0.to_string(),
            Self::Country(country) => country.to_string(),
            Self::CustomerProvider(user, provider) => format!("{user}|{}", provider.0),
            Self::All => String::new(),
        }
    }

    fn parse(kind: SignalKind, text: &str) -> Option<Self> {
        Some(match kind {
            SignalKind::Request => Self::Request(text.parse().ok()?),
            SignalKind::Key => Self::Key(text.parse().ok()?),
            SignalKind::User => Self::User(text.parse().ok()?),
            SignalKind::Session => Self::Session(text.to_owned()),
            SignalKind::Device => Self::Device(text.parse().ok()?),
            SignalKind::Provider => Self::Provider(ProviderId(text.parse().ok()?)),
            SignalKind::Model => Self::Model(ModelId(text.parse().ok()?)),
            SignalKind::Country => Self::Country(Country::parse(text)?),
            SignalKind::CustomerProvider => {
                let (user, provider) = text.split_once('|')?;
                Self::CustomerProvider(user.parse().ok()?, ProviderId(provider.parse().ok()?))
            }
            SignalKind::All => Self::All,
        })
    }
}

/// A signal that arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signal {
    pub at: Ms,
    pub stop: Stop,
}

/// Tells every live server to stop running work.
pub fn send(tx: &Tx, stop: &Stop) -> Result<(), StoreError> {
    tx.prepare_cached("INSERT INTO signals (at, kind, target) VALUES (?1, ?2, ?3)")?.execute((
        tx.now(),
        stop.kind(),
        stop.text(),
    ))?;
    Ok(())
}

/// Reads the signals one after the other. Start it before a listener opens and keep it until the last request has ended:
/// a stopping server still has requests that a signal may end.
pub struct Signals {
    store: Store,
    last: i64,
    waiting: VecDeque<Signal>,
    news: watch::Receiver<i64>,
}

impl Signals {
    /// Begins after the newest signal there is.
    pub(crate) async fn start(store: Store) -> Result<Self, StoreError> {
        let news = store.signal_news();
        let last = store.read(|c| newest(c)).await?;
        Ok(Self { store, last, waiting: VecDeque::new(), news })
    }

    /// The next signal; waits until there is one. An error means that the store is closed or the file cannot be read.
    pub async fn next(&mut self) -> Result<Signal, StoreError> {
        loop {
            if let Some(signal) = self.waiting.pop_front() {
                return Ok(signal);
            }
            self.look().await?;
            if self.waiting.is_empty() && self.news.changed().await.is_err() {
                return Err(StoreError::Closed);
            }
        }
    }

    /// The next signal of those that were sent before now, without waiting for one. Costs nothing when there is none.
    ///
    /// A commit announces its signals before its events. So whoever holds an event and asks here finds every signal that
    /// this server has sent before it.
    pub async fn next_of_now(&mut self) -> Result<Option<Signal>, StoreError> {
        if self.waiting.is_empty() && *self.news.borrow() > self.last {
            self.look().await?;
        }
        Ok(self.waiting.pop_front())
    }

    async fn look(&mut self) -> Result<(), StoreError> {
        // Marked as seen before looking, so that a signal that comes while we look wakes us again.
        self.news.borrow_and_update();
        let last = self.last;
        let (last, found) = self.store.read(move |c| after(c, last)).await?;
        self.last = last;
        self.waiting.extend(found);
        Ok(())
    }
}

pub(crate) fn newest(c: &Connection) -> Result<i64, StoreError> {
    Ok(c.prepare_cached("SELECT coalesce(max(id), 0) FROM signals")?.query_row((), |r| r.get(0))?)
}

/// At most 500 signals after the number `last`, and the number of the last one that was looked at.
fn after(c: &Connection, mut last: i64) -> Result<(i64, Vec<Signal>), StoreError> {
    let mut statement =
        c.prepare_cached("SELECT id, at, kind, target FROM signals WHERE id > ?1 ORDER BY id LIMIT 500")?;
    let mut rows = statement.query([last])?;
    let mut signals = Vec::new();
    while let Some(row) = rows.next()? {
        last = row.get(0)?;
        let (kind, target): (String, String) = (row.get(2)?, row.get(3)?);
        match SignalKind::parse(&kind).and_then(|kind| Stop::parse(kind, &target)) {
            Some(stop) => signals.push(Signal { at: row.get(1)?, stop }),
            None => tracing::error!(kind, target, "a signal cannot be read"),
        }
    }
    Ok((last, signals))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_stop_reads_back() {
        let user = Id::random();
        let stops = [
            Stop::Request(Id::random()),
            Stop::Key(Id::random()),
            Stop::User(user),
            Stop::Session("s1".to_owned()),
            Stop::Device(Id::random()),
            Stop::Provider(ProviderId(3)),
            Stop::Model(ModelId(4)),
            Stop::Country(Country::parse("ID").unwrap()),
            Stop::CustomerProvider(user, ProviderId(3)),
            Stop::All,
        ];
        assert_eq!(stops.len(), SignalKind::ALL.len());
        for stop in stops {
            assert_eq!(Stop::parse(stop.kind(), &stop.text()), Some(stop.clone()));
        }
        assert_eq!(Stop::parse(SignalKind::Provider, "anthropic"), None);
        assert_eq!(Stop::parse(SignalKind::CustomerProvider, "usr_x"), None);
    }
}
