use std::fmt;

use jiff::tz::TimeZone;

use crate::Ms;

/// The time zone an account reads its times in.
///
/// Totals are kept per UTC hour, so only zones whose offset is a whole number of hours can be chosen.
#[derive(Clone)]
pub struct Zone {
    name: String,
    tz: TimeZone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ZoneError {
    #[error("this time zone is not known")]
    Unknown,
    #[error("only time zones with a whole-hour offset can be chosen")]
    NotWholeHours,
}

/// A moment as a wall clock shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i16,
    pub month: i8,
    pub day: i8,
    pub hour: i8,
    pub minute: i8,
    pub second: i8,
    pub weekday: Weekday,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    pub const fn long(self) -> &'static str {
        match self {
            Self::Monday => "Monday",
            Self::Tuesday => "Tuesday",
            Self::Wednesday => "Wednesday",
            Self::Thursday => "Thursday",
            Self::Friday => "Friday",
            Self::Saturday => "Saturday",
            Self::Sunday => "Sunday",
        }
    }

    pub const fn short(self) -> &'static str {
        match self {
            Self::Monday => "Mon",
            Self::Tuesday => "Tue",
            Self::Wednesday => "Wed",
            Self::Thursday => "Thu",
            Self::Friday => "Fri",
            Self::Saturday => "Sat",
            Self::Sunday => "Sun",
        }
    }
}

/// `December` for 12.
pub const fn month_name(month: i8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        _ => "December",
    }
}

impl Zone {
    pub fn jakarta() -> Self {
        Self::parse("Asia/Jakarta")
            .unwrap_or_else(|_| Self { name: "Asia/Jakarta".to_owned(), tz: TimeZone::fixed(jiff::tz::offset(7)) })
    }

    pub fn parse(name: &str) -> Result<Self, ZoneError> {
        let tz = TimeZone::get(name).map_err(|_| ZoneError::Unknown)?;
        if !whole_hours(&tz) {
            return Err(ZoneError::NotWholeHours);
        }
        Ok(Self { name: tz.iana_name().unwrap_or(name).to_owned(), tz })
    }

    /// Every zone a customer can choose, by name.
    pub fn choices() -> Vec<String> {
        let mut names: Vec<String> = jiff::tz::db()
            .available()
            .map(|name| name.to_string())
            .filter(|name| name.contains('/') && !name.starts_with("Etc/") && !name.starts_with("SystemV/"))
            .filter(|name| Self::parse(name).is_ok())
            .collect();
        names.sort_unstable();
        names
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn civil(&self, at: Ms) -> Civil {
        let local = timestamp(at).to_zoned_datetime(self.tz.clone());
        Civil {
            year: local.year(),
            month: local.month(),
            day: local.day(),
            hour: local.hour(),
            minute: local.minute(),
            second: local.second(),
            weekday: match local.weekday() {
                jiff::civil::Weekday::Monday => Weekday::Monday,
                jiff::civil::Weekday::Tuesday => Weekday::Tuesday,
                jiff::civil::Weekday::Wednesday => Weekday::Wednesday,
                jiff::civil::Weekday::Thursday => Weekday::Thursday,
                jiff::civil::Weekday::Friday => Weekday::Friday,
                jiff::civil::Weekday::Saturday => Weekday::Saturday,
                jiff::civil::Weekday::Sunday => Weekday::Sunday,
            },
        }
    }

    /// The first moment of the day that contains `at`.
    pub fn day_start(&self, at: Ms) -> Ms {
        let local = timestamp(at).to_zoned_datetime(self.tz.clone());
        local.start_of_day().map_or(at, |t| Ms::new(t.timestamp().as_millisecond()))
    }

    /// The first moment of the day `days` after (or, when negative, before) the day that contains `at`.
    pub fn day_start_plus(&self, at: Ms, days: i32) -> Ms {
        let local = timestamp(at).to_zoned_datetime(self.tz.clone());
        jiff::Span::new()
            .try_days(days)
            .and_then(|span| local.date().checked_add(span))
            .and_then(|date| date.to_zoned_datetime(self.tz.clone()))
            .and_then(|day| day.start_of_day())
            .map_or(at, |t| Ms::new(t.timestamp().as_millisecond()))
    }

    /// `WIB`, `WITA`, `WIT`, `CET` …, or `UTC+8` where the zone has no short name.
    pub fn label(&self, at: Ms) -> String {
        let info = self.tz.to_offset_info(timestamp(at));
        let short = info.abbreviation();
        if short.chars().all(|c| c.is_ascii_alphabetic()) {
            return short.to_owned();
        }
        let hours = info.offset().seconds() / 3_600;
        if hours == 0 { "UTC".to_owned() } else { format!("UTC{hours:+}") }
    }
}

impl fmt::Debug for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Zone({})", self.name)
    }
}

