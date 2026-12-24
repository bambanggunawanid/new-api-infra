//! Times in the zone of the account. The moment "now" and the zone come from `page`, so a page never asks a clock.

use blance_common::{Civil, Ms, Zone, month_name};
use blance_money::text;
use blance_tiles::Day;
use minijinja::{Environment, Error, State};

use crate::error::wrong;
use crate::filters::nb;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_filter("time", |state: &mut State, at: &str| Ok::<_, Error>(clock_time(&Here::of(state)?.civil(at)?)));
    env.add_filter("clock", |state: &mut State, at: &str| {
        let t = Here::of(state)?.civil(at)?;
        Ok::<_, Error>(format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second))
    });
    env.add_filter("day", |state: &mut State, at: &str| Ok::<_, Error>(short_day(&Here::of(state)?.civil(at)?)));
    env.add_filter("weekday", |state: &mut State, at: &str| {
        let t = Here::of(state)?.civil(at)?;
        Ok::<_, Error>(nb(&format!("{} {}", t.weekday.short(), t.day)))
    });
    env.add_filter("day_number", |state: &mut State, at: &str| Ok::<_, Error>(Here::of(state)?.civil(at)?.day));
    env.add_filter("day_long", |state: &mut State, at: &str| {
        let t = Here::of(state)?.civil(at)?;
        Ok::<_, Error>(format!("{} {}\u{a0}{}", t.weekday.long(), t.day, month_name(t.month)))
    });
    env.add_filter("date", |state: &mut State, at: &str| Ok::<_, Error>(full_date(&Here::of(state)?.civil(at)?)));
    // The day before this moment ends something: a key that works until the end of the 31st stops at 00:00 on the 1st.
    env.add_filter("last_day", |state: &mut State, at: &str| {
        let here = Here::of(state)?;
        Ok::<_, Error>(full_date(&here.zone.civil(Ms::new(parse(at)?.get() - 1))))
    });
    // In attributes for scripts and readers: whole seconds are enough, and a page has many of them.
    env.add_filter("iso", |at: &str| {
        Ok::<_, Error>(format!("{}Z", parse(at)?.rfc3339().get(..19).unwrap_or_default()))
    });
    env.add_filter("day_head", |state: &mut State, at: &str| {
        let here = Here::of(state)?;
        let day = short_day(&here.civil(at)?);
        Ok::<_, Error>(match here.days_ago(at)? {
            0 => format!("Today, {day}"),
            1 => format!("Yesterday, {day}"),
            _ => day,
        })
    });
    env.add_filter("is_today", |state: &mut State, at: &str| Here::of(state)?.days_ago(at).map(|days| days == 0));
    env.add_filter("day_word", |state: &mut State, at: &str| {
        let here = Here::of(state)?;
        let t = here.civil(at)?;
        Ok::<_, Error>(match here.days_ago(at)? {
            0 => "today".to_owned(),
            1 => "yesterday".to_owned(),
            _ => nb(&format!("{} {}", t.day, month_name(t.month).get(..3).unwrap_or_default())),
        })
    });
    env.add_filter("when", |state: &mut State, at: &str| Here::of(state)?.moment(at, Style::Table));
    env.add_filter("at", |state: &mut State, at: &str| Here::of(state)?.moment(at, Style::Sentence));
    env.add_filter("on", |state: &mut State, at: &str| Here::of(state)?.moment(at, Style::Day));
    env.add_filter("ago", |state: &mut State, at: &str| {
        let here = Here::of(state)?;
        let seconds = here.now.since(parse(at)?).as_secs();
        Ok::<_, Error>(match seconds {
            0 => "just now".to_owned(),
            s @ 1..60 => nb(&format!("{s} s ago")),
            s @ 60..3_600 => nb(&format!("{} min ago", s / 60)),
            s @ 3_600..86_400 => nb(&format!("{} h ago", s / 3_600)),
            _ => here.moment(at, Style::Day)?,
        })
    });
    env.add_filter("left_until", |state: &mut State, at: &str| {
        let left = parse(at)?.since(Here::of(state)?.now).as_secs();
        let millis = |s: u64| i64::try_from(s).unwrap_or(0).saturating_mul(1_000);
        // Whole minutes while there are many of them; the seconds matter only at the end.
        Ok::<_, Error>(nb(&text::duration(millis(if left >= 300 { left / 60 * 60 } else { left }))))
    });
    env.add_filter("lasts", |state: &mut State, date: &str| {
        // `2026-12-30`, a day of the account without a time.
        let day = calendar_day(date)?;
        let _ = Here::of(state)?;
        Ok::<_, Error>(keep_dates(&day.long(blance_tiles::Lang::En)))
    });
    env.add_filter("short_date", |date: &str| {
        let day = calendar_day(date)?;
        Ok::<_, Error>(nb(&format!("{} {}", day.short(blance_tiles::Lang::En), month_name_short(day))))
    });
    // "today" or "on Tue 29 Dec": a day that lies ahead, for sentences such as "it stops …".
    env.add_filter("on_date", |state: &mut State, date: &str| {
        let day = calendar_day(date)?;
        let here = Here::of(state)?;
        if day.0 == day_number(&here.zone.civil(here.now)) {
            return Ok("today".to_owned());
        }
        Ok::<_, Error>(
            nb(&format!("on {} {}", day.short(blance_tiles::Lang::En), month_name_short(day)))
                .replacen('\u{a0}', " ", 1),
        )
    });
    // "today" or "Tue 29 Dec", for "since …" and "until …".
    env.add_filter("day_or_today", |state: &mut State, at: &str| {
        let here = Here::of(state)?;
        Ok::<_, Error>(if here.days_ago(at)? == 0 { "today".to_owned() } else { short_day(&here.civil(at)?) })
    });
    // Caps start again at midnight in Jakarta, wherever the account is: "Mon 28 Dec".
    env.add_filter("wib_day", |at: &str| Ok::<_, Error>(short_day(&Zone::jakarta().civil(parse(at)?))));
    env.add_function("zone_label", |state: &mut State| {
        let here = Here::of(state)?;
        Ok::<_, Error>(here.zone.label(here.now))
    });
}

