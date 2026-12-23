//! Finds what another process has changed for the customers who have a live stream open here (00-overview.md 4).
//!
//! Two servers overlap in every deploy, and host commands write too. Their events are not on this bus. So once a second,
//! when the file has changed, the state of each customer who listens is read and compared with what the stream has told
//! so far. Differences go out as ordinary events.

use std::collections::{HashMap, HashSet};

use blance_common::{Id, Key as KeyRef, OrderId, Req, UserId};
use blance_shapes::{Balance, Key, Live, RequestRow};

use crate::facts::{self, Facts, Payment};
use crate::live::Bus;
use crate::{Conn, StoreError};

/// What the streams of one customer have been told.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Known {
    balance: Balance,
    keys: HashMap<Id<KeyRef>, Key>,
    running: HashSet<Id<Req>>,
    payments: HashMap<OrderId, Payment>,
}

impl From<&Facts> for Known {
    fn from(facts: &Facts) -> Self {
        Self {
            balance: facts.balance,
            keys: facts.keys.iter().map(|key| (key.id, facts::quiet(key.clone()))).collect(),
            running: facts.running.iter().map(|request| request.id).collect(),
            payments: facts.payments.iter().map(|payment| (payment.id, *payment)).collect(),
        }
    }
}

impl Known {
    /// Takes in an event that this process has sent itself, so that it is not found again as a difference.
    pub fn hear(&mut self, event: &Live) {
        match event {
            Live::Balance { balance } => self.balance = *balance,
            Live::KeyState { key } => {
                self.keys.insert(key.id, facts::quiet(key.clone()));
            }
            Live::KeyDeleted { key_id } => {
                self.keys.remove(key_id);
            }
            Live::Admitted { request } => {
                self.running.insert(request.id);
            }
            Live::Settled { request } => {
                self.running.remove(&request.id);
            }
            Live::PaymentState { order_id, state, amount_idr } => {
                let payment = Payment { id: *order_id, state: *state, rupiah: *amount_idr };
                if payment.is_open() {
                    self.payments.insert(*order_id, payment);
                } else {
                    self.payments.remove(order_id);
                }
            }
            Live::FirstByte { .. } | Live::Progress { .. } | Live::Refused { .. } | Live::Resync => {}
        }
    }
}

/// What is there now, with the last word about requests and payments that are no longer open.
struct Look {
    facts: Facts,
    ended: Vec<RequestRow>,
    decided: Vec<Payment>,
}

fn look(c: &Conn, user: UserId, known: &Known) -> Result<Look, StoreError> {
    let facts = facts::of(c, user)?;
    let mut ended = Vec::new();
    for id in known.running.iter().filter(|id| facts.running.iter().all(|now| now.id != **id)) {
        ended.extend(facts::request_of(c, user, *id)?);
    }
    let mut decided = Vec::new();
    for id in known.payments.keys().filter(|id| facts.payments.iter().all(|now| now.id != **id)) {
        decided.extend(facts::payment(c, *id)?);
    }
    Ok(Look { facts, ended, decided })
}

/// The events that lead from what is known to what is there.
fn differences(known: &Known, look: Look) -> Vec<Live> {
    let mut events = Vec::new();
    for request in look.facts.running.iter().rev().filter(|r| !known.running.contains(&r.id)) {
        events.push(Live::Admitted { request: request.clone() });
    }
    events.extend(look.ended.into_iter().map(|request| Live::Settled { request }));
    if look.facts.balance != known.balance {
        events.push(Live::Balance { balance: look.facts.balance });
    }
    for key in &look.facts.keys {
        if known.keys.get(&key.id) != Some(&facts::quiet(key.clone())) {
            events.push(Live::KeyState { key: key.clone() });
        }
    }
    for id in known.keys.keys().filter(|id| look.facts.keys.iter().all(|key| facts::key_ref(key) != **id)) {
        events.push(Live::KeyDeleted { key_id: *id });
    }
    let changed = look.facts.payments.iter().filter(|p| known.payments.get(&p.id) != Some(p));
    for payment in changed.chain(&look.decided) {
        events.push(Live::PaymentState { order_id: payment.id, state: payment.state, amount_idr: payment.rupiah });
    }
    events
}

/// Compares every customer who listens. Returns `false` when one of them has to be looked at again, because an event of
/// this process went out while the state was being read.
pub(crate) fn all(bus: &Bus, c: &Conn) -> Result<bool, StoreError> {
    let mut complete = true;
    for user in bus.users() {
        let Some((turn, known)) = bus.enter(user, |room| (room.turn, room.known.clone())) else { continue };
        let look = match look(c, user, known.as_ref().unwrap_or(&Known::default())) {
            Ok(look) => look,
            // The customer has just been erased.
            Err(StoreError::NotFound(_)) => continue,
            Err(error) => return Err(error),
        };
        let now = Known::from(&look.facts);
        let events = known.map(|known| differences(&known, look)).unwrap_or_default();
        complete &= bus
            .enter(user, |room| {
                if room.turn != turn {
                    return false;
                }
                room.known = Some(now);
                events.into_iter().for_each(|event| room.tell(event));
                true
            })
            .unwrap_or(true);
    }
    Ok(complete)
}
