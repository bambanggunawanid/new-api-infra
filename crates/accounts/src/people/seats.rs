//! Who may have work done at the same time: at most two pieces for one name or account. A crowd of attempts for one name
//! would add up small differences in the work until they can be measured, and one customer could fill the whole line.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// A second one, because people press a button twice.
const AT_ONCE: u32 = 2;

/// The seats that are taken now. As many names as there are requests at work, never more.
#[derive(Default)]
pub(crate) struct Seats(Mutex<HashMap<String, u32>>);

/// A seat. Free again when it is dropped.
pub(crate) struct Seat<'s> {
    seats: &'s Seats,
    who: String,
}

impl Seats {
    /// `None`: two are at work for this name already.
    pub fn take(&self, who: &str) -> Option<Seat<'_>> {
        let mut seats = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = seats.entry(who.to_owned()).or_default();
        if *taken >= AT_ONCE {
            return None;
        }
        *taken += 1;
        Some(Seat { seats: self, who: who.to_owned() })
    }
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        let mut seats = self.seats.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(taken) = seats.get_mut(&self.who) {
            *taken -= 1;
            if *taken == 0 {
                seats.remove(&self.who);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_for_one_name_and_nothing_is_left_behind() {
        let seats = Seats::default();
        let first = seats.take("budi").unwrap();
        let second = seats.take("budi").unwrap();
        assert!(seats.take("budi").is_none() && seats.take("ayu").is_some());
        drop(first);
        assert!(seats.take("budi").is_some());
        drop(second);
        assert!(seats.0.lock().unwrap().is_empty());
    }
}
