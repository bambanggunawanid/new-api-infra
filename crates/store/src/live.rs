//! Live events: what a customer's open pages, command line and apps are told while it happens.
//!
//! The bus lives inside this process, is bounded, and never makes a request wait. A reader that is too slow loses events
//! and gets [`Live::Resync`]: load everything again. Changes made by another server, or by a host command, are found
//! once a second by comparing (see `compare.rs`) and are sent as the same events.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use blance_common::UserId;
use blance_shapes::Live;
use tokio::sync::broadcast::{self, error::RecvError};

use crate::compare::Known;
use crate::lock::lock;

/// Events that one customer's reader can be behind.
const ROOM: usize = 64;
/// The same for the operators' view of everybody.
const HALL: usize = 1_024;

/// The bus. Get it from [`Store::live`](crate::Store::live).
#[derive(Debug)]
pub struct Bus {
    rooms: Mutex<HashMap<UserId, Room>>,
    everybody: broadcast::Sender<(UserId, Arc<Live>)>,
}

/// One customer who has at least one live stream open here.
#[derive(Debug)]
pub(crate) struct Room {
    events: broadcast::Sender<Arc<Live>>,
    /// Grows with every event, so that a comparison notices that it has been overtaken.
    pub turn: u64,
    /// What the readers have been told so far. `None` until somebody has looked.
    pub known: Option<Known>,
}

impl Bus {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { rooms: Mutex::default(), everybody: broadcast::channel(HALL).0 })
    }

    /// Tells everybody who listens to this customer. Inside a transaction use [`Tx::emit`](crate::Tx::emit) instead: an
    /// event must not go out before its commit.
    pub fn emit(&self, user: UserId, event: Live) {
        let event = Arc::new(event);
        if let Some(room) = lock(&self.rooms).get_mut(&user) {
            room.turn += 1;
            if let Some(known) = &mut room.known {
                known.hear(&event);
            }
            // An error means that the last reader has just left.
            let _ = room.events.send(event.clone());
        }
        let _ = self.everybody.send((user, event));
    }

    /// The events of one customer from now on.
    ///
    /// [`Store::listen`](crate::Store::listen) also gives the state they start from, without a gap in between.
    pub fn of(self: &Arc<Self>, user: UserId) -> Listener {
        let mut rooms = lock(&self.rooms);
        let room =
            rooms.entry(user).or_insert_with(|| Room { events: broadcast::channel(ROOM).0, turn: 0, known: None });
        Listener { events: Some(room.events.subscribe()), user, bus: self.clone() }
    }

    /// The events of all customers, for the operators.
    pub fn all(&self) -> Everybody {
        Everybody { events: self.everybody.subscribe() }
    }

    /// Whether anybody would hear an event of this customer.
    pub fn is_wanted(&self, user: UserId) -> bool {
        self.everybody.receiver_count() > 0 || lock(&self.rooms).contains_key(&user)
    }

    /// Ends every stream with a last [`Live::Resync`], so that browsers and programs connect to the other server.
    pub fn hang_up(&self) {
        for (_, room) in lock(&self.rooms).drain() {
            let _ = room.events.send(Arc::new(Live::Resync));
        }
    }

    /// How many customers have a stream open here.
    pub fn listeners(&self) -> usize {
        lock(&self.rooms).len()
    }

    pub(crate) fn users(&self) -> Vec<UserId> {
        lock(&self.rooms).keys().copied().collect()
    }

    /// Looks into a room. `None`: nobody is there any more.
    pub(crate) fn enter<T>(&self, user: UserId, act: impl FnOnce(&mut Room) -> T) -> Option<T> {
        lock(&self.rooms).get_mut(&user).map(act)
    }

    fn leave(&self, user: UserId) {
        let mut rooms = lock(&self.rooms);
        if rooms.get(&user).is_some_and(|room| room.events.receiver_count() == 0) {
            rooms.remove(&user);
        }
    }
}

impl Room {
    /// Sends what a comparison has found.
    pub fn tell(&mut self, event: Live) {
        let _ = self.events.send(Arc::new(event));
    }
}

