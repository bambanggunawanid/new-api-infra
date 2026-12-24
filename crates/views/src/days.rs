//! Days in the time zone of an account. Only whole-hour zones are offered (50-web.md 0.10), so a day always begins with an
//! hour of the hourly totals, also where clocks change.

use blance_common::{Ms, Zone};
use serde::Serialize;

pub(crate) const MINUTE: i64 = 60_000;
pub(crate) const HOUR: i64 = 60 * MINUTE;
pub(crate) const DAY: i64 = 24 * HOUR;

/// The hour in which something happened, as `usage_hours` and `refusals` count it.
pub(crate) const fn hour_of(at: Ms) -> Ms {
    Ms::new(at.get().saturating_sub(at.get().rem_euclid(HOUR)))
}

/// `2026-12-23`
pub fn date(zone: &Zone, at: Ms) -> String {
    let day = zone.civil(at);
    format!("{:04}-{:02}-{:02}", day.year, day.month, day.day)
}

/// The beginning of the day that is written `2026-12-23`.
pub fn day(zone: &Zone, text: &str) -> Option<Ms> {
    if text.len() != 10 {
        return None;
    }
    // Noon in Greenwich is the same date nearly everywhere, and one day away in the rest of the world.
    let noon = Ms::parse(&format!("{text}T12:00:00Z"))?;
    [-1, 0, 1].into_iter().map(|n| zone.day_start_plus(noon, n)).find(|start| date(zone, *start) == text)
}

/// Which days a list or a sum is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    /// So many days, today included.
    Last(u32),
    /// Everything there is.
    All,
    /// From the beginning of one day to the beginning of another, which does not belong to it.
    Between { from: Ms, to: Ms },
}

impl Period {
    /// The seven days that lists show at first (PAR-063).
    pub const WEEK: Self = Self::Last(7);
    /// The longest period that is counted in days. What is older is only in `All`.
    const MOST_DAYS: u32 = 400;

    /// Reads the words of an address: `days=7`, `days=all`, `day=2026-12-23`, or `from=` and `to=`, of which the day `to`
    /// does not belong to the period. `None`: they make no sense. Nothing at all is the last seven days.
    pub fn read(
        zone: &Zone,
        days: Option<&str>,
        day_text: Option<&str>,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Option<Self> {
        if let Some(text) = day_text {
            let from = day(zone, text)?;
            return Some(Self::Between { from, to: zone.day_start_plus(from, 1) });
        }
        match (days, from, to) {
            (None, None, None) => Some(Self::WEEK),
            (Some("all"), None, None) => Some(Self::All),
            (Some(days), None, None) => days.parse().ok().filter(|n| (1..=Self::MOST_DAYS).contains(n)).map(Self::Last),
            (None, Some(from), to) => {
                let from = day(zone, from)?;
                let to = to.map_or(Some(Ms::new(i64::MAX)), |to| day(zone, to))?;
                (from < to).then_some(Self::Between { from, to })
            }
            _ => None,
        }
    }

    /// The moments between which it lies. Nothing begins before `first`, and nothing ends after today.
    pub fn span(self, zone: &Zone, now: Ms, first: Ms) -> Span {
        let tomorrow = zone.day_start_plus(now, 1);
        let (from, to) = match self {
            Self::Last(days) => {
                let back = i32::try_from(days.clamp(1, Self::MOST_DAYS)).unwrap_or(1) - 1;
                (zone.day_start_plus(now, -back), tomorrow)
            }
            Self::All => (first, tomorrow),
            Self::Between { from, to } => (from, to.min(tomorrow)),
        };
        let from = from.max(first);
        Span { from, to: to.max(from) }
    }
}

/// From a moment to another one, which does not belong to it. Both are full hours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Span {
    pub from: Ms,
    pub to: Ms,
}

impl Span {
    pub fn contains(&self, at: Ms) -> bool {
        self.from <= at && at < self.to
    }
}

/// The days of a span, oldest first.
#[derive(Clone, Debug)]
pub(crate) struct Days {
    starts: Vec<Ms>,
}

impl Days {
    /// At most this many days: ten years, so that a wrong clock cannot fill the memory.
    const MOST: usize = 3_660;

