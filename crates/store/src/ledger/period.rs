use blance_common::{Ms, wib};
use blance_shapes::CapPeriod;

/// The time as a key sees it: the clock, but never earlier than its last request or its own beginning.
///
/// When the clock is set back over midnight, a request that is counted in today must not be followed by one of yesterday:
/// today would begin twice, and what was spent in it would be forgotten. So for a key time stands still until the clock
/// has caught up.
pub(super) fn moment(now: Ms, created_at: Ms, last_used_at: Option<Ms>) -> Ms {
    now.max(created_at).max(last_used_at.unwrap_or(created_at))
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

/// The new beginning when the period that began at `since` is over. Strictly later, never "different": a clock that was
/// set back over midnight must not hand out the same day twice.
pub(super) fn due(period: CapPeriod, created_at: Ms, since: Ms, now: Ms) -> Option<Ms> {
    let start = start(period, created_at, now);
    (period != CapPeriod::Total && start > since).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn money_3_4_periods_begin_at_midnight_in_jakarta() {
        let now = at("2026-12-23T07:00:00Z"); // Wednesday, 14:00 WIB
        let old = at("2026-01-01T00:00:00Z");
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
        let (now, made) = (at("2026-12-23T07:00:00Z"), at("2026-12-23T05:00:00Z"));
        assert_eq!(start(CapPeriod::Month, made, now), made);
        assert_eq!(due(CapPeriod::Month, made, made, now), None);
        assert_eq!(due(CapPeriod::Month, made, made, at("2027-01-01T00:00:00Z")), Some(at("2026-12-31T17:00:00Z")));
    }

    #[test]
    fn money_3_4_for_a_key_time_never_runs_backwards() {
        let (made, used) = (Ms::new(100), Some(Ms::new(500)));
        assert_eq!(moment(Ms::new(700), made, used), Ms::new(700));
        assert_eq!(moment(Ms::new(300), made, used), Ms::new(500));
        assert_eq!(moment(Ms::new(50), made, None), made);
    }

    #[test]
    fn money_3_4_a_period_is_never_started_twice_when_the_clock_goes_back() {
        let made = at("2026-01-01T00:00:00Z");
        let today = at("2026-12-23T17:00:00Z");
        assert_eq!(due(CapPeriod::Day, made, at("2026-12-22T17:00:00Z"), today), Some(today));
        assert_eq!(due(CapPeriod::Day, made, today, at("2026-12-23T16:59:59Z")), None);
        assert_eq!(due(CapPeriod::Day, made, today, at("2026-12-23T17:00:01Z")), None);
        assert_eq!(due(CapPeriod::Total, made, made, today), None);
    }
}
