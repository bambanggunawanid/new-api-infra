//! How fast we are: histograms and counters for `/metrics` (80-server.md 6), and the two numbers that the owner sees side
//! by side: the time we add, and the time a model needs for its first byte.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blance_common::ProviderId;

/// Steps of the scale between a number and its double.
const FINE: usize = 8;
const STEPS: usize = 32 * FINE;

/// Counts durations on a scale whose steps grow by 9 %. Reading a share of it is off by at most that.
#[derive(Debug)]
pub(crate) struct Scale(Vec<AtomicU64>);

impl Default for Scale {
    fn default() -> Self {
        Self((0..STEPS).map(|_| AtomicU64::new(0)).collect())
    }
}

impl Scale {
    pub fn add(&self, micros: u64) {
        let value = micros.max(1);
        let power = value.ilog2();
        // The part above the power of two, in eighths.
        let part = if power >= 3 { (value >> (power - 3)) & 7 } else { (value << (3 - power)) & 7 };
        let step = usize::try_from(u64::from(power) * FINE as u64 + part).unwrap_or(STEPS);
        if let Some(count) = self.0.get(step.min(STEPS - 1)) {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn take(&self) -> Vec<u64> {
        self.0.iter().map(|count| count.swap(0, Ordering::Relaxed)).collect()
    }

    fn copy(&self) -> Vec<u64> {
        self.0.iter().map(|count| count.load(Ordering::Relaxed)).collect()
    }
}

/// The value below which this many of a hundred lie. `None`: nothing was counted.
fn percentile(counts: &[u64], percent: u64) -> Option<u64> {
    let all: u64 = counts.iter().sum();
    if all == 0 {
        return None;
    }
    let wanted = (all * percent).div_ceil(100).max(1);
    let mut seen = 0;
    let step = counts.iter().position(|count| {
        seen += count;
        seen >= wanted
    })?;
    // The upper end of the step.
    let (power, part) = (step / FINE, (step % FINE) as u64 + 1);
    let base = 1u64.checked_shl(u32::try_from(power).ok()?)?;
    Some(base + base.saturating_mul(part) / FINE as u64)
}

/// What a stretch of time looked like, in microseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Speed {
    /// The time we add before a request leaves.
    pub own_p50: Option<u64>,
    pub own_p95: Option<u64>,
    /// From sending to the first byte of the answer, for every provider.
    pub first_byte_p95: Vec<(ProviderId, u64)>,
}

/// Everything that is counted here.
#[derive(Debug, Default)]
pub(crate) struct Numbers {
    own: Scale,
    first_byte: Mutex<HashMap<ProviderId, Scale>>,
    /// The last full minute.
    last: Mutex<Speed>,
}

/// The parts of a request that are measured.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Times {
    /// Key and limits.
    pub auth: Duration,
    /// Receiving and reading the body.
    pub body: Duration,
    /// Choosing, bounding, reserving.
    pub reserve: Duration,
    /// Waiting for a connection; 0 when one was there.
    pub connect_us: u64,
    /// Everything of our own before the request left, without waiting for the customer or a provider.
    pub own: Duration,
    /// From sending to the provider's status.
    pub upstream: Duration,
}

impl Numbers {
    /// One request has left for a provider.
    pub fn sent(&self, times: &Times) {
        self.own.add(micros(times.own));
        for (stage, time) in [("auth", times.auth), ("body", times.body), ("reserve", times.reserve)] {
            metrics::histogram!("stage_seconds", "stage" => stage).record(time.as_secs_f64());
        }
        let connect = Duration::from_micros(times.connect_us);
        metrics::histogram!("stage_seconds", "stage" => "connect").record(connect.as_secs_f64());
        metrics::histogram!("overhead_seconds").record(times.own.as_secs_f64());
    }

    /// The first byte of an answer has come.
    pub fn first_byte(&self, provider: ProviderId, time: Duration) {
        let mut all = self.first_byte.lock().unwrap_or_else(PoisonError::into_inner);
        all.entry(provider).or_default().add(micros(time));
        drop(all);
        metrics::histogram!("stage_seconds", "stage" => "first_byte").record(time.as_secs_f64());
    }

    /// Closes a minute and begins the next one.
    pub fn close_minute(&self) -> Speed {
        let own = self.own.take();
        let mut all = self.first_byte.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = std::mem::take(&mut *all);
        drop(all);
        let mut first: Vec<(ProviderId, u64)> =
            taken.iter().filter_map(|(id, scale)| Some((*id, percentile(&scale.copy(), 95)?))).collect();
        first.sort_unstable();
        let speed = Speed { own_p50: percentile(&own, 50), own_p95: percentile(&own, 95), first_byte_p95: first };
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = speed.clone();
        speed
    }

    /// The last full minute.
    pub fn last(&self) -> Speed {
        self.last.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

pub(crate) fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_6_percentiles_are_right_within_a_step() {
        let scale = Scale::default();
        for micros in 1..=10_000 {
            scale.add(micros);
        }
        let counts = scale.copy();
        for (percent, wanted) in [(50, 5_000u64), (95, 9_500), (100, 10_000)] {
            let got = percentile(&counts, percent).unwrap();
            assert!(got >= wanted && got <= wanted + wanted / 7, "p{percent}: {got}");
        }
        assert_eq!(percentile(&Scale::default().copy(), 50), None);
        for extreme in [0, 1, u64::MAX] {
            scale.add(extreme);
        }
    }

    #[test]
    fn server_6_a_minute_is_closed_and_the_next_begins_empty() {
        let numbers = Numbers::default();
        numbers.sent(&Times { own: Duration::from_micros(400), ..Times::default() });
        numbers.first_byte(ProviderId(3), Duration::from_millis(800));
        let speed = numbers.close_minute();
        assert!((400..460).contains(&speed.own_p95.unwrap()));
        assert_eq!((speed.first_byte_p95.len(), speed.first_byte_p95[0].0), (1, ProviderId(3)));
        assert_eq!(numbers.last(), speed);
        assert_eq!(numbers.close_minute(), Speed::default());
    }
}
