use std::time::Duration;

use futures_util::future::BoxFuture;

/// How the library waits between two attempts. Tests give one that does not take time.
pub trait Pause: Send + Sync + 'static {
    fn wait(&self, time: Duration) -> BoxFuture<'static, ()>;
}

/// Really waits.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealPause;

impl Pause for RealPause {
    fn wait(&self, time: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(time))
    }
}

/// `first` doubled `turn` times, at most `most`, and up to a quarter more so that many clients do not come back at once.
pub(crate) fn growing(first: Duration, turn: u32, most: Duration) -> Duration {
    let time = first.saturating_mul(1_u32.checked_shl(turn.min(16)).unwrap_or(u32::MAX)).min(most);
    let [chance] = blance_common::random_bytes::<1>();
    time + (time / 4).mul_f32(f32::from(chance) / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_to_a_limit_and_differ_a_little() {
        let (first, most) = (Duration::from_millis(500), Duration::from_secs(30));
        for turn in 0..40 {
            let time = growing(first, turn, most);
            let plain = first.saturating_mul(1 << turn.min(16)).min(most);
            assert!(time >= plain && time <= plain.mul_f32(1.26), "{turn}: {time:?}");
        }
        let many: std::collections::HashSet<_> = (0..50).map(|_| growing(first, 3, most)).collect();
        assert!(many.len() > 10);
    }
}
