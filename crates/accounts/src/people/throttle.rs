//! Counters of attempts, in memory: at most 100,000, the oldest go first. Those of names typed at sign-in are also written
//! to the database, whether anybody has the name or not.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher as _, RandomState};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blance_common::Ms;
use blance_store::throttles::{self, Rule, Throttle};
use blance_store::{StoreError, Tx};

const MOST: usize = 100_000;
const NEVER: Duration = Duration::from_secs(100 * 365 * 24 * 60 * 60);

const fn minutes(minutes: u64) -> Duration {
    Duration::from_secs(minutes * 60)
}

/// `most` failures in `window`, then `block`.
const fn rule(most: u32, window: Duration, block: Duration) -> Rule {
    Rule { most, window, block }
}

/// Wrong passwords in a browser that has signed in to this account before.
pub(crate) const KNOWN_BROWSER: Rule = rule(10, minutes(15), minutes(15));
/// Wrong passwords for one name from other browsers: then a check that a person is there …
pub(crate) const NAME_SHORT: Rule = rule(5, minutes(15), Duration::ZERO);
/// … then a pause …
pub(crate) const NAME_HOUR: Rule = rule(20, minutes(60), minutes(15));
/// … and after so many in a row only a new password helps.
pub(crate) const NAME_ROW: Rule = rule(100, NEVER, NEVER);
/// Wrong passwords from one network, for any name.
pub(crate) const NET_SHORT: Rule = rule(30, minutes(15), Duration::ZERO);
pub(crate) const NET_HOUR: Rule = rule(200, minutes(60), minutes(15));
/// Wrong passwords everywhere together.
pub(crate) const EVERYWHERE: Rule = rule(300, minutes(1), Duration::ZERO);
/// Wrong codes of one account. The password was right each time.
pub(crate) const CODE_HOUR: Rule = rule(10, minutes(60), minutes(60));
pub(crate) const CODE_ROW: Rule = rule(100, NEVER, NEVER);
/// So many wrong codes after a right password in one hour, and the owner is told.
pub(crate) const CODES_TOLD: u32 = 5;
/// Answers to "Confirm it's you", right or wrong: one is enough for 15 minutes.
pub(crate) const CONFIRM: Rule = rule(10, minutes(15), minutes(15));
pub(crate) const FORGOT_POSTS: Rule = rule(10, minutes(60), Duration::ZERO);
pub(crate) const FORGOT_MAILS: Rule = rule(3, minutes(60), Duration::ZERO);
pub(crate) const SIGNUP_POSTS: Rule = rule(20, minutes(60), Duration::ZERO);
/// New accounts from one network.
pub(crate) const SIGNUP_ACCOUNTS: Rule = rule(5, minutes(24 * 60), Duration::ZERO);
/// Welcome gifts to one network.
pub(crate) const SIGNUP_GIFTS: Rule = rule(2, minutes(24 * 60), Duration::ZERO);
/// Mails with a code to one address.
pub(crate) const CODE_MAILS: Rule = rule(5, minutes(60), Duration::ZERO);
/// Exports of one account: each of them reads a lot.
pub(crate) const EXPORTS: Rule = rule(5, minutes(60), Duration::ZERO);
/// Forms of one session.
pub(crate) const FORMS: Rule = rule(60, minutes(1), Duration::ZERO);

/// The counters of this server.
pub(crate) struct Throttles {
    buckets: Mutex<Buckets>,
    /// Names are kept as two numbers, so that 100,000 of them stay small whatever people type.
    hash: (RandomState, RandomState),
    most: usize,
}

#[derive(Default)]
struct Buckets {
    all: HashMap<(u64, u64), (Throttle, u64)>,
    by_age: BTreeMap<u64, (u64, u64)>,
    turn: u64,
}

impl Buckets {
    fn put(&mut self, key: (u64, u64), throttle: Throttle, most: usize) {
        self.turn += 1;
        if let Some((_, turn)) = self.all.insert(key, (throttle, self.turn)) {
            self.by_age.remove(&turn);
        }
        self.by_age.insert(self.turn, key);
        while self.all.len() > most
            && let Some((_, oldest)) = self.by_age.pop_first()
        {
            self.all.remove(&oldest);
        }
    }
}

/// A place that an attempt has taken in a bucket before anybody looked whether it is right.
pub(crate) struct Place {
    bucket: String,
    before: Option<Ms>,
    after: Option<Ms>,
}

