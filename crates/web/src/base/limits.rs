//! Limits that belong to pages. Those for passwords, codes and orders are in the crates that own them.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blance_common::Ms;

/// So many times in this time, for each name it is counted for.
#[derive(Clone, Copy, Debug)]
pub struct Limit {
    /// Keeps the counters of different limits apart.
    pub name: &'static str,
    pub most: u32,
    pub per: Duration,
}

/// More counters than that are never kept: the oldest go first.
const MOST: usize = 50_000;

/// Which limit and for whom; since when, and how often.
type Counters = HashMap<(&'static str, String), (Ms, u32)>;

/// Counters in memory. A second server during a deploy counts by itself, which is close enough here.
#[derive(Default)]
pub(super) struct Limits(Mutex<Counters>);

impl Limits {
    /// Counts one. `Err`: too many, with the time until the next is allowed.
    pub fn count(&self, limit: Limit, who: &str, now: Ms) -> Result<(), Duration> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() >= MOST {
            all.retain(|_, (since, _)| now.since(*since) < Duration::from_secs(60));
            if all.len() >= MOST {
                all.clear();
            }
        }
        let (since, times) = all.entry((limit.name, who.to_owned())).or_insert((now, 0));
        let past = now.since(*since);
        if past >= limit.per {
            (*since, *times) = (now, 0);
        }
        *times = times.saturating_add(1);
        if *times > limit.most { Err(limit.per.saturating_sub(past)) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_counts_for_one_name_and_begins_again() {
        let limit = Limit { name: "find", most: 2, per: Duration::from_secs(60) };
        let (limits, start) = (Limits::default(), Ms::new(1_798_009_200_000));
        assert!(limits.count(limit, "a", start).is_ok() && limits.count(limit, "a", start).is_ok());
        let half = start.plus(Duration::from_secs(30));
        assert_eq!(limits.count(limit, "a", half), Err(Duration::from_secs(30)));
        assert!(limits.count(limit, "b", half).is_ok());
        assert!(limits.count(Limit { name: "other", ..limit }, "a", half).is_ok());
        assert!(limits.count(limit, "a", start.plus(limit.per)).is_ok());
    }
}
