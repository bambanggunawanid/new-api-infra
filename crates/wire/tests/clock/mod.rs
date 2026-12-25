//! How long this thread really worked. Other builds on the machine do not count.

use std::time::Instant;

pub struct Work {
    began: Instant,
    worked: Option<u64>,
}

/// Nanoseconds this thread has had a processor, where the system tells.
fn worked() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/schedstat").ok()?.split_whitespace().next()?.parse().ok()
}

impl Work {
    pub fn start() -> Self {
        Self { began: Instant::now(), worked: worked() }
    }

    pub fn millis(&self) -> u128 {
        match (self.worked, worked()) {
            (Some(before), Some(now)) if now > before => u128::from(now - before) / 1_000_000,
            _ => self.began.elapsed().as_millis(),
        }
    }
}