/// Puts a no-break space between a number and the month after it, so `30 December` stays together.
pub(crate) fn keep_dates(sentence: &str) -> String {
    let mut out = String::with_capacity(sentence.len() + 4);
    let mut chars = sentence.chars().peekable();
    let mut digit = false;
    while let Some(c) = chars.next() {
        let month = digit && c == ' ' && chars.peek().is_some_and(|next| next.is_uppercase());
        out.push(if month { '\u{a0}' } else { c });
        digit = c.is_ascii_digit();
    }
    out
}

fn calendar_day(date: &str) -> Result<Day, Error> {
    let mut parts = date.splitn(3, '-').map(str::parse::<i32>);
    let mut next = || parts.next().and_then(Result::ok);
    match (next(), next().and_then(|m| u32::try_from(m).ok()), next().and_then(|d| u32::try_from(d).ok())) {
        (Some(y), Some(m @ 1..=12), Some(d @ 1..=31)) => Ok(Day::from_ymd(y, m, d)),
        _ => Err(wrong(format!("{date:?} is not a date such as 2026-12-30"))),
    }
}

fn month_name_short(day: Day) -> &'static str {
    i8::try_from(day.ymd().1).ok().map_or("", |m| month_name(m)).get(..3).unwrap_or_default()
}

fn parse(at: &str) -> Result<Ms, Error> {
    Ms::parse(at).ok_or_else(|| wrong(format!("{at:?} is not a time such as 2026-12-23T07:43:52Z")))
}

fn clock_time(t: &Civil) -> String {
    format!("{:02}:{:02}", t.hour, t.minute)
}