impl PartialEq for Zone {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

fn timestamp(at: Ms) -> jiff::Timestamp {
    jiff::Timestamp::from_millisecond(at.get()).unwrap_or(jiff::Timestamp::UNIX_EPOCH)
}

/// Looks at winter and summer of the years the program will see.
fn whole_hours(tz: &TimeZone) -> bool {
    const HALF_YEAR: i64 = 15_778_800;
    const START_2025: i64 = 1_735_689_600;
    (0..30).all(|n| {
        jiff::Timestamp::from_second(START_2025 + n * HALF_YEAR).is_ok_and(|t| tz.to_offset(t).seconds() % 3_600 == 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn a_moment_as_people_in_jakarta_see_it() {
        let shown = Zone::jakarta().civil(at("2026-12-23T17:04:05Z"));
        assert_eq!((shown.year, shown.month, shown.day, shown.hour, shown.minute), (2026, 12, 24, 0, 4));
        assert_eq!(
            (shown.weekday, shown.weekday.short(), month_name(shown.month)),
            (Weekday::Thursday, "Thu", "December")
        );
        assert_eq!(Zone::jakarta().label(at("2026-12-23T17:04:05Z")), "WIB");
        assert_eq!(Zone::parse("Asia/Makassar").unwrap().label(at("2026-12-23T17:04:05Z")), "WITA");
        assert_eq!(Zone::parse("Asia/Singapore").unwrap().label(at("2026-12-23T17:04:05Z")), "UTC+8");
    }

    #[test]
    fn half_hour_zones_and_nonsense_are_refused() {
        assert_eq!(Zone::parse("Asia/Kolkata").unwrap_err(), ZoneError::NotWholeHours);
        assert_eq!(Zone::parse("Australia/Lord_Howe").unwrap_err(), ZoneError::NotWholeHours);
        assert_eq!(Zone::parse("Mars/Olympus").unwrap_err(), ZoneError::Unknown);
        assert_eq!(Zone::parse("../../etc/passwd").unwrap_err(), ZoneError::Unknown);
        assert_eq!(Zone::parse("").unwrap_err(), ZoneError::Unknown);
    }

    #[test]
    fn days_with_summer_time_begin_at_their_own_midnight() {
        let berlin = Zone::parse("Europe/Berlin").unwrap();
        // 28 March 2027 has 23 hours there.
        let noon = at("2027-03-28T10:00:00Z");
        assert_eq!(berlin.day_start(noon), at("2027-03-27T23:00:00Z"));
        assert_eq!(berlin.day_start_plus(noon, 1), at("2027-03-28T22:00:00Z"));
        assert_eq!(berlin.day_start_plus(noon, -1), at("2027-03-26T23:00:00Z"));
    }

    #[test]
    fn jakarta_days_agree_with_the_cap_calendar() {
        let zone = Zone::jakarta();
        for hour in 0..200 {
            let moment = Ms::new(1_798_009_200_000 + hour * 3_600_000 + 7);
            assert_eq!(zone.day_start(moment), crate::wib::day_start(moment));
        }
    }

    #[test]
    fn the_list_of_choices_has_the_three_indonesian_zones() {
        let choices = Zone::choices();
        for name in ["Asia/Jakarta", "Asia/Makassar", "Asia/Jayapura", "Europe/Berlin"] {
            assert!(choices.iter().any(|c| c == name), "{name}");
        }
        assert!(!choices.iter().any(|c| c == "Asia/Kolkata"));
        assert!(choices.len() > 300);
    }
}
