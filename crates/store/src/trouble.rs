//! Something that fails again and again, for example every commit on a full disk. The log gets a line when it begins, one a
//! minute with their number while it lasts, and one when it is over: lines that are all the same would push out the ones that
//! explain the beginning.

use std::time::{Duration, Instant};

use crate::StoreError;

/// While it lasts, it is said again after this time.
const REMIND: Duration = Duration::from_secs(60);
/// It is over when nothing has failed for so long. On a disk that is nearly full small things still succeed in between.
const CALM: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub(crate) struct Trouble(Option<Lasting>);

#[derive(Debug)]
struct Lasting {
    /// All failures so far.
    count: u64,
    said_at: Instant,
    last: Instant,
}

/// What belongs into the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Say {
    Begins,
    /// So many failures since it began.
    GoesOn(u64),
}

impl Trouble {
    /// It has failed.
    pub fn failed(&mut self, at: Instant) -> Option<Say> {
        let Some(lasting) = &mut self.0 else {
            self.0 = Some(Lasting { count: 1, said_at: at, last: at });
            return Some(Say::Begins);
        };
        lasting.count += 1;
        lasting.last = at;
        if at.saturating_duration_since(lasting.said_at) < REMIND {
            return None;
        }
        lasting.said_at = at;
        Some(Say::GoesOn(lasting.count))
    }

    /// It has worked. `Some`: the trouble is over, after so many failures.
    pub fn worked(&mut self, at: Instant) -> Option<u64> {
        let lasting = self.0.take()?;
        if at.saturating_duration_since(lasting.last) >= CALM {
            return Some(lasting.count);
        }
        self.0 = Some(lasting);
        None
    }

    pub const fn lasts(&self) -> bool {
        self.0.is_some()
    }
}

/// Writes a failure of the database down, as often as [`Trouble`] says.
pub(crate) fn tell(say: Option<Say>, what: &str, error: &StoreError, closures: usize) {
    match say {
        Some(Say::Begins) => tracing::error!(%error, closures, "{what}"),
        Some(Say::GoesOn(times)) => tracing::error!(%error, times, "{what}, and it goes on"),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trouble_is_told_when_it_begins_once_a_minute_and_when_it_is_over() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut trouble = Trouble::default();
        assert_eq!((trouble.worked(start), trouble.lasts()), (None, false));
        let said: Vec<Say> = (0..1_300).filter_map(|n| trouble.failed(at(n * 100))).collect();
        assert_eq!(said, [Say::Begins, Say::GoesOn(601), Say::GoesOn(1_201)], "130 seconds with ten failures each");
        assert_eq!((trouble.worked(at(130_000)), trouble.lasts()), (None, true), "one success is not the end");
        assert_eq!((trouble.worked(at(133_000)), trouble.lasts()), (Some(1_300), false));
        assert_eq!(trouble.failed(at(133_001)), Some(Say::Begins));
    }
}
