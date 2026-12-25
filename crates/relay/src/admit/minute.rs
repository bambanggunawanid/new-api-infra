//! Counts what happened in the last sixty seconds, in twelve parts of five.

use blance_common::Ms;

const PART: i64 = 5_000;
const PARTS: i64 = 12;

/// A sum over the last minute. It takes the same memory however much is counted.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Minute {
    parts: [u64; 12],
    /// The number of the newest part since 1970.
    head: i64,
}

fn place(part: i64) -> usize {
    usize::try_from(part.rem_euclid(PARTS)).unwrap_or(0)
}

impl Minute {
    /// Moves on to the present and says which part of time it is.
    fn turn(&mut self, now: Ms) -> i64 {
        // A clock that is set back must not bring old numbers to life.
        let part = (now.get() / PART).max(self.head);
        let passed = (part - self.head).min(PARTS);
        for old in 0..passed {
            self.parts[place(part - old)] = 0;
        }
        self.head = part;
        part
    }

    pub fn sum(&mut self, now: Ms) -> u64 {
        self.turn(now);
        self.parts.iter().fold(0, |sum, part| sum.saturating_add(*part))
    }

    /// Adds, and returns where: [`Minute::correct`] needs it.
    pub fn add(&mut self, now: Ms, amount: u64) -> i64 {
        let part = self.turn(now);
        let slot = &mut self.parts[place(part)];
        *slot = slot.saturating_add(amount);
        part
    }

    /// Replaces an amount that was only a guess, unless its time is over.
    pub fn correct(&mut self, now: Ms, part: i64, was: u64, is: u64) {
        if self.turn(now) - part < PARTS {
            let slot = &mut self.parts[place(part)];
            *slot = slot.saturating_sub(was).saturating_add(is);
        }
    }

    /// Whole seconds until at most `most` are left, from 1 to 60.
    pub fn wait_for(&mut self, now: Ms, most: u64) -> u64 {
        let head = self.turn(now);
        let mut sum = self.sum(now);
        for old in (0..PARTS).rev() {
            if sum <= most {
                break;
            }
            sum -= self.parts[place(head - old)];
            if sum <= most {
                let free_at = (head - old + PARTS) * PART;
                let wait = (free_at - now.get()).max(0);
                return u64::try_from(wait).unwrap_or(0).div_ceil(1_000).clamp(1, 60);
            }
        }
        1
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const START: i64 = 1_798_009_200_000;

    fn at(seconds: i64) -> Ms {
        Ms::new(START + seconds * 1_000)
    }

    #[test]
    fn a_minute_forgets_what_is_older() {
        let mut minute = Minute::default();
        minute.add(at(0), 5);
        minute.add(at(30), 7);
        assert_eq!((minute.sum(at(54)), minute.sum(at(60)), minute.sum(at(90))), (12, 7, 0));
        assert_eq!(minute.sum(at(10_000)), 0);
    }

    #[test]
    fn a_guess_is_corrected_where_it_was_made() {
        let mut minute = Minute::default();
        let place = minute.add(at(0), 1_000);
        minute.add(at(20), 10);
        minute.correct(at(20), place, 1_000, 50);
        assert_eq!(minute.sum(at(20)), 60);
        assert_eq!(minute.sum(at(61)), 10, "the corrected number leaves with its own time");
        minute.correct(at(70), place, 50, 9_999);
        assert_eq!(minute.sum(at(70)), 10, "too late to matter");
    }

    #[test]
    fn a_clock_set_back_changes_nothing() {
        let mut minute = Minute::default();
        minute.add(at(100), 3);
        assert_eq!(minute.sum(at(0)), 3);
        minute.add(at(0), 1);
        assert_eq!(minute.sum(at(100)), 4);
    }

    proptest! {
        /// Whoever waits as long as told gets in, and is never told to wait longer than a minute.
        #[test]
        fn the_wait_is_enough(times in prop::collection::vec(0i64..60, 1..80), most in 0u64..60) {
            let mut times = times;
            times.sort_unstable();
            let mut minute = Minute::default();
            for time in &times {
                minute.add(at(*time), 1);
            }
            let now = at(times[times.len() - 1]);
            if minute.sum(now) > most {
                let wait = minute.wait_for(now, most);
                prop_assert!((1..=60).contains(&wait));
                prop_assert!(minute.sum(Ms::new(now.get() + i64::try_from(wait).unwrap() * 1_000)) <= most);
            }
        }
    }
}
