//! Codes that prove a mailbox: at sign-up and for another address. Six digits, five tries, 15 minutes.

use std::time::Duration;

use blance_common::{Ms, Secret, random_bytes};

/// How long a code is right, as the mail says it.
pub(super) const MINUTES: u32 = 15;
pub(super) const VALID: Duration = Duration::from_secs(MINUTES as u64 * 60);
pub(super) const TRIES: u32 = 5;
const PAUSE: Duration = Duration::from_secs(60);

/// Each code is as likely as the others.
pub(super) fn new() -> Secret<String> {
    let number = u64::from_be_bytes(random_bytes::<8>()) % 1_000_000;
    Secret::new(format!("{number:06}"))
}

/// What was typed, without the spaces that people put between digits.
pub(super) fn typed(text: &str) -> Secret<String> {
    Secret::new(text.chars().filter(|c| !c.is_whitespace()).take(20).collect())
}

/// When a new code can be sent after one that went out at `sent`.
pub(super) fn again_at(sent: Ms) -> Ms {
    sent.plus(PAUSE)
}

/// The seconds until then. `None`: now.
pub(super) fn too_soon(sent: Ms, now: Ms) -> Option<u64> {
    let next = again_at(sent);
    (next > now).then(|| next.since(now).as_secs().max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_have_six_digits_and_are_read_with_spaces() {
        for _ in 0..200 {
            let code = new();
            assert!(code.expose().len() == 6 && code.expose().bytes().all(|b| b.is_ascii_digit()));
        }
        assert_eq!(typed(" 123 456\n").expose(), "123456");
    }

    #[test]
    fn a_new_code_is_sent_after_a_minute() {
        let sent = Ms::new(1_798_009_200_000);
        let after = |ms| too_soon(sent, sent.plus(Duration::from_millis(ms)));
        assert_eq!((after(0), after(59_500), after(60_000)), (Some(60), Some(1), None));
    }
}
