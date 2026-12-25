//! Codes of an authenticator app: RFC 6238 with SHA-1, 6 digits and 30 seconds, which is what every app supports.

use blance_common::{Ms, random_bytes};
use blance_vault::same;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use sha1::Sha1;

const SECONDS: i64 = 30;

/// A new shared secret.
pub fn new_secret() -> [u8; 20] {
    random_bytes()
}

/// The code for a step of 30 seconds.
pub fn code(secret: &[u8], step: i64) -> String {
    format!("{:06}", number(secret, step) % 1_000_000)
}

fn number(secret: &[u8], step: i64) -> u32 {
    let Ok(mut mac) = Hmac::<Sha1>::new_from_slice(secret) else { return 0 };
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = usize::from(hash[19] & 0x0f);
    u32::from_be_bytes([hash[at], hash[at + 1], hash[at + 2], hash[at + 3]]) & 0x7fff_ffff
}

/// The number of the step at a moment.
pub fn step(now: Ms) -> i64 {
    now.get().div_euclid(1_000 * SECONDS)
}

/// The step that a typed code belongs to: the current one or a neighbour, but always after `last`, the newest one that was
/// used. The caller stores it with a condition, because two forms may arrive at the same time.
pub fn matching_step(secret: &[u8], typed: &str, now: Ms, last: i64) -> Option<i64> {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let current = step(now);
    let mut found = None;
    for step in current - 1..=current + 1 {
        if same(code(secret, step).as_bytes(), digits.as_bytes()) && step > last {
            found = Some(step);
        }
    }
    found
}

/// The secret as a person can type it: groups of four.
pub fn secret_text(secret: &[u8]) -> String {
    let text = BASE32_NOPAD.encode(secret);
    let groups: Vec<&str> = (0..text.len()).step_by(4).map(|at| &text[at..(at + 4).min(text.len())]).collect();
    groups.join(" ")
}

/// What the QR code says.
pub fn address(secret: &[u8], issuer: &str, account: &str) -> String {
    let plain = |text: &str| utf8_percent_encode(text, NON_ALPHANUMERIC).to_string();
    let (issuer, account, secret) = (plain(issuer), plain(account), BASE32_NOPAD.encode(secret));
    format!("otpauth://totp/{issuer}:{account}?secret={secret}&issuer={issuer}&algorithm=SHA1&digits=6&period=30")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn the_values_of_the_standard() {
        for (seconds, want) in [
            (59i64, 94_287_082u32),
            (1_111_111_109, 7_081_804),
            (1_111_111_111, 14_050_471),
            (1_234_567_890, 89_005_924),
            (2_000_000_000, 69_279_037),
            (20_000_000_000, 65_353_130),
        ] {
            assert_eq!(number(SECRET, step(Ms::new(seconds * 1_000))) % 100_000_000, want);
        }
    }

    #[test]
    fn a_code_works_for_one_step_on_each_side_and_once() {
        let now = Ms::new(1_111_111_111_000);
        for away in -3i64..=3 {
            let typed = code(SECRET, step(now) + away);
            assert_eq!(matching_step(SECRET, &typed, now, 0).is_some(), away.abs() <= 1, "{away}");
        }
        let typed = code(SECRET, step(now));
        let used = matching_step(SECRET, &typed, now, 0).unwrap();
        assert_eq!(matching_step(SECRET, &typed, now, used), None);
        assert_eq!(matching_step(SECRET, &format!(" {} {} ", &typed[..3], &typed[3..]), now, 0), Some(step(now)));
        for bad in ["", "12345", "1234567", "abcdef", "١٢٣٤٥٦"] {
            assert_eq!(matching_step(SECRET, bad, now, 0), None);
        }
    }

    #[test]
    fn an_app_can_read_the_address() {
        assert_eq!(
            address(SECRET, "Blance AI", "budi"),
            "otpauth://totp/Blance%20AI:budi?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Blance%20AI&algorithm=SHA1&digits=6&period=30"
        );
        assert!(secret_text(SECRET).starts_with("GEZD GNBV GY3T"));
    }
}