/// The counters, held for several steps that belong together.
pub(crate) struct Open<'t> {
    buckets: MutexGuard<'t, Buckets>,
    throttles: &'t Throttles,
}

impl Throttles {
    pub(crate) fn new() -> Self {
        Self { buckets: Mutex::default(), hash: (RandomState::new(), RandomState::new()), most: MOST }
    }

    pub(crate) fn open(&self) -> Open<'_> {
        Open { buckets: self.buckets.lock().unwrap_or_else(PoisonError::into_inner), throttles: self }
    }

    /// Counts one more and says where the bucket stands.
    pub(crate) fn count(&self, bucket: &str, rule: Rule, now: Ms) -> Throttle {
        self.open().count(bucket, rule, now)
    }

    /// Whether one more is too many.
    pub(crate) fn is_full(&self, bucket: &str, rule: Rule, now: Ms) -> bool {
        self.open().look(bucket, rule, now).fails >= rule.most
    }

    /// Takes a place, or says how long to wait. Looking and counting are one step: of a crowd that comes at once only as
    /// many pass as one after the other would.
    pub(crate) fn take(&self, bucket: &str, rule: Rule, now: Ms) -> Result<Place, Duration> {
        let mut open = self.open();
        let stands = open.look(bucket, rule, now);
        if let Some(wait) = stands.wait(now) {
            return Err(wait);
        }
        if rule.block.is_zero() && stands.fails >= rule.most {
            return Err(stands.window_at.plus(rule.window).since(now));
        }
        Ok(open.take(bucket.to_owned(), rule, now))
    }

    /// The attempt was none after all: the password was right, or nobody looked at it.
    pub(crate) fn give_back(&self, places: impl IntoIterator<Item = Place>) {
        let mut open = self.open();
        for place in places {
            let key = self.key(&place.bucket);
            if let Some((throttle, _)) = open.buckets.all.get_mut(&key) {
                throttle.fails = throttle.fails.saturating_sub(1);
                if throttle.blocked_until == place.after {
                    throttle.blocked_until = place.before;
                }
            }
        }
    }

    pub(crate) fn clear(&self, bucket: &str) {
        let (mut open, key) = (self.open(), self.key(bucket));
        if let Some((_, turn)) = open.buckets.all.remove(&key) {
            open.buckets.by_age.remove(&turn);
        }
    }

    fn key(&self, bucket: &str) -> (u64, u64) {
        (self.hash.0.hash_one(bucket), self.hash.1.hash_one(bucket))
    }
}

impl Open<'_> {
    fn stored(&self, bucket: &str) -> Option<Throttle> {
        self.buckets.all.get(&self.throttles.key(bucket)).map(|(throttle, _)| *throttle)
    }

    /// Where a bucket stands. A window that is over counts as empty.
    pub(crate) fn look(&self, bucket: &str, rule: Rule, now: Ms) -> Throttle {
        current(self.stored(bucket), rule, now)
    }

    pub(crate) fn count(&mut self, bucket: &str, rule: Rule, now: Ms) -> Throttle {
        let mut throttle = self.look(bucket, rule, now);
        throttle.fails = throttle.fails.saturating_add(1);
        if throttle.fails >= rule.most && !rule.block.is_zero() {
            throttle.blocked_until = Some(now.plus(rule.block));
        }
        self.buckets.put(self.throttles.key(bucket), throttle, self.throttles.most);
        throttle
    }

    /// Counts, and remembers how to undo it.
    pub(crate) fn take(&mut self, bucket: String, rule: Rule, now: Ms) -> Place {
        let before = self.look(&bucket, rule, now).blocked_until;
        let after = self.count(&bucket, rule, now).blocked_until;
        Place { bucket, before, after }
    }

    /// Takes over what the database knows, from another server or from before a restart, when that is more.
    pub(crate) fn learn(&mut self, bucket: &str, saved: Throttle, rule: Rule, now: Ms) {
        let (saved, own) = (current(Some(saved), rule, now), self.look(bucket, rule, now));
        let more = if saved.fails > own.fails { saved } else { own };
        let blocked_until = saved.blocked_until.max(own.blocked_until);
        if more != own || blocked_until != own.blocked_until {
            self.buckets.put(self.throttles.key(bucket), Throttle { blocked_until, ..more }, self.throttles.most);
        }
    }
}