fn short_day(t: &Civil) -> String {
    nb(&format!("{} {} {}", t.weekday.short(), t.day, month_name(t.month).get(..3).unwrap_or_default()))
}

fn full_date(t: &Civil) -> String {
    nb(&format!("{} {} {}", t.day, month_name(t.month).get(..3).unwrap_or_default(), t.year))
}

fn day_number(t: &Civil) -> i32 {
    Day::from_ymd(i32::from(t.year), u32::try_from(t.month).unwrap_or(1), u32::try_from(t.day).unwrap_or(1)).0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// `yesterday 21:40`
    Table,
    /// `yesterday at 21:40`, `on 17 Dec at 09:12`
    Sentence,
    /// `yesterday`, `on 17 Dec`
    Day,
}

/// Now, and where the reader is. Read from `page` once per page.
#[derive(Clone)]
pub(crate) struct Here {
    now: Ms,
    zone: Zone,
}

impl Here {
    pub(crate) fn of(state: &mut State) -> Result<Self, Error> {
        if let Some(here) = state.get_extension::<Self>() {
            return Ok(here.clone());
        }
        let page = state.lookup("page").ok_or_else(|| wrong("dates need `page.now` and `page.zone`"))?;
        let text = |name: &str| page.get_attr(name).ok().and_then(|v| v.as_str().map(str::to_owned));
        let now = parse(&text("now").ok_or_else(|| wrong("`page.now` is missing"))?)?;
        let zone = text("zone").ok_or_else(|| wrong("`page.zone` is missing"))?;
        let zone = Zone::parse(&zone).map_err(|error| wrong(error.to_string()))?;
        Ok(state.get_or_insert_extension_with(|| Self { now, zone }).clone())
    }

    /// The midnights from `from` to `to` with the names of the days that begin there.
    pub(crate) fn days(&self, from: Ms, to: Ms) -> Vec<(Ms, String)> {
        let today = self.zone.day_start(self.now);
        let days = (0..=62).map(|n| self.zone.day_start_plus(from, n)).take_while(|day| *day < to);
        days.map(|day| {
            let t = self.zone.civil(day);
            (day, if day == today { "Today".to_owned() } else { nb(&format!("{} {}", t.weekday.short(), t.day)) })
        })
        .collect()
    }

    /// How much of today is over, and the time of day.
    pub(crate) fn now_of_day(&self) -> (f64, String) {
        let past = self.now.get() - self.zone.day_start(self.now).get();
        (past as f64 / 86_400_000.0, clock_time(&self.zone.civil(self.now)))
    }

    fn civil(&self, at: &str) -> Result<Civil, Error> {
        parse(at).map(|at| self.zone.civil(at))
    }

    /// Calendar days between `at` and now: 0 is today, 1 yesterday, negative in the future.
    fn days_ago(&self, at: &str) -> Result<i32, Error> {
        Ok(day_number(&self.zone.civil(self.now)) - day_number(&self.civil(at)?))
    }

    fn moment(&self, at: &str, style: Style) -> Result<String, Error> {
        let (t, now) = (self.civil(at)?, self.zone.civil(self.now));
        let time = clock_time(&t);
        let day = match self.days_ago(at)? {
            0 => "today".to_owned(),
            1 => "yesterday".to_owned(),
            -1 => "tomorrow".to_owned(),
            _ => {
                let month = month_name(t.month).get(..3).unwrap_or_default();
                let year =
                    if t.year == now.year || style != Style::Day { String::new() } else { format!(" {}", t.year) };
                let on = if style == Style::Table { "" } else { "on " };
                format!("{on}{}\u{a0}{month}{year}", t.day)
            }
        };
        Ok(match style {
            Style::Table if t.year != now.year => full_date(&t),
            Style::Table => format!("{day} {time}"),
            Style::Sentence if t.year != now.year => format!("on {}", full_date(&t)),
            Style::Sentence => format!("{day} at {time}"),
            Style::Day => day,
        })
    }
}

