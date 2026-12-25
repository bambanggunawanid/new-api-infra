use std::sync::OnceLock;
use std::time::{Duration, Instant};

use blance_common::{Clock as _, Ms, SystemClock, wib};

/// The clock and waiting. In tests waiting moves the clock and takes no time.
pub trait Time {
    fn now(&self) -> Ms;
    /// Only good for measuring. It goes on evenly when somebody sets the clock.
    fn steady(&self) -> Duration;
    fn wait(&self, time: Duration);
}

/// The clock of this machine.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealTime;

impl Time for RealTime {
    fn now(&self) -> Ms {
        SystemClock.now()
    }

    fn steady(&self) -> Duration {
        static BEGIN: OnceLock<Instant> = OnceLock::new();
        BEGIN.get_or_init(Instant::now).elapsed()
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

impl Time for blance_common::TestClock {
    fn now(&self) -> Ms {
        blance_common::Clock::now(self)
    }

    fn steady(&self) -> Duration {
        Time::now(self).since(Ms::new(0))
    }

    fn wait(&self, time: Duration) {
        self.advance(time);
    }
}

/// `2026-12-23`, the day in Jakarta.
pub fn day(at: Ms) -> String {
    let (year, month, day) = wib::date(at);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `20261223T140000`, the time in Jakarta, for names of files.
pub fn stamp(at: Ms) -> String {
    let (hour, minute, second) = clock(at);
    format!("{}T{hour:02}{minute:02}{second:02}", day(at).replace('-', ""))
}

/// `2026-12-23 14:00 WIB`
pub fn shown(at: Ms) -> String {
    let (hour, minute, _) = clock(at);
    format!("{} {hour:02}:{minute:02} WIB", day(at))
}

fn clock(at: Ms) -> (u64, u64, u64) {
    let seconds = at.since(wib::day_start(at)).as_secs();
    (seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// `40 seconds`, `5 minutes`, `26 hours`, `9 days`
pub fn long(time: Duration) -> String {
    let seconds = time.as_secs();
    let (count, unit) = match seconds {
        0..=119 => (seconds, "second"),
        120..=7199 => (seconds / 60, "minute"),
        7200..=172_799 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    if count == 1 { format!("1 {unit}") } else { format!("{count} {unit}s") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_shown_in_jakarta() {
        let at = Ms::parse("2026-12-22T19:30:05Z").unwrap();
        assert_eq!(day(at), "2026-12-23");
        assert_eq!(stamp(at), "20261223T023005");
        assert_eq!(shown(at), "2026-12-23 02:30 WIB");
    }

    #[test]
    fn lengths_are_words() {
        assert_eq!(long(Duration::from_secs(1)), "1 second");
        assert_eq!(long(Duration::from_mins(5)), "5 minutes");
        assert_eq!(long(Duration::from_hours(26)), "26 hours");
        assert_eq!(long(Duration::from_hours(24 * 9)), "9 days");
    }
}
