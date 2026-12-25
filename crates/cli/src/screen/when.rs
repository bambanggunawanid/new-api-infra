//! Dates and times in the zone of the account.

use blance_common::{Civil, Ms, Zone, month_name};

/// Knows the present and the zone.
#[derive(Clone, Debug)]
pub struct When {
    pub zone: Zone,
    pub now: Ms,
}

impl When {
    /// `today 16:54`, `yesterday 09:12`, `12 Dec 09:12`, `12 Dec 2025`.
    pub fn moment(&self, at: Ms) -> String {
        let (then, now) = (self.zone.civil(at), self.zone.civil(self.now));
        let time = format!("{:02}:{:02}", then.hour, then.minute);
        let midnight = |days| self.zone.day_start_plus(self.now, days);
        if at >= midnight(0) && at < midnight(1) {
            format!("today {time}")
        } else if at >= midnight(-1) && at < midnight(0) {
            format!("yesterday {time}")
        } else if then.year == now.year {
            format!("{} {time}", day_month(&then))
        } else {
            self.date(at)
        }
    }

    /// `12 Dec 2026`
    pub fn date(&self, at: Ms) -> String {
        let day = self.zone.civil(at);
        format!("{} {}", day_month(&day), day.year)
    }

    /// `16:54:30`, for one request.
    pub fn exactly(&self, at: Ms) -> String {
        let day = self.zone.civil(at);
        format!("{}, {:02}:{:02}:{:02} {}", self.date(at), day.hour, day.minute, day.second, self.zone.label(at))
    }
}

fn day_month(day: &Civil) -> String {
    let month = month_name(day.month);
    format!("{} {}", day.day, month.get(..3).unwrap_or(month))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_355_only_today_and_yesterday_are_relative() {
        let at = |text: &str| Ms::parse(text).unwrap();
        let when = When { zone: Zone::jakarta(), now: at("2026-12-23T16:54:30+07:00") };
        assert_eq!(when.moment(at("2026-12-23T00:00:00+07:00")), "today 00:00");
        assert_eq!(when.moment(at("2026-12-22T23:59:59+07:00")), "yesterday 23:59");
        assert_eq!(when.moment(at("2026-12-12T09:12:00+07:00")), "12 Dec 09:12");
        assert_eq!(when.moment(at("2025-12-12T09:12:00+07:00")), "12 Dec 2025");
        assert_eq!(when.moment(at("2026-12-24T09:12:00+07:00")), "24 Dec 09:12");
        assert_eq!(when.exactly(at("2026-12-23T09:12:03+07:00")), "23 Dec 2026, 09:12:03 WIB");
    }
}
