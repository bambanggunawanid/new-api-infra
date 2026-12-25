use blance_common::{Ms, Zone};
use blance_tiles::{Day, Lang};

/// The calendar day of a moment in the account's zone.
pub fn day_of(at: Ms, zone: &Zone) -> Day {
    let c = zone.civil(at);
    Day::from_ymd(i32::from(c.year), u32::from(c.month.unsigned_abs()), u32::from(c.day.unsigned_abs()))
}

/// `16:54`
pub fn clock(at: Ms, zone: &Zone) -> String {
    let c = zone.civil(at);
    format!("{:02}:{:02}", c.hour, c.minute)
}

/// When something was, as short as it can be said: `16:54`, `Yesterday`, `Mon 21`, `3 Dec`, `3 Dec 2025`.
pub fn moment(at: Ms, now: Ms, zone: &Zone, lang: Lang) -> String {
    let (day, today) = (day_of(at, zone), day_of(now, zone));
    match today.since(day) {
        ..=0 => clock(at, zone),
        1 => if lang == Lang::En { "Yesterday" } else { "Kemarin" }.to_owned(),
        2..=6 => day.short(lang),
        _ if day.ymd().0 == today.ymd().0 => day.date(lang),
        _ => format!("{} {}", day.date(lang), day.ymd().0),
    }
}

/// Minutes and seconds that are left: `9:41`.
pub fn until(end: Ms, now: Ms) -> String {
    let left = end.since(now).as_secs();
    format!("{}:{:02}", left / 60, left % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Ms {
        Ms::parse(text).unwrap()
    }

    #[test]
    fn a_moment_is_said_as_short_as_possible() {
        let zone = Zone::jakarta();
        let now = at("2026-12-23T09:54:00Z");
        let say = |t: &str| moment(at(t), now, &zone, Lang::En);
        assert_eq!(say("2026-12-23T02:05:00Z"), "09:05");
        // 23:30 UTC on the 21st is already the 22nd in Jakarta.
        assert_eq!(say("2026-12-21T23:30:00Z"), "Yesterday");
        assert_eq!(say("2026-12-21T05:00:00Z"), "Mon 21");
        assert_eq!(say("2026-12-03T05:00:00Z"), "3 Dec");
        assert_eq!(say("2025-12-03T05:00:00Z"), "3 Dec 2025");
        assert_eq!(moment(at("2026-12-21T05:00:00Z"), now, &zone, Lang::Id), "Sen 21");
        // A clock that is a little behind must not say anything odd.
        assert_eq!(say("2026-12-23T10:00:00Z"), "17:00");
    }

    #[test]
    fn time_left_has_two_digits_for_seconds() {
        assert_eq!(until(at("2026-12-23T10:00:00Z"), at("2026-12-23T09:50:55Z")), "9:05");
        assert_eq!(until(at("2026-12-23T09:00:00Z"), at("2026-12-23T09:50:55Z")), "0:00");
    }
}
