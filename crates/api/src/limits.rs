//! How often somebody may come. Counted in memory: a second server during a deploy counts by itself, which is close enough.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blance_common::Ms;

/// So many calls in this time, for each account, network or Telegram user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// Routes with the same name share one counter.
    pub name: &'static str,
    pub most: u32,
    pub per: Duration,
}

impl Limit {
    pub(crate) const fn a_minute(name: &'static str, most: u32) -> Self {
        Self { name, most, per: Duration::from_secs(60) }
    }
}

/// More counters than this are never kept.
const MOST: usize = 50_000;

/// Which limit and for whom; until when, and how often.
type Counters = HashMap<(&'static str, String), (Ms, u32)>;

#[derive(Default)]
pub(crate) struct Limits(Mutex<Counters>);

impl Limits {
    /// Counts one. `Err`: too many, with the time until the counter begins again.
    pub fn count(&self, limit: Limit, who: &str, now: Ms) -> Result<(), Duration> {
        self.add(limit, who, now, 1)
    }

    /// Asks without counting: for limits that only count what went wrong.
    pub fn is_open(&self, limit: Limit, who: &str, now: Ms) -> Result<(), Duration> {
        self.add(limit, who, now, 0)
    }

    fn add(&self, limit: Limit, who: &str, now: Ms, times: u32) -> Result<(), Duration> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let name = (limit.name, who.to_owned());
        if all.len() >= MOST && !all.contains_key(&name) {
            all.retain(|_, (until, _)| *until > now);
            if all.len() >= MOST {
                // Somebody uses very many networks. Nobody is locked out for it.
                all.clear();
            }
        }
        let end = now.plus(limit.per);
        let (until, count) = all.entry(name).or_insert((end, 0));
        // A clock that was set back must not lock anybody out for longer than the limit says.
        if *until <= now || *until > end {
            (*until, *count) = (end, 0);
        }
        *count = count.saturating_add(times);
        let is_over = if times == 0 { *count >= limit.most } else { *count > limit.most };
        if is_over { Err(until.since(now)) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Ms = Ms::new(1_798_009_200_000);

    #[test]
    fn a_limit_counts_for_one_name_and_begins_again() {
        let limit = Limit::a_minute("look", 2);
        let limits = Limits::default();
        assert!(limits.count(limit, "a", START).is_ok() && limits.count(limit, "a", START).is_ok());
        let half = START.plus(Duration::from_secs(30));
        assert_eq!(limits.count(limit, "a", half), Err(Duration::from_secs(30)));
        assert!(limits.count(limit, "b", half).is_ok());
        assert!(limits.count(Limit { name: "other", ..limit }, "a", half).is_ok());
        assert!(limits.count(limit, "a", START.plus(limit.per)).is_ok());
        assert!(limits.count(limit, "a", START).is_ok(), "the clock was set back");
    }

    #[test]
    fn asking_does_not_count() {
        let limit = Limit::a_minute("wrong", 1);
        let limits = Limits::default();
        for _ in 0..5 {
            assert!(limits.is_open(limit, "a", START).is_ok());
        }
        assert!(limits.count(limit, "a", START).is_ok());
        assert!(limits.is_open(limit, "a", START).is_err());
    }

    #[test]
    fn the_counters_never_fill_the_memory() {
        let (limit, limits) = (Limit::a_minute("look", 1), Limits::default());
        for n in 0..=MOST {
            assert!(limits.count(limit, &n.to_string(), START).is_ok());
        }
        assert!(limits.0.lock().unwrap().len() <= MOST);
    }
}
