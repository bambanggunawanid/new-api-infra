use std::time::Duration;

use blance_common::{KeyId, Ms, UserId, wib};
use blance_money::Micros;
use blance_shapes::CapPeriod;
use rusqlite::Connection;

use crate::Tx;

/// So far ahead of the clock a time in the row of a key is still believed.
const AHEAD: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: i64 = 3_600_000;

/// The times in the row of a key.
#[derive(Clone, Copy, Debug)]
pub(super) struct Span {
    pub period: CapPeriod,
    pub created_at: Ms,
    /// `period_start`
    pub start: Ms,
    pub last_used_at: Option<Ms>,
}

/// What a key's time is at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Moment {
    /// The clock, but never earlier than what the key has already seen.
    pub at: Ms,
    /// The beginning of the period that contains `at`.
    pub window: Ms,
    /// The period in the row is over, and the one that begins at `window` has not been written down yet.
    pub is_new: bool,
    /// The row was written while the clock was wrong. The operators should hear of it.
    pub was_ahead: bool,
}

impl Span {
    /// The time as this key sees it.
    ///
    /// When the clock is set back over midnight, a request that is counted in today must not be followed by one of
    /// yesterday: today would begin twice, and what was spent in it would be forgotten. So for a key time stands still
    /// until the clock has caught up. Only a time that is more than a day ahead is not believed: the clock was wrong
    /// then, and a daily cap would otherwise never begin again until that day (3.4).
    pub fn at(&self, now: Ms) -> Moment {
        let is_ahead = |time: Ms| time > now.plus(AHEAD);
        let is_total = self.period == CapPeriod::Total;
        // The one period of a `total` key begins with the key, whatever the clock said then.
        let made = if is_ahead(self.created_at) && !is_total { Ms::new(0) } else { self.created_at };
        let seen = self.start.max(self.last_used_at.unwrap_or(self.start));
        let at = if is_ahead(seen) { now.max(made) } else { now.max(made).max(seen) };
        let window = start(self.period, made, at);
        Moment {
            at,
            window,
            // Strictly later, never "different": a clock that was set back over midnight must not hand out the same day
            // twice. A beginning in the future is one that is not believed.
            is_new: !is_total && (window > self.start || self.start > at),
            was_ahead: at < seen,
        }
    }

    /// Whether a request that was reserved then belongs to the period in the row (3.4).
    pub fn contains(&self, reserved_at: Ms) -> bool {
        // A `total` key has only one period, whatever the clock said. In the others a request can lie before the
        // beginning, and after the end when it was made while the clock was ahead.
        end(self.period, self.start).is_none_or(|end| reserved_at >= self.start && reserved_at < end)
    }
}

/// The beginning of the period that contains `now` (3.4): 00:00 in Jakarta, Monday for weeks, the 1st for months.
/// A key's first period begins when the key was made, and `total` has only that one.
pub(super) fn start(period: CapPeriod, created_at: Ms, now: Ms) -> Ms {
    let window = match period {
        CapPeriod::Total => return created_at,
        CapPeriod::Day => wib::day_start(now),
        CapPeriod::Week => wib::week_start(now),
        CapPeriod::Month => wib::month_start(now),
    };
    window.max(created_at)
}

/// When the period that contains `now` ends. `None`: never.
pub(super) fn end(period: CapPeriod, now: Ms) -> Option<Ms> {
    match period {
        CapPeriod::Total => None,
        CapPeriod::Day => Some(wib::next_day(now)),
        CapPeriod::Week => Some(wib::next_week(now)),
        CapPeriod::Month => Some(wib::next_month(now)),
    }
}

/// What a key's requests cost in the period that began at `start`. For a period that begins now that is nothing, except
/// when requests were made in it while the clock was wrong.
///
/// The hourly totals say it faster than the requests and just as exactly: periods begin and end at a full hour, and before
/// a key was made it had no requests.
pub(super) fn spent(
    c: &Connection,
    user: UserId,
    key: KeyId,
    period: CapPeriod,
    start: Ms,
) -> Result<Micros, rusqlite::Error> {
    let from = start.get() - start.get().rem_euclid(HOUR);
    let to = end(period, start).map_or(i64::MAX, Ms::get);
    let sql = "SELECT coalesce(sum(cost), 0) FROM usage_hours INDEXED BY usage_hours_key
               WHERE user_id = ?1 AND hour >= ?2 AND hour < ?3 AND key_id = ?4";
    c.prepare_cached(sql)?.query_row((user, from, to, key), |r| r.get(0))
}