/// Counts one failure of a row in the database. The window of a row never ends, so its start may move along: old rows are
/// thrown away by it.
pub(crate) fn fail_in_a_row(tx: &Tx, bucket: &str, rule: Rule) -> Result<Throttle, StoreError> {
    let count = throttles::fail(tx, bucket, rule)?;
    throttles::save(tx, bucket, &Throttle { window_at: tx.now(), ..count })?;
    Ok(count)
}

/// The bucket as it counts now: empty when its window is over.
fn current(old: Option<Throttle>, rule: Rule, now: Ms) -> Throttle {
    match old {
        Some(old) if old.window_at <= now && now.since(old.window_at) < rule.window => old,
        old => Throttle { fails: 0, window_at: now, blocked_until: old.and_then(|t| t.blocked_until) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bucket_fills_blocks_and_opens_again() {
        let (throttles, now) = (Throttles::new(), Ms::new(1_798_009_200_000));
        for number in 1..20 {
            let throttle = throttles.count("budi", NAME_HOUR, now);
            assert_eq!((throttle.fails, throttle.wait(now)), (number, None));
        }
        assert_eq!(throttles.count("budi", NAME_HOUR, now).wait(now), Some(minutes(15)));
        let look = |bucket: &str, now: Ms| throttles.open().look(bucket, NAME_HOUR, now);
        assert_eq!(look("ayu", now).fails, 0, "others are not touched");
        let later = now.plus(minutes(15));
        assert_eq!(look("budi", later).wait(later), None);
        assert!(throttles.is_full("budi", NAME_HOUR, now.plus(minutes(59))));
        assert!(!throttles.is_full("budi", NAME_HOUR, now.plus(minutes(60))));
        throttles.clear("budi");
        assert_eq!(look("budi", now).wait(now), None);
    }

    #[test]
    fn a_place_that_is_given_back_was_never_taken() {
        let (throttles, now) = (Throttles::new(), Ms::new(1_798_009_200_000));
        let take = |rule: Rule, now: Ms| throttles.take("budi", rule, now);
        let mut places: Vec<Place> = (0..20).map_while(|_| take(NAME_HOUR, now).ok()).collect();
        assert_eq!(places.len(), 20);
        assert_eq!(take(NAME_HOUR, now).err(), Some(minutes(15)), "a crowd gets no more than twenty");
        throttles.give_back(places.pop());
        places.push(take(NAME_HOUR, now).ok().unwrap());
        // After the pause there is one try at a time. A right one changes nothing.
        let later = now.plus(minutes(15));
        let one = take(NAME_HOUR, later).ok();
        assert!(take(NAME_HOUR, later).is_err());
        throttles.give_back(one);
        assert!(take(NAME_HOUR, later).is_ok());
        let of_day: Vec<_> = (0..3).map(|_| throttles.take("net", SIGNUP_GIFTS, now).err()).collect();
        assert_eq!(of_day, [None, None, Some(minutes(24 * 60))]);
    }

    #[test]
    fn what_the_database_knows_counts_when_it_is_more() {
        let (throttles, now) = (Throttles::new(), Ms::new(1_798_009_200_000));
        let saved = |fails| Throttle { fails, window_at: now, blocked_until: None };
        let learn = |fails, now| throttles.open().learn("budi", saved(fails), NAME_HOUR, now);
        learn(7, now);
        assert_eq!(throttles.count("budi", NAME_HOUR, now).fails, 8);
        learn(7, now);
        assert_eq!(throttles.open().look("budi", NAME_HOUR, now).fails, 8, "an older number changes nothing");
        learn(19, now);
        assert!(throttles.count("budi", NAME_HOUR, now).wait(now).is_some(), "wrong ones at the other server count");
        let later = now.plus(minutes(61));
        learn(19, later);
        assert_eq!(throttles.open().look("budi", NAME_HOUR, later).fails, 0, "its window is over");
    }

    #[test]
    fn a_flood_of_names_uses_no_more_memory_and_the_oldest_go() {
        let mut throttles = Throttles::new();
        throttles.most = 100;
        let now = Ms::new(1_798_009_200_000);
        throttles.count("old", NAME_ROW, now);
        throttles.count("used", NAME_ROW, now);
        for number in 0..99 {
            throttles.count(&format!("name {number}"), NAME_ROW, now);
            throttles.count("used", NAME_ROW, now);
        }
        let open = throttles.open();
        assert_eq!((open.look("old", NAME_ROW, now).fails, open.look("used", NAME_ROW, now).fails), (0, 100));
        assert_eq!((open.buckets.all.len(), open.buckets.by_age.len()), (100, 100));
    }
}
