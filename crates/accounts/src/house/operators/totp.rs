//! The second factor: RFC 6238 with SHA-1, 6 digits and 30 seconds, what every authenticator app reads.

use blance_common::{Ms, OperatorId, Secret, random_base62, random_bytes};
use blance_store::names::Subject;
use blance_store::throttles::{self, Rule};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose, same};
use hmac::{Hmac, KeyInit as _, Mac as _};
use rusqlite::OptionalExtension as _;
use sha1::Sha1;
use std::time::Duration;

const STEP_MS: i64 = 30_000;
/// Codes for the day the phone is lost.
const RECOVERY: usize = 10;

/// 10 wrong codes in an hour, then a quarter of an hour of waiting.
pub(super) const WRONG_CODES: Rule =
    Rule { most: 10, window: Duration::from_secs(3_600), block: Duration::from_secs(900) };

/// What typing a code led to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Typed {
    Right,
    Wrong,
    Wait(Duration),
    /// There is no confirmed second factor yet.
    NotSetUp,
}

fn code(secret: &[u8], step: i64) -> Option<String> {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).ok()?;
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = usize::from(hash.last()? & 0x0f);
    let four: [u8; 4] = hash.get(at..at + 4)?.try_into().ok()?;
    Some(format!("{:06}", (u32::from_be_bytes(four) & 0x7fff_ffff) % 1_000_000))
}

/// The step a typed code belongs to: the current one, or one beside it for a clock that is a little off. A step that was
/// used already does not count again.
fn matching_step(secret: &[u8], typed: &str, now: Ms, last_step: i64) -> Option<i64> {
    let digits: String = typed.chars().filter(|c| !c.is_whitespace()).take(7).collect();
    let current = now.get().div_euclid(STEP_MS);
    // All three are compared, whichever fits.
    let fits = |step: &i64| code(secret, *step).is_some_and(|right| same(right.as_bytes(), digits.as_bytes()));
    [current - 1, current, current + 1].into_iter().filter(fits).filter(|step| *step > last_step).max()
}

fn bucket(operator: OperatorId) -> String {
    format!("ops-code:{}", operator.0)
}

/// Checks a code of a confirmed second factor and uses it up, or counts it as wrong. Commit in both cases.
pub(super) fn check(tx: &Tx, operator: OperatorId, typed: &str) -> Result<Typed, StoreError> {
    if let Some(wait) = throttles::get(tx, &bucket(operator))?.and_then(|t| t.wait(tx.now())) {
        return Ok(Typed::Wait(wait));
    }
    let Some((secret, last_step, true)) = load(tx, operator)? else { return Ok(Typed::NotSetUp) };
    let Some(step) = matching_step(secret.expose(), typed, tx.now(), last_step) else {
        throttles::fail(tx, &bucket(operator), WRONG_CODES)?;
        return Ok(Typed::Wrong);
    };
    use_step(tx, operator, step)?;
    Ok(Typed::Right)
}

/// Checks a recovery code and uses it up. Returns how many are left.
pub(super) fn check_recovery(tx: &Tx, operator: OperatorId, typed: &str) -> Result<Option<u32>, StoreError> {
    if throttles::get(tx, &bucket(operator))?.and_then(|t| t.wait(tx.now())).is_some() {
        return Ok(None);
    }
    for hash in tx.vault().macs(Domain::OneTimeCode, recovery_text(typed).as_bytes()) {
        let sql = "UPDATE recovery_codes SET used_at = ?3
                   WHERE code_hash = ?1 AND subject = 'operator' AND subject_id = ?2 AND used_at IS NULL";
        if tx.prepare_cached(sql)?.execute((hash, operator, tx.now()))? == 1 {
            throttles::clear(tx, &bucket(operator))?;
            return Ok(Some(recovery_left(tx, operator)?));
        }
    }
    Ok(None)
}

pub(super) fn recovery_left(c: &Conn, operator: OperatorId) -> Result<u32, StoreError> {
    let sql = "SELECT count(*) FROM recovery_codes WHERE subject = 'operator' AND subject_id = ?1 AND used_at IS NULL";
    Ok(c.prepare_cached(sql)?.query_row([operator], |r| r.get(0))?)
}

fn use_step(tx: &Tx, operator: OperatorId, step: i64) -> Result<(), StoreError> {
    tx.prepare_cached("UPDATE totp SET last_step = ?2 WHERE subject = 'operator' AND subject_id = ?1")?
        .execute((operator, step))?;
    throttles::clear(tx, &bucket(operator))
}

/// Secret, last used step, and whether it is confirmed.
type Factor = (Secret<Vec<u8>>, i64, bool);

fn load(c: &Conn, operator: OperatorId) -> Result<Option<Factor>, StoreError> {
    let sql = "SELECT secret_enc, last_step, confirmed_at IS NOT NULL FROM totp
               WHERE subject = 'operator' AND subject_id = ?1";
    let read = |r: &rusqlite::Row<'_>| Ok((r.get::<_, Vec<u8>>(0)?, r.get(1)?, r.get(2)?));
    let Some((sealed, last_step, confirmed)) = c.prepare_cached(sql)?.query_row([operator], read).optional()? else {
        return Ok(None);
    };
    let place = places::totp_secret(Subject::Operator, operator.0);
    Ok(Some((c.open_sealed(Purpose::Customer, &place, &sealed)?, last_step, confirmed)))
}