/// Tells the operators that a key was used while the clock was wrong. Once a day, however many keys it was.
pub(super) fn tell_wrong_clock(tx: &Tx, key: impl std::fmt::Display, span: &Span) {
    let day = tx.now().get() / 86_400_000;
    let seen = span.start.max(span.last_used_at.unwrap_or(span.start));
    tx.alert(
        format!("clock:{day}"),
        format!(
            "The clock of this service was wrong: {key} was used at {seen}, and now it is {}. The key goes on with the \
             time of now; other keys that were used then do the same.",
            tx.now()
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    fn span(period: CapPeriod, made: &str, since: &str, used: Option<&str>) -> Span {
        Span { period, created_at: at(made), start: at(since), last_used_at: used.map(at) }
    }

    const OLD: &str = "2026-01-01T00:00:00Z";

    #[test]
    fn money_3_4_periods_begin_at_midnight_in_jakarta() {
        let now = at("2026-12-23T07:00:00Z"); // Wednesday, 14:00 WIB
        let old = at(OLD);
        for (period, begins, ends) in [
            (CapPeriod::Day, "2026-12-22T17:00:00Z", "2026-12-23T17:00:00Z"),
            (CapPeriod::Week, "2026-12-20T17:00:00Z", "2026-12-27T17:00:00Z"),
            (CapPeriod::Month, "2026-11-30T17:00:00Z", "2026-12-31T17:00:00Z"),
        ] {
            assert_eq!((start(period, old, now), end(period, now)), (at(begins), Some(at(ends))), "{period:?}");
        }
        assert_eq!((start(CapPeriod::Total, old, now), end(CapPeriod::Total, now)), (old, None));
    }

    #[test]
    fn money_3_4_the_first_period_begins_with_the_key() {
        let made = "2026-12-23T05:00:00Z";
        let key = span(CapPeriod::Month, made, made, None);
        let now = key.at(at("2026-12-23T07:00:00Z"));
        assert_eq!((now.window, now.is_new), (at(made), false));
        let next = key.at(at("2027-01-01T00:00:00Z"));
        assert_eq!((next.window, next.is_new), (at("2026-12-31T17:00:00Z"), true));
    }

    #[test]
    fn money_3_4_for_a_key_time_never_runs_backwards() {
        let used = "2026-12-23T07:00:00Z";
        let key = span(CapPeriod::Total, "2026-12-20T00:00:00Z", "2026-12-20T00:00:00Z", Some(used));
        assert_eq!(key.at(at("2026-12-23T09:00:00Z")).at, at("2026-12-23T09:00:00Z"));
        assert_eq!(key.at(at("2026-12-23T06:00:00Z")).at, at(used));
        // By at most one day: at the edge it is still believed.
        assert_eq!(key.at(at("2026-12-22T07:00:00Z")).at, at(used));
        let wrong = key.at(at("2026-12-22T06:59:59Z"));
        assert_eq!((wrong.at, wrong.was_ahead), (at("2026-12-22T06:59:59Z"), true));
    }

    #[test]
    fn money_3_4_a_period_is_never_started_twice_when_the_clock_goes_back() {
        let today = "2026-12-23T17:00:00Z";
        let yesterday = span(CapPeriod::Day, OLD, "2026-12-22T17:00:00Z", None);
        assert_eq!(yesterday.at(at(today)).window, at(today));
        assert!(yesterday.at(at(today)).is_new);
        let key = span(CapPeriod::Day, OLD, today, None);
        for now in ["2026-12-23T16:59:59Z", "2026-12-23T17:00:01Z"] {
            let moment = key.at(at(now));
            assert!(!moment.is_new && !moment.was_ahead && moment.window == at(today), "{now}");
            assert!(key.contains(moment.at), "what is reserved now counts in the period that has begun");
        }
        assert!(!span(CapPeriod::Total, OLD, OLD, None).at(at(today)).is_new);
    }

    #[test]
    fn money_3_4_a_time_more_than_a_day_ahead_is_not_believed() {
        let (now, today) = (at("2026-12-23T07:00:00Z"), at("2026-12-22T17:00:00Z"));
        let ahead = "2027-02-01T07:00:00Z";
        let key = span(CapPeriod::Day, OLD, "2027-01-31T17:00:00Z", Some(ahead));
        assert_eq!(key.at(now), Moment { at: now, window: today, is_new: true, was_ahead: true });
        // The month of the wrong time began only an hour from now, but it is not this month.
        let month = span(CapPeriod::Month, OLD, "2026-12-31T17:00:00Z", Some("2027-01-02T07:00:00Z"));
        let eve = at("2026-12-31T16:00:00Z");
        let moment = month.at(eve);
        assert_eq!((moment.at, moment.window, moment.is_new), (eve, at("2026-11-30T17:00:00Z"), true));
        // A key that was made at the wrong time: a daily one lives in the present, the period of a total one is the key.
        let made = span(CapPeriod::Day, ahead, ahead, None);
        assert_eq!(made.at(now), Moment { at: now, window: today, is_new: true, was_ahead: true });
        let total = Span { period: CapPeriod::Total, ..made };
        assert_eq!(total.at(now), Moment { at: at(ahead), window: at(ahead), is_new: false, was_ahead: false });
        assert!(total.contains(at(ahead)) && total.contains(now));
    }

    #[test]
    fn money_3_4_a_period_ends_where_the_next_one_begins() {
        let key = span(CapPeriod::Day, OLD, "2026-12-22T17:00:00Z", None);
        assert!(key.contains(at("2026-12-22T17:00:00Z")) && key.contains(at("2026-12-23T16:59:59.999Z")));
        assert!(!key.contains(at("2026-12-22T16:59:59.999Z")) && !key.contains(at("2026-12-23T17:00:00Z")));
    }
}
