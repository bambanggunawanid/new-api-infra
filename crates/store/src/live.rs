//! Live events: what a customer's open pages, command line and apps are told while it happens.
//!
//! The bus lives inside this process, is bounded, and never makes a request wait. A reader that is too slow loses events
//! and gets [`Live::Resync`]: load everything again. Changes made by another server, or by a host command, are found
//! once a second by comparing (see `compare.rs`) and are sent as the same events.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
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
pub struct Bus(Mutex<House>);

#[derive(Debug)]
struct House {
    rooms: HashMap<UserId, Room>,
    /// Events whose commit is under way: the change can already be read and nobody has been told yet.
    coming: HashMap<UserId, usize>,
    /// The operators' view. `None` while the bus is hung up.
    hall: Option<broadcast::Sender<(UserId, Arc<Live>)>>,
    /// The store has closed: it is never picked up again.
    is_over: bool,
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
        let hall = Some(broadcast::channel(HALL).0);
        Arc::new(Self(Mutex::new(House { rooms: HashMap::new(), coming: HashMap::new(), hall, is_over: false })))
    }

    /// Tells everybody who listens to this customer. Inside a transaction use [`Tx::emit`](crate::Tx::emit) instead: an
    /// event must not go out before its commit.
    pub fn emit(&self, user: UserId, event: Live) {
        let event = Arc::new(event);
        let mut house = lock(&self.0);
        if let Some(room) = house.rooms.get_mut(&user) {
            room.turn += 1;
            if let Some(known) = &mut room.known {
                known.hear(&event);
            }
            // An error means that the last reader has just left.
            let _ = room.events.send(event.clone());
        }
        if let Some(hall) = &house.hall {
            let _ = hall.send((user, event));
        }
    }

    /// Says before a commit whose events follow it. Until they are out, what is read about these customers is ahead of what
    /// they have been told, and a comparison would tell them everything twice, in the wrong order.
    pub(crate) fn expect(&self, events: &[(UserId, Live)]) {
        if !events.is_empty() {
            let coming = &mut lock(&self.0).coming;
            for (user, _) in events {
                *coming.entry(*user).or_default() += 1;
            }
        }
    }

    /// The events that were expected are out, or never come because the commit has failed.
    pub(crate) fn expected(&self, users: &[UserId]) {
        if !users.is_empty() {
            let coming = &mut lock(&self.0).coming;
            for user in users {
                if let Entry::Occupied(mut left) = coming.entry(*user) {
                    *left.get_mut() -= 1;
                    if *left.get() == 0 {
                        left.remove();
                    }
                }
            }
        }
    }

    /// The events of one customer from now on. While the bus is hung up: one last [`Live::Resync`] and the end.
    ///
    /// [`Store::listen`](crate::Store::listen) also gives the state they start from, without a gap in between.
    pub fn of(self: &Arc<Self>, user: UserId) -> Listener {
        let mut house = lock(&self.0);
        let events = if house.hall.is_none() {
            last_word(Arc::new(Live::Resync))
        } else {
            let new = || Room { events: broadcast::channel(ROOM).0, turn: 0, known: None };
            house.rooms.entry(user).or_insert_with(new).events.subscribe()
        };
        Listener { events: Some(events), user, bus: self.clone() }
    }

    /// The events of all customers, for the operators.
    pub fn all(&self) -> Everybody {
        let events = lock(&self.0).hall.as_ref().map(broadcast::Sender::subscribe);
        Everybody { events: events.unwrap_or_else(|| last_word((UserId(0), Arc::new(Live::Resync)))) }
    }

    /// Whether anybody would hear an event of this customer.
    pub fn is_wanted(&self, user: UserId) -> bool {
        let house = lock(&self.0);
        house.hall.as_ref().is_some_and(|hall| hall.receiver_count() > 0) || house.rooms.contains_key(&user)
    }

    /// Ends every stream with a last [`Live::Resync`], so that browsers and programs connect to the other server. A
    /// stream that is opened afterwards ends in the same way, until this server gets the jobs again.
    pub fn hang_up(&self) {
        let mut house = lock(&self.0);
        for (_, room) in house.rooms.drain() {
            let _ = room.events.send(Arc::new(Live::Resync));
        }
        if let Some(hall) = house.hall.take() {
            let _ = hall.send((UserId(0), Arc::new(Live::Resync)));
        }
    }

    /// Opens streams again: this server has the jobs once more, for example after a deploy that was taken back.
    pub(crate) fn pick_up(&self) {
        let mut house = lock(&self.0);
        if house.hall.is_none() && !house.is_over {
            house.hall = Some(broadcast::channel(HALL).0);
        }
    }

    /// [`Bus::hang_up`] for ever.
    pub(crate) fn end(&self) {
        lock(&self.0).is_over = true;
        self.hang_up();
    }

    pub(crate) fn is_hung_up(&self) -> bool {
        lock(&self.0).hall.is_none()
    }

    /// How many customers have a stream open here.
    pub fn listeners(&self) -> usize {
        lock(&self.0).rooms.len()
    }

    pub(crate) fn users(&self) -> Vec<UserId> {
        lock(&self.0).rooms.keys().copied().collect()
    }

    /// Looks into a room. `None`: nobody is there any more.
    pub(crate) fn enter<T>(&self, user: UserId, act: impl FnOnce(&mut Room) -> T) -> Option<T> {
        lock(&self.0).rooms.get_mut(&user).map(act)
    }

    /// The same for somebody who has read the customer's state since the room had this `turn`. `Some(None)`: an event has
    /// overtaken it, or is about to; read again.
    pub(crate) fn enter_with_news<T>(
        &self,
        user: UserId,
        turn: u64,
        act: impl FnOnce(&mut Room) -> T,
    ) -> Option<Option<T>> {
        let mut house = lock(&self.0);
        let is_coming = house.coming.contains_key(&user);
        let room = house.rooms.get_mut(&user)?;
        Some((room.turn == turn && !is_coming).then(|| act(room)))
    }

    fn leave(&self, user: UserId) {
        let rooms = &mut lock(&self.0).rooms;
        if rooms.get(&user).is_some_and(|room| room.events.receiver_count() == 0) {
            rooms.remove(&user);
        }
    }
}