pub(super) fn is_set_up(c: &Conn, operator: OperatorId) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM totp WHERE subject = 'operator' AND subject_id = ?1 AND confirmed_at IS NOT NULL)";
    Ok(c.prepare_cached(sql)?.query_row([operator], |r| r.get(0))?)
}

/// The secret that is being set up: the same one until it is confirmed, however often the page is loaded.
pub(super) fn begin(tx: &Tx, operator: OperatorId) -> Result<Secret<String>, StoreError> {
    let secret = match load(tx, operator)? {
        Some((secret, _, false)) => secret,
        Some((_, _, true)) => return Err(StoreError::Refused("the second factor is set up already")),
        None => {
            let secret = Secret::new(random_bytes::<20>().to_vec());
            let place = places::totp_secret(Subject::Operator, operator.0);
            let sealed = tx.seal(Purpose::Customer, &place, secret.expose())?;
            tx.prepare_cached(
                "INSERT INTO totp (subject, subject_id, secret_enc, created_at) VALUES ('operator', ?1, ?2, ?3)",
            )?
            .execute((operator, sealed, tx.now()))?;
            secret
        }
    };
    Ok(Secret::new(data_encoding::BASE32_NOPAD.encode(secret.expose())))
}

/// The first right code finishes the set-up.
pub(super) fn confirm(tx: &Tx, operator: OperatorId, typed: &str) -> Result<bool, StoreError> {
    let Some((secret, last_step, false)) = load(tx, operator)? else { return Ok(false) };
    let Some(step) = matching_step(secret.expose(), typed, tx.now(), last_step) else { return Ok(false) };
    tx.prepare_cached("UPDATE totp SET confirmed_at = ?2 WHERE subject = 'operator' AND subject_id = ?1")?
        .execute((operator, tx.now()))?;
    use_step(tx, operator, step)?;
    Ok(true)
}

/// Removes the second factor. The next sign-in begins with setting up a new one.
pub(super) fn remove(tx: &Tx, operator: OperatorId) -> Result<(), StoreError> {
    tx.execute("DELETE FROM totp WHERE subject = 'operator' AND subject_id = ?1", [operator])?;
    tx.execute("DELETE FROM recovery_codes WHERE subject = 'operator' AND subject_id = ?1", [operator])?;
    throttles::clear(tx, &bucket(operator))
}

/// Ten new recovery codes; the old ones stop working. Shown once.
pub(super) fn new_recovery(tx: &Tx, operator: OperatorId) -> Result<Vec<Secret<String>>, StoreError> {
    tx.execute("DELETE FROM recovery_codes WHERE subject = 'operator' AND subject_id = ?1", [operator])?;
    let mut codes = Vec::with_capacity(RECOVERY);
    for _ in 0..RECOVERY {
        // 12 of 62 characters are 71 random bits.
        let text = random_base62(12);
        let code = format!("{}-{}-{}", &text[..4], &text[4..8], &text[8..]);
        let hash = tx.vault().mac(Domain::OneTimeCode, recovery_text(&code).as_bytes());
        tx.prepare_cached(
            "INSERT INTO recovery_codes (code_hash, subject, subject_id, created_at) VALUES (?1, 'operator', ?2, ?3)",
        )?
        .execute((hash, operator, tx.now()))?;
        codes.push(Secret::new(code));
    }
    Ok(codes)
}

/// What is hashed: without hyphens and spaces, and apart from other codes.
fn recovery_text(typed: &str) -> String {
    let letters: String = typed.chars().filter(char::is_ascii_alphanumeric).take(20).collect();
    format!("operator-recovery|{letters}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"12345678901234567890";

    #[test]
    fn the_values_of_rfc_6238_come_out() {
        for (seconds, right) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
            (20_000_000_000, "353130"),
        ] {
            assert_eq!(code(SECRET, seconds / 30).unwrap(), right, "{seconds}");
        }
    }

    #[test]
    fn a_code_counts_one_step_early_or_late_and_only_once() {
        let now = Ms::new(1_111_111_111_000);
        let current = now.get() / STEP_MS;
        for (step, fits) in [(-3, false), (-2, false), (-1, true), (0, true), (1, true), (2, false), (3, false)] {
            let typed = code(SECRET, current + step).unwrap();
            assert_eq!(matching_step(SECRET, &typed, now, 0).is_some(), fits, "{step}");
        }
        let typed = code(SECRET, current).unwrap();
        assert_eq!(matching_step(SECRET, &typed, now, current), None, "used already");
        let spaced = format!(" {} {} ", &typed[..3], &typed[3..]);
        assert_eq!(matching_step(SECRET, &spaced, now, current - 1), Some(current));
        for wrong in ["", "12345", "1234567", "٠٥٠٤٧١", "abcdef"] {
            assert_eq!(matching_step(SECRET, wrong, now, 0), None, "{wrong}");
        }
    }
}