    pub fn new(zone: &Zone, span: Span) -> Self {
        let mut starts = Vec::new();
        let mut start = zone.day_start(span.from);
        while start < span.to && starts.len() < Self::MOST {
            starts.push(start);
            start = zone.day_start_plus(start, 1);
        }
        Self { starts }
    }

    pub fn starts(&self) -> &[Ms] {
        &self.starts
    }

    /// Which day a moment belongs to. `None`: it is before the first one.
    pub fn position(&self, at: Ms) -> Option<usize> {
        self.starts.partition_point(|start| *start <= at).checked_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> Zone {
        Zone::parse(name).unwrap()
    }

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn a_date_is_read_in_every_zone() {
        for (name, start) in [
            ("Asia/Jakarta", "2026-12-22T17:00:00Z"),
            ("Pacific/Auckland", "2026-12-22T11:00:00Z"),
            ("Pacific/Honolulu", "2026-12-23T10:00:00Z"),
            ("Europe/London", "2026-12-23T00:00:00Z"),
        ] {
            assert_eq!(day(&zone(name), "2026-12-23"), Some(at(start)), "{name}");
            assert_eq!(date(&zone(name), at(start)), "2026-12-23");
        }
        for wrong in ["", "2026-13-01", "2026-02-30", "23-12-2026", "2026-12-2", "2026-12-23T1"] {
            assert_eq!(day(&Zone::jakarta(), wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_period_is_read_from_an_address() {
        let z = Zone::jakarta();
        let read = |days, day, from, to| Period::read(&z, days, day, from, to);
        let (monday, tuesday) = (at("2026-12-20T17:00:00Z"), at("2026-12-21T17:00:00Z"));
        assert_eq!(read(None, None, None, None), Some(Period::WEEK));
        assert_eq!(read(Some("30"), None, None, None), Some(Period::Last(30)));
        assert_eq!(read(Some("all"), None, None, None), Some(Period::All));
        assert_eq!(read(None, Some("2026-12-21"), None, None), Some(Period::Between { from: monday, to: tuesday }));
        let both = read(None, None, Some("2026-12-21"), Some("2026-12-22"));
        assert_eq!(both, Some(Period::Between { from: monday, to: tuesday }));
        assert!(matches!(read(None, None, Some("2026-12-21"), None), Some(Period::Between { .. })));
        for (days, day, from, to) in [
            (Some("0"), None, None, None),
            (Some("401"), None, None, None),
            (Some("seven"), None, None, None),
            (None, Some("yesterday"), None, None),
            (None, None, Some("2026-12-22"), Some("2026-12-21")),
            (None, None, None, Some("2026-12-21")),
        ] {
            assert_eq!(read(days, day, from, to), None, "{days:?} {day:?} {from:?} {to:?}");
        }
    }

    #[test]
    fn a_span_ends_with_today_and_begins_no_earlier_than_there_are_requests() {
        let (z, now) = (Zone::jakarta(), at("2026-12-23T07:00:00Z"));
        let first = at("2026-12-10T00:00:00Z");
        assert_eq!(
            Period::Last(1).span(&z, now, first),
            Span { from: at("2026-12-22T17:00:00Z"), to: at("2026-12-23T17:00:00Z") }
        );
        assert_eq!(Period::All.span(&z, now, first), Span { from: first, to: at("2026-12-23T17:00:00Z") });
        assert_eq!(Period::Last(400).span(&z, now, first).from, first);
        let future = Period::Between { from: at("2027-01-01T17:00:00Z"), to: at("2027-01-02T17:00:00Z") };
        let empty = future.span(&z, now, first);
        assert_eq!(empty.from, empty.to);
        assert!(!empty.contains(empty.from));
    }

    #[test]
    fn days_with_23_and_25_hours_keep_their_dates() {
        let z = zone("America/New_York");
        for (from, to, hours) in
            [("2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z", 23), ("2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z", 25)]
        {
            let span = Span { from: at(from), to: Ms::new(at(to).get() + 24 * HOUR) };
            let days = Days::new(&z, span);
            assert_eq!(days.starts(), [at(from), at(to)], "{hours} hours");
            assert_eq!(days.position(Ms::new(at(to).get() - 1)), Some(0));
            assert_eq!(days.position(at(to)), Some(1));
            assert_eq!(days.position(Ms::new(at(from).get() - 1)), None);
        }
    }
}