/// A stream that has already ended: it gives one [`Live::Resync`] and then nothing.
fn last_word<T: Clone>(word: T) -> broadcast::Receiver<T> {
    let (events, last) = broadcast::channel(1);
    let _ = events.send(word);
    last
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
    async fn nobody_compares_while_an_event_is_on_its_way() {
        let bus = Bus::new();
        let _listener = bus.of(UserId(1));
        let look = |turn| bus.enter_with_news(UserId(1), turn, |room| room.turn);
        assert_eq!(look(0), Some(Some(0)));
        bus.expect(&[(UserId(1), balance(1)), (UserId(1), balance(2)), (UserId(2), balance(3))]);
        assert_eq!(look(0), Some(None));
        bus.emit(UserId(1), balance(1));
        bus.expected(&[UserId(1)]);
        assert_eq!(look(1), Some(None), "one is still to come");
        bus.expected(&[UserId(1), UserId(2)]);
        assert_eq!((look(1), look(0)), (Some(Some(1)), Some(None)));
        assert_eq!(bus.enter_with_news(UserId(2), 0, |_| ()), None, "nobody is there");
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

    #[tokio::test]
    async fn a_stream_that_opens_after_the_end_ends_too_until_the_server_is_active_again() {
        let bus = Bus::new();
        let mut operators = bus.all();
        bus.hang_up();
        assert_eq!(*operators.next().await.unwrap().1, Live::Resync);
        assert!(operators.next().await.is_none());
        let (mut late, mut operators) = (bus.of(UserId(1)), bus.all());
        assert_eq!(*late.next().await.unwrap(), Live::Resync);
        assert!(late.next().await.is_none());
        assert_eq!(*operators.next().await.unwrap().1, Live::Resync);
        assert!(operators.next().await.is_none());
        assert!(!bus.is_wanted(UserId(1)) && bus.listeners() == 0);
        bus.pick_up();
        let mut again = bus.of(UserId(1));
        bus.emit(UserId(1), balance(5));
        assert_eq!(*again.next().await.unwrap(), balance(5));
        bus.end();
        bus.pick_up();
        assert!(bus.is_hung_up(), "a closed store stays closed");
    }
}
