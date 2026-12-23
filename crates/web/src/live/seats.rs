//! How many live streams may be open (35-security.md 5).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

const OF_A_SESSION: usize = 3;
const OF_A_CUSTOMER: usize = 10;
const OF_THE_SERVER: usize = 2_000;

/// The open streams by session and by customer.
#[derive(Clone, Debug, Default)]
pub struct Seats(Arc<Mutex<Taken>>);

#[derive(Debug, Default)]
struct Taken {
    all: usize,
    by: HashMap<String, usize>,
}

/// One open stream. It gives its place back when it is dropped.
#[derive(Debug)]
pub(super) struct Seat {
    seats: Seats,
    session: String,
    customer: String,
}

impl Seats {
    /// `None`: there are enough already.
    pub(super) fn take(&self, session: &str, customer: &str) -> Option<Seat> {
        let (session, customer) = (format!("s:{session}"), format!("c:{customer}"));
        let mut taken = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let of = |name: &str| taken.by.get(name).copied().unwrap_or(0);
        if taken.all >= OF_THE_SERVER || of(&session) >= OF_A_SESSION || of(&customer) >= OF_A_CUSTOMER {
            return None;
        }
        taken.all += 1;
        for name in [&session, &customer] {
            *taken.by.entry(name.clone()).or_default() += 1;
        }
        drop(taken);
        Some(Seat { seats: self.clone(), session, customer })
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut taken = self.seats.0.lock().unwrap_or_else(PoisonError::into_inner);
        taken.all = taken.all.saturating_sub(1);
        for name in [&self.session, &self.customer] {
            if let Some(count) = taken.by.get_mut(name) {
                *count -= 1;
                if *count == 0 {
                    taken.by.remove(name);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_5_three_streams_of_a_session_and_ten_of_an_account() {
        let seats = Seats::default();
        let mut open: Vec<_> = (0..3).filter_map(|_| seats.take("a", "rina")).collect();
        assert_eq!(open.len(), 3);
        assert!(seats.take("a", "rina").is_none());
        for session in ["b", "c", "d"] {
            open.extend((0..3).filter_map(|_| seats.take(session, "rina")));
        }
        assert_eq!(open.len(), 10);
        assert!(seats.take("e", "budi").is_some(), "another customer has places of their own");
        open.clear();
        assert!(seats.take("a", "rina").is_some());
        assert!(seats.0.lock().unwrap().by.is_empty());
    }

    #[test]
    fn security_5_the_server_has_a_last_place() {
        let seats = Seats::default();
        let open: Vec<_> = (0..2_001).filter_map(|n| seats.take(&n.to_string(), &n.to_string())).collect();
        assert_eq!(open.len(), 2_000);
    }
}
