use serde::{Deserialize, Serialize};

/// Language of the few words that belong to the picture itself: day names, "Today", "Other keys".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Id,
}

/// A calendar day in the account's time zone, counted from 1 January 1970. This crate never asks which day it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Day(pub i32);

const WEEK_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const WEEK_ID: [&str; 7] = ["Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu", "Minggu"];
const YEAR_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const YEAR_ID: [&str; 12] = [
    "Januari",
    "Februari",
    "Maret",
    "April",
    "Mei",
    "Juni",
    "Juli",
    "Agustus",
    "September",
    "Oktober",
    "November",
    "Desember",
];

impl Day {
    /// From a date of the Gregorian calendar; `month` and `day` start at 1.
    pub fn from_ymd(year: i32, month: u32, day: u32) -> Self {
        // Days are counted in "eras" of 400 years that start on 1 March, so leap days fall at the end of a year.
        let year = i64::from(year) - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let of_era = year.rem_euclid(400);
        let of_year = (153 * ((i64::from(month) + 9) % 12) + 2) / 5 + i64::from(day) - 1;
        let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
        Self(i32::try_from(days).unwrap_or(i32::MAX))
    }

    /// Year, month and day; month and day start at 1.
    pub fn ymd(self) -> (i32, u32, u32) {
        let days = i64::from(self.0) + 719_468;
        let era = days.div_euclid(146_097);
        let of_era = days.rem_euclid(146_097);
        let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let shifted = (5 * of_year + 2) / 153;
        let day = of_year - (153 * shifted + 2) / 5 + 1;
        let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
        let year = year + era * 400 + i64::from(month <= 2);
        (i32::try_from(year).unwrap_or(i32::MAX), u32::try_from(month).unwrap_or(1), u32::try_from(day).unwrap_or(1))
    }

    #[must_use]
    pub fn plus(self, days: i32) -> Self {
        Self(self.0.saturating_add(days))
    }

    /// Days from `earlier` to this one.
    pub fn since(self, earlier: Self) -> i32 {
        self.0.saturating_sub(earlier.0)
    }

    /// `2026-12-19`, for addresses and data attributes.
    pub fn iso(self) -> String {
        let (year, month, day) = self.ymd();
        format!("{year:04}-{month:02}-{day:02}")
    }

    /// `Sat 19`
    pub fn short(self, lang: Lang) -> String {
        format!("{} {}", self.week_name(lang).get(..3).unwrap_or_default(), self.ymd().2)
    }

    /// `19 Dec`
    pub fn date(self, lang: Lang) -> String {
        format!("{} {}", self.ymd().2, self.month_name(lang).get(..3).unwrap_or_default())
    }

    /// `Wednesday 30 December`
    pub fn long(self, lang: Lang) -> String {
        format!("{} {} {}", self.week_name(lang), self.ymd().2, self.month_name(lang))
    }

    fn week_name(self, lang: Lang) -> &'static str {
        // 1 January 1970 was a Thursday.
        let index = usize::try_from((i64::from(self.0) + 3).rem_euclid(7)).unwrap_or(0);
        let names = if lang == Lang::En { &WEEK_EN } else { &WEEK_ID };
        names.get(index).copied().unwrap_or_default()
    }

    fn month_name(self, lang: Lang) -> &'static str {
        let index = usize::try_from(self.ymd().1).unwrap_or(1).saturating_sub(1);
        let names = if lang == Lang::En { &YEAR_EN } else { &YEAR_ID };
        names.get(index).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn known_days() {
        assert_eq!(Day::from_ymd(1970, 1, 1), Day(0));
        assert_eq!(Day::from_ymd(2000, 3, 1), Day(11_017));
        let day = Day::from_ymd(2026, 12, 30);
        assert_eq!(day.long(Lang::En), "Wednesday 30 December");
        assert_eq!(day.long(Lang::Id), "Rabu 30 Desember");
        assert_eq!(day.short(Lang::Id), "Rab 30");
        assert_eq!(day.iso(), "2026-12-30");
        assert_eq!(day.plus(3).date(Lang::En), "2 Jan");
        assert_eq!(Day::from_ymd(2028, 2, 29).plus(1).ymd(), (2028, 3, 1));
    }

    proptest! {
        #[test]
        fn there_and_back(day in -800_000i32..3_000_000) {
            let (y, m, d) = Day(day).ymd();
            prop_assert_eq!(Day::from_ymd(y, m, d), Day(day));
            prop_assert!((1..=12).contains(&m) && (1..=31).contains(&d));
        }

        #[test]
        fn any_day_has_a_name(day in any::<i32>()) {
            prop_assert!(!Day(day).long(Lang::En).is_empty());
        }
    }
}
