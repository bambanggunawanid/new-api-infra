//! Days, weeks and months in Jakarta (UTC+7, no summer time). Caps start again at these moments.

use crate::Ms;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const OFFSET: i64 = 7 * HOUR;

/// 00:00 WIB of the day that contains `at`.
pub fn day_start(at: Ms) -> Ms {
    Ms::new(day_number(at) * DAY - OFFSET)
}

pub fn next_day(at: Ms) -> Ms {
    Ms::new((day_number(at) + 1) * DAY - OFFSET)
}

/// 00:00 WIB of the Monday of that week.
pub fn week_start(at: Ms) -> Ms {
    // Day 0 is Thursday 1 January 1970, so Monday is three days earlier.
    let day = day_number(at);
    Ms::new((day - (day + 3).rem_euclid(7)) * DAY - OFFSET)
}

pub fn next_week(at: Ms) -> Ms {
    Ms::new(week_start(at).get() + 7 * DAY)
}

/// 00:00 WIB of the first day of that month.
pub fn month_start(at: Ms) -> Ms {
    let (year, month, _) = date(at);
    Ms::new(days_from_date(year, month, 1) * DAY - OFFSET)
}

pub fn next_month(at: Ms) -> Ms {
    let (year, month, _) = date(at);
    let (year, month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    Ms::new(days_from_date(year, month, 1) * DAY - OFFSET)
}

/// The date in Jakarta as year, month, day.
pub fn date(at: Ms) -> (i64, i64, i64) {
    // Howard Hinnant's civil_from_days: years begin in March, so the leap day is the last day of a year.
    let z = day_number(at) + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn day_number(at: Ms) -> i64 {
    (at.get() + OFFSET).div_euclid(DAY)
}

fn days_from_date(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn the_day_changes_at_midnight_in_jakarta() {
        assert_eq!(day_start(at("2026-12-23T16:59:59.999Z")), at("2026-12-22T17:00:00Z"));
        assert_eq!(day_start(at("2026-12-23T17:00:00Z")), at("2026-12-23T17:00:00Z"));
        assert_eq!(next_day(at("2026-12-23T16:59:59.999Z")), at("2026-12-23T17:00:00Z"));
    }

    #[test]
    fn weeks_begin_on_monday() {
        // 23 December 2026 is a Wednesday.
        assert_eq!(week_start(at("2026-12-23T07:00:00Z")), at("2026-12-20T17:00:00Z"));
        assert_eq!(week_start(at("2026-12-20T16:59:59Z")), at("2026-12-13T17:00:00Z"));
        assert_eq!(next_week(at("2026-12-23T07:00:00Z")), at("2026-12-27T17:00:00Z"));
    }

    #[test]
    fn months_and_years_turn_over() {
        assert_eq!(month_start(at("2026-12-31T16:59:59Z")), at("2026-11-30T17:00:00Z"));
        assert_eq!(next_month(at("2026-12-31T16:59:59Z")), at("2026-12-31T17:00:00Z"));
        assert_eq!(month_start(at("2028-02-29T10:00:00Z")), at("2028-01-31T17:00:00Z"));
        assert_eq!(next_month(at("2028-02-29T10:00:00Z")), at("2028-02-29T17:00:00Z"));
        assert_eq!(date(at("2028-02-28T17:00:00Z")), (2028, 2, 29));
    }

    proptest! {
        /// The arithmetic agrees with the time zone database for every moment from 1970 to 2100.
        #[test]
        fn agrees_with_the_time_zone_database(ms in 0i64..4_102_444_800_000) {
            let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(7));
            let local = jiff::Timestamp::from_millisecond(ms).unwrap().to_zoned_datetime(zone);
            let start = local.start_of_day().unwrap();
            prop_assert_eq!(day_start(Ms::new(ms)).get(), start.timestamp().as_millisecond());
            let (y, m, d) = date(Ms::new(ms));
            prop_assert_eq!((y, m, d), (i64::from(local.year()), i64::from(local.month()), i64::from(local.day())));
            let first = local.first_of_month().unwrap().start_of_day().unwrap();
            prop_assert_eq!(month_start(Ms::new(ms)).get(), first.timestamp().as_millisecond());
        }

        #[test]
        fn a_period_contains_its_moment(ms in 0i64..4_102_444_800_000) {
            let now = Ms::new(ms);
            for (start, next) in [
                (day_start(now), next_day(now)),
                (week_start(now), next_week(now)),
                (month_start(now), next_month(now)),
            ] {
                prop_assert!(start <= now && now < next);
            }
        }
    }
}
