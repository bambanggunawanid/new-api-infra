//! Why requests failed: one entry for each cause, with the keys it happened to.

use blance_common::{Id, Key, Ms};
use blance_money::Micros;
use blance_views::Cause;
use serde::Serialize;

use super::filter::Filter;

/// Causes that stand there at once. The others are one press away.
const AT_ONCE: usize = 5;
/// Keys of one cause with their own number.
const KEYS: usize = 6;
/// Causes with a repair at the key itself. They stand there once for each key, while there are few.
const OF_THE_KEY: [&str; 5] =
    ["api_key_spend_limit_exceeded", "model_not_allowed", "ip_not_allowed", "key_paused", "key_expired"];

/// "Why 31 failed".
#[derive(Default, Serialize)]
pub(super) struct Causes {
    /// All of them together.
    times: u64,
    first: Vec<OneCause>,
    more: Vec<OneCause>,
    more_times: u64,
}

#[derive(Serialize)]
struct OneCause {
    code: String,
    times: u64,
    at: Ms,
    /// What was left at the newest one. Nothing when it happened to several keys and one of them had nothing left.
    left_idr_micro: Option<Micros>,
    /// The only key it happened to: then the repair leads to it.
    key_id: Option<Id<Key>>,
    keys: Vec<CauseKey>,
    /// Requests of keys that are not named here.
    other_times: u64,
    href: String,
}

#[derive(Serialize)]
struct CauseKey {
    name: String,
    tile: u32,
    times: u64,
    href: String,
}

impl Causes {
    /// `all` has one row for each cause and key, the most frequent first. `failed` is the number in the headline.
    pub fn new(all: &[Cause], failed: u64, filter: &Filter) -> Self {
        let mut groups = grouped(all, |cause| OF_THE_KEY.contains(&cause.code.as_str()));
        if groups.len() > AT_ONCE {
            groups = grouped(all, |_| false);
        }
        let mut causes: Vec<OneCause> = groups.into_iter().map(|rows| one(&rows, filter)).collect();
        causes.sort_by_key(|cause| std::cmp::Reverse((cause.times, cause.at)));
        let more = causes.split_off(causes.len().min(AT_ONCE));
        Self { times: failed, more_times: more.iter().map(|cause| cause.times).sum(), first: causes, more }
    }
}

/// The rows of each cause together, without those that stand `alone`.
fn grouped(all: &[Cause], alone: impl Fn(&Cause) -> bool) -> Vec<Vec<Cause>> {
    let mut groups: Vec<Vec<Cause>> = Vec::new();
    for cause in all {
        let known = groups
            .iter_mut()
            .find(|rows| rows.first().is_some_and(|row| row.code == cause.code))
            .filter(|_| !alone(cause));
        match known {
            Some(rows) => rows.push(cause.clone()),
            None => groups.push(vec![cause.clone()]),
        }
    }
    groups
}

fn one(rows: &[Cause], filter: &Filter) -> OneCause {
    let code = rows.first().map(|row| row.code.clone()).unwrap_or_default();
    let only = if let [row] = rows { row.key_id } else { None };
    let left = rows.iter().map(|row| row.left_idr_micro.unwrap_or_default()).min();
    let of = |key: &str| filter.with(&[("state", "failed"), ("cause", &code), ("key", key)]);
    let named = |row: &Cause| {
        let id = row.key_id?;
        Some(CauseKey { name: row.key_name.clone(), tile: row.tile, times: row.times, href: of(&id.to_string()) })
    };
    let times = rows.iter().map(|row| row.times).sum();
    let keys: Vec<CauseKey> = rows.iter().filter_map(named).take(KEYS).collect();
    let href = match only {
        Some(id) => of(&id.to_string()),
        None => filter.with(&[("state", "failed"), ("cause", &code)]),
    };
    OneCause {
        times,
        at: rows.iter().map(|row| row.at).max().unwrap_or(Ms::new(0)),
        left_idr_micro: left,
        key_id: only,
        other_times: times - keys.iter().map(|key| key.times).sum::<u64>(),
        keys,
        href,
        code,
    }
}

#[cfg(test)]
mod tests {
    use blance_common::Zone;

    use super::*;

    fn cause(code: &str, key: &str, times: u64, left: i64) -> Cause {
        Cause {
            code: code.into(),
            times,
            at: Ms::new(i64::try_from(times).unwrap()),
            key_id: Some(Id::random()),
            key_name: key.into(),
            tile: 1,
            model: String::new(),
            left_idr_micro: Some(Micros::rupiah(left)),
            says: "",
            fix: "",
        }
    }

    #[test]
    fn a_cause_stands_there_once_with_the_keys_it_happened_to() {
        let filter = Filter::read(&super::super::filter::Asked::default(), &Zone::jakarta());
        let mut rows = vec![cause("provider_timeout", "a", 16, 0), cause("api_key_spend_limit_exceeded", "b", 14, 3)];
        rows.extend((0..7).map(|n| cause("provider_timeout", &format!("k{n}"), 2, 0)));
        rows.extend((0..5).map(|n| cause(&format!("code_{n}"), "a", 1, 0)));
        let causes = Causes::new(&rows, 49, &filter);
        let first = &causes.first[0];
        assert_eq!((first.times, first.keys.len(), first.other_times, first.key_id), (30, 6, 4, None));
        assert_eq!(first.href, "/app/requests?state=failed&cause=provider_timeout");
        assert!(causes.first[1].key_id.is_some() && causes.first[1].href.contains("&key=key_"));
        assert_eq!((causes.times, causes.first.len(), causes.more.len(), causes.more_times), (49, 5, 2, 2));
    }

    #[test]
    fn a_cause_that_is_repaired_at_the_key_names_each_key_while_there_are_few() {
        let filter = Filter::read(&super::super::filter::Asked::default(), &Zone::jakarta());
        let of = |keys: u64| -> Vec<u64> {
            let mut rows: Vec<Cause> =
                (0..keys).map(|n| cause("api_key_spend_limit_exceeded", &format!("k{n}"), 20 - n, 0)).collect();
            rows.extend([cause("provider_busy", "a", 2, 0), cause("provider_busy", "b", 1, 0)]);
            Causes::new(&rows, 0, &filter).first.iter().map(|cause| cause.times).collect()
        };
        assert_eq!(of(2), [20, 19, 3]);
        assert_eq!(of(5), [90, 3]);
    }
}