#[cfg(test)]
mod tests {
    use minijinja::{context, value::Value};

    use super::*;

    fn shown(filter: &str, at: &str) -> String {
        let mut env = Environment::new();
        register(&mut env);
        let page = context! { now => "2026-12-23T16:54:30+07:00", zone => "Asia/Jakarta" };
        let template = format!("{{{{ {} }}}}", if filter.is_empty() { at.to_owned() } else { format!("at|{filter}") });
        env.render_str(&template, context! { page, at => Value::from(at) }).unwrap().replace('\u{a0}', " ")
    }

    #[test]
    fn par_355_moments() {
        for (filter, at, text) in [
            ("time", "2026-12-23T09:54:26Z", "16:54"),
            ("clock", "2026-12-23T09:54:26Z", "16:54:26"),
            ("day", "2026-12-23T00:00:00+07:00", "Wed 23 Dec"),
            ("weekday", "2026-12-17T00:00:00+07:00", "Thu 17"),
            ("day_long", "2026-12-30T00:00:00+07:00", "Wednesday 30 December"),
            ("date", "2026-12-12T19:47:00+07:00", "12 Dec 2026"),
            ("day_head", "2026-12-23T01:00:00+07:00", "Today, Wed 23 Dec"),
            ("day_head", "2026-12-22T23:59:59+07:00", "Yesterday, Tue 22 Dec"),
            ("day_head", "2026-12-21T12:00:00+07:00", "Mon 21 Dec"),
            ("when", "2026-12-22T21:40:08+07:00", "yesterday 21:40"),
            ("when", "2026-12-17T09:12:00+07:00", "17 Dec 09:12"),
            ("when", "2025-11-03T09:12:00+07:00", "3 Nov 2025"),
            ("at", "2026-12-22T21:40:08+07:00", "yesterday at 21:40"),
            ("at", "2026-12-23T16:35:00+07:00", "today at 16:35"),
            ("at", "2026-12-17T09:12:00+07:00", "on 17 Dec at 09:12"),
            ("at", "2025-12-17T09:12:00+07:00", "on 17 Dec 2025"),
            ("on", "2026-12-18T10:00:00+07:00", "on 18 Dec"),
            ("on", "2025-12-18T10:00:00+07:00", "on 18 Dec 2025"),
            ("ago", "2026-12-23T16:54:26+07:00", "4 s ago"),
            ("ago", "2026-12-23T16:42:26+07:00", "12 min ago"),
            ("ago", "2026-12-23T13:00:00+07:00", "3 h ago"),
            ("ago", "2026-12-21T13:00:00+07:00", "on 21 Dec"),
            ("ago", "2026-12-23T16:54:30+07:00", "just now"),
            ("left_until", "2026-12-23T17:35:50+07:00", "41 min"),
            ("left_until", "2026-12-23T16:58:40+07:00", "4 min 10 s"),
            ("left_until", "2026-12-23T16:00:00+07:00", "< 1 s"),
            ("lasts", "2027-01-03", "Sunday 3 January"),
            ("short_date", "2027-01-03", "Sun 3 Jan"),
        ] {
            assert_eq!(shown(filter, at).replace("&lt;", "<"), text, "{at}|{filter}");
        }
        assert_eq!(shown("", "zone_label()"), "WIB");
    }

    #[test]
    fn a_key_that_ends_at_midnight_works_until_the_day_before() {
        assert_eq!(shown("last_day", "2026-12-31T17:00:00Z"), "31 Dec 2026");
        assert_eq!(shown("last_day", "2026-12-31T16:59:00Z"), "31 Dec 2026");
    }

    #[test]
    fn a_day_and_its_month_stay_together() {
        assert_eq!(keep_dates("it lasts to Wednesday 30 December."), "it lasts to Wednesday 30\u{a0}December.");
        assert_eq!(keep_dates("3 running, 14 refused"), "3 running, 14 refused");
    }
}
