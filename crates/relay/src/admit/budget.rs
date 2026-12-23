//! Memory for the bodies of all requests together. Nobody waits for it: whoever finds none left is told to try again.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// At most this much for one account.
pub(crate) const PER_ACCOUNT: u64 = 96 << 20;

/// How much is in use.
#[derive(Debug, Default)]
pub(crate) struct Used(AtomicU64);

impl Used {
    /// Takes `amount` if no more than `most` are in use afterwards.
    fn take(&self, amount: u64, most: u64) -> bool {
        let fits = |used: u64| used.checked_add(amount).filter(|sum| *sum <= most);
        self.0.fetch_update(Ordering::Relaxed, Ordering::Relaxed, fits).is_ok()
    }

    fn give_back(&self, amount: u64) {
        self.0.fetch_sub(amount, Ordering::Relaxed);
    }

    pub fn now(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Memory that one request uses. It is given back when this is dropped.
#[derive(Debug)]
pub(crate) struct Room {
    all: Arc<Used>,
    account: Arc<Used>,
    /// For everybody together, from the settings at the beginning of the request.
    most: u64,
    amount: u64,
}

impl Room {
    pub fn new(all: Arc<Used>, account: Arc<Used>, most: u64) -> Self {
        Self { all, account, most, amount: 0 }
    }

    /// Takes more. `false`: there is none left.
    pub fn grow(&mut self, more: u64) -> bool {
        self.grow_to_at_most(more, self.most, PER_ACCOUNT)
    }

    /// The same for an answer that has already cost something: it may go a quarter above the limit, so that uploads never
    /// destroy an answer that is nearly complete.
    pub fn grow_for_answer(&mut self, more: u64) -> bool {
        self.grow_to_at_most(more, self.most + self.most / 4, PER_ACCOUNT * 2)
    }

    fn grow_to_at_most(&mut self, more: u64, all: u64, account: u64) -> bool {
        if !self.account.take(more, account) {
            return false;
        }
        if !self.all.take(more, all) {
            self.account.give_back(more);
            return false;
        }
        self.amount += more;
        true
    }

    /// Gives a part back.
    pub fn shrink(&mut self, less: u64) {
        let less = less.min(self.amount);
        self.amount -= less;
        self.all.give_back(less);
        self.account.give_back(less);
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.shrink(self.amount);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_3_the_budget_is_shared_and_given_back() {
        let (all, ann, ben) = (Arc::new(Used::default()), Arc::new(Used::default()), Arc::new(Used::default()));
        let most = 150 << 20;
        let mut a = Room::new(all.clone(), ann.clone(), most);
        assert!(a.grow(96 << 20));
        assert!(!a.grow(1), "one account has 96 MB");
        let mut b = Room::new(all.clone(), ben.clone(), most);
        assert!(b.grow(54 << 20) && !b.grow(1), "all together have the budget");
        assert_eq!((all.now(), ben.now()), (150 << 20, 54 << 20));
        assert!(b.grow_for_answer(1 << 20), "an answer that was paid for still fits");
        b.shrink(5 << 20);
        assert_eq!(ben.now(), 50 << 20);
        drop(a);
        assert!(b.grow(40 << 20));
        drop(b);
        assert_eq!((all.now(), ann.now(), ben.now()), (0, 0, 0));
    }
}
