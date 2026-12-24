//! Fetching what people did. Telegram keeps it for 24 hours, so nothing is lost while the bot is changed.

use std::time::Duration;

use blance_common::Stop;
use serde_json::{Value, json};

use super::{Telegram, Trouble, Update};

/// How long Telegram waits for something new before it answers with nothing.
const WAIT: u64 = 30;
/// Another poller is there, or the token is wrong: nothing that passes in a second.
const LONG_PAUSE: Duration = Duration::from_secs(5);

/// Hands over everything that people do, in order, until the program stops.
///
/// A batch is confirmed before anybody works on it. So a crash can lose a message that was not answered yet, but no
/// question is ever asked, and paid, twice.
pub async fn poll<F, R>(telegram: &Telegram, stop: &Stop, kinds: &[&str], mut handle: F)
where
    F: FnMut(Update) -> R,
    R: Future<Output = ()>,
{
    let mut offset: i64 = 0;
    let mut confirmed: Vec<Update> = Vec::new();
    let mut failures: u32 = 0;
    loop {
        // Something waits for its confirmation: Telegram answers at once.
        let wait = if confirmed.is_empty() { WAIT } else { 0 };
        let body = json!({"offset": offset, "timeout": wait, "limit": 100, "allowed_updates": kinds});
        let time = Duration::from_secs(wait + 15);
        let answer = tokio::select! {
            answer = telegram.call_within::<Vec<Value>>("getUpdates", &body, time) => answer,
            () = stop.stopping() => return,
        };
        let new = match answer {
            Ok(new) => new,
            Err(trouble) => {
                failures = failures.saturating_add(1);
                let pause = pause_after(&trouble, failures);
                if failures == 1 || failures.is_multiple_of(20) {
                    tracing::warn!(error = %trouble, failures, "no news from Telegram");
                }
                tokio::select! {
                    () = tokio::time::sleep(pause) => continue,
                    () = stop.stopping() => return,
                }
            }
        };
        failures = 0;
        for update in std::mem::take(&mut confirmed) {
            handle(update).await;
        }
        for update in new {
            offset = offset.max(update["update_id"].as_i64().unwrap_or(0) + 1);
            // One that cannot be read must not hold up the others.
            confirmed.extend(serde_json::from_value::<Update>(update).ok());
        }
    }
}

fn pause_after(trouble: &Trouble, failures: u32) -> Duration {
    match trouble {
        Trouble::TooMany(wait) => (*wait).min(Duration::from_secs(300)),
        Trouble::Refused { .. } | Trouble::Closed => LONG_PAUSE,
        _ => Duration::from_millis(200 << failures.min(6)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_grow_and_end() {
        assert_eq!(pause_after(&Trouble::Unknown, 1), Duration::from_millis(400));
        assert_eq!(pause_after(&Trouble::NotSent, 900), Duration::from_millis(12_800));
        assert_eq!(pause_after(&Trouble::TooMany(Duration::from_secs(7)), 1), Duration::from_secs(7));
        assert_eq!(pause_after(&Trouble::Refused { code: 409, says: String::new() }, 1), LONG_PAUSE);
    }
}
