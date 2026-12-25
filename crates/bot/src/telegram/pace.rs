//! Telegram wants at most one message a second in a chat, and 20 a minute in a group.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

const MOST: usize = 10_000;

/// When each chat may get its next message.
pub(super) struct Pace {
    person: Duration,
    group: Duration,
    next: Mutex<HashMap<i64, Instant>>,
}

impl Pace {
    pub(super) fn new(person: Duration, group: Duration) -> Self {
        Self { person, group, next: Mutex::default() }
    }

    /// Waits until it is this chat's turn. Whoever comes first goes first. When that is after `end`, it gives the time that
    /// would be left to wait, and nobody waits.
    pub(super) async fn turn(&self, chat: i64, end: Instant) -> Result<(), Duration> {
        // Groups have negative numbers.
        let gap = if chat < 0 { self.group } else { self.person };
        tokio::time::sleep_until(self.book(chat, gap, Instant::now(), end)?).await;
        Ok(())
    }

    /// Telegram has said how long nothing may go to a chat.
    pub(super) fn hold(&self, chat: i64, wait: Duration) {
        let until = Instant::now() + wait;
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let at = next.entry(chat).or_insert(until);
        *at = until.max(*at);
    }

    fn book(&self, chat: i64, gap: Duration, now: Instant, end: Instant) -> Result<Instant, Duration> {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        if next.len() >= MOST {
            next.retain(|_, at| *at > now);
        }
        let at = next.get(&chat).map_or(now, |at| (*at).max(now));
        if at > end {
            return Err(at - now);
        }
        next.insert(chat, at + gap);
        Ok(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERSON: Duration = Duration::from_millis(1_050);

    #[test]
    fn a_chat_gets_one_message_a_second_and_a_group_one_in_three() {
        let (pace, now) = (Pace::new(PERSON, PERSON * 3), Instant::now());
        let never = now + PERSON * 100_000;
        let at: Vec<_> = (0..3).map(|_| pace.book(7, PERSON, now, never).unwrap() - now).collect();
        assert_eq!(at, [Duration::ZERO, PERSON, PERSON * 2]);
        assert_eq!(pace.book(8, PERSON, now, never), Ok(now));
        assert_eq!(pace.book(7, PERSON, now + PERSON * 9, never), Ok(now + PERSON * 9));
        for chat in 0..20_000 {
            let _ = pace.book(chat, PERSON, now + PERSON * u32::try_from(chat).unwrap(), never);
        }
        assert!(pace.next.lock().unwrap().len() <= MOST);
    }

    #[tokio::test(start_paused = true)]
    async fn when_telegram_asks_for_a_pause_nothing_goes_to_that_chat_until_it_is_over() {
        let (pace, now) = (Pace::new(PERSON, PERSON * 3), Instant::now());
        pace.hold(7, Duration::from_secs(60));
        pace.hold(7, Duration::from_secs(5));
        assert_eq!(pace.turn(7, now + Duration::from_secs(30)).await, Err(Duration::from_secs(60)));
        pace.turn(8, now).await.unwrap();
        assert_eq!(Instant::now(), now, "neither of them has waited");
        pace.turn(7, now + Duration::from_secs(90)).await.unwrap();
        assert_eq!(Instant::now() - now, Duration::from_secs(60));
    }
}
