use std::future::Future;
use std::panic::Location;
use std::time::Duration;

use tokio::time::Instant;

/// What a check given to [`eventually`] may return: `bool`, `Option<T>` or `Result<T, E>`.
pub trait Check {
    /// What [`eventually`] hands back when the check passes.
    type Value;

    /// The value, or why it is not there yet.
    ///
    /// # Errors
    /// A text for the person who reads the failed test.
    fn passed(self) -> Result<Self::Value, String>;
}

impl Check for bool {
    type Value = ();

    fn passed(self) -> Result<(), String> {
        self.then_some(()).ok_or_else(|| "the check stayed false".to_owned())
    }
}

impl<T> Check for Option<T> {
    type Value = T;

    fn passed(self) -> Result<T, String> {
        self.ok_or_else(|| "the check stayed empty".to_owned())
    }
}

impl<T, E: std::fmt::Debug> Check for Result<T, E> {
    type Value = T;

    fn passed(self) -> Result<T, String> {
        self.map_err(|error| format!("the last answer was {error:?}"))
    }
}

/// Repeats a check until it passes and returns its value. Ends the test when it has not passed within `deadline`.
///
/// `eventually(Duration::from_secs(5), async || store.count().await == 3).await`
#[track_caller]
pub fn eventually<C: Check, F: Future<Output = C>>(
    deadline: Duration,
    mut check: impl FnMut() -> F,
) -> impl Future<Output = C::Value> {
    let place = Location::caller();
    async move {
        let end = Instant::now() + deadline;
        let mut pause = Duration::from_millis(1);
        loop {
            // A check that hangs must not hide the deadline.
            let last = match tokio::time::timeout_at(end, check()).await {
                Ok(answer) => match answer.passed() {
                    Ok(value) => return value,
                    Err(why) => why,
                },
                Err(_) => "the check itself did not return".to_owned(),
            };
            if Instant::now() >= end {
                panic!("not within {deadline:?} at {place}: {last}");
            }
            tokio::time::sleep_until((Instant::now() + pause).min(end)).await;
            pause = (pause * 2).min(Duration::from_millis(50));
        }
    }
}