/// One open stream of one customer.
#[derive(Debug)]
pub struct Listener {
    events: Option<broadcast::Receiver<Arc<Live>>>,
    user: UserId,
    bus: Arc<Bus>,
}

impl Listener {
    /// The next event. `None`: this server is stopping, connect again.
    pub async fn next(&mut self) -> Option<Arc<Live>> {
        next(self.events.as_mut()?, |event| event, || Arc::new(Live::Resync)).await
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // First the receiver goes, then the bus looks whether it was the last one.
        self.events = None;
        self.bus.leave(self.user);
    }
}

/// The operators' stream: every customer's events.
#[derive(Debug)]
pub struct Everybody {
    events: broadcast::Receiver<(UserId, Arc<Live>)>,
}

impl Everybody {
    /// The next event and whose it is. `Resync` stands for lost events and then belongs to customer 0.
    pub async fn next(&mut self) -> Option<(UserId, Arc<Live>)> {
        next(&mut self.events, |event| event, || (UserId(0), Arc::new(Live::Resync))).await
    }
}

async fn next<T: Clone, R>(
    events: &mut broadcast::Receiver<T>,
    give: impl Fn(T) -> R,
    lost: impl Fn() -> R,
) -> Option<R> {
    match events.recv().await {
        Ok(event) => Some(give(event)),
        Err(RecvError::Lagged(_)) => {
            // The older events that are still there would only repeat what loading again shows.
            *events = events.resubscribe();
            Some(lost())
        }
        Err(RecvError::Closed) => None,
    }
}

#[cfg(test)]
mod tests {
    use blance_money::Micros;
    use blance_shapes::Balance;

    use super::*;

    fn balance(rupiah: i64) -> Live {
        Live::Balance { balance: Balance { balance_idr_micro: Micros::rupiah(rupiah), ..Balance::default() } }
    }

    #[tokio::test]
    async fn events_reach_every_stream_of_the_customer_and_nobody_else() {
        let bus = Bus::new();
        let (mut a, mut b, mut other) = (bus.of(UserId(1)), bus.of(UserId(1)), bus.of(UserId(2)));
        let mut operators = bus.all();
        bus.emit(UserId(1), balance(5));
        assert_eq!(*a.next().await.unwrap(), balance(5));
        assert_eq!(*b.next().await.unwrap(), balance(5));
        assert_eq!(operators.next().await.unwrap().0, UserId(1));
        bus.emit(UserId(2), balance(7));
        assert_eq!(*other.next().await.unwrap(), balance(7));
    }

    #[tokio::test]
    async fn a_slow_reader_loses_events_and_is_told_to_load_again() {
        let bus = Bus::new();
        let mut slow = bus.of(UserId(1));
        for n in 0..1_000 {
            bus.emit(UserId(1), balance(n));
        }
        assert_eq!(*slow.next().await.unwrap(), Live::Resync);
        bus.emit(UserId(1), balance(-1));
        assert_eq!(*slow.next().await.unwrap(), balance(-1), "after that it follows again");
    }

    #[tokio::test]
    async fn a_customer_nobody_listens_to_costs_nothing() {
        let bus = Bus::new();
        assert!(!bus.is_wanted(UserId(1)));
        bus.emit(UserId(1), balance(1));
        let (a, b) = (bus.of(UserId(1)), bus.of(UserId(1)));
        assert!(bus.is_wanted(UserId(1)) && !bus.is_wanted(UserId(2)));
        drop(a);
        assert_eq!(bus.listeners(), 1);
        drop(b);
        assert_eq!(bus.listeners(), 0);
        let everybody = bus.all();
        assert!(bus.is_wanted(UserId(2)));
        drop(everybody);
        assert!(!bus.is_wanted(UserId(2)));
    }

    #[tokio::test]
    async fn a_stopping_server_sends_its_readers_away() {
        let bus = Bus::new();
        let mut reader = bus.of(UserId(1));
        bus.hang_up();
        assert_eq!(*reader.next().await.unwrap(), Live::Resync);
        assert!(reader.next().await.is_none());
        drop(reader);
        assert_eq!(bus.listeners(), 0);
    }
}
