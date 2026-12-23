//! The second factor: a code of an authenticator app, or one of ten recovery codes.

use std::time::Duration;

use blance_common::{Secret, UserId, random_bytes};
use blance_shapes::Notice;
use blance_store::names::{SignInMethod, Subject};
use blance_store::outbox::{self, To};
use blance_store::throttles;
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::cookie::SetCookie;
use super::events::{self, kind};
use super::session::{self, EndReason};
use super::visit::session_cookie;
use super::{throttle, totp};
use crate::{Accounts, Visit};

const RECOVERY_CODES: usize = 10;
/// Digits and letters without I, L, O and U: 80 bits in 16 characters.
const RECOVERY_LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RECOVERY_LENGTH: usize = 16;

/// What a typed code is worth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    Right(SignInMethod),
    /// `this_hour`: how many wrong codes of the app came from there within the hour, this one included.
    Wrong {
        this_hour: u32,
    },
    Wait(Duration),
    /// After a hundred wrong codes in a row only a recovery code helps.
    OnlyRecovery,
}

pub(crate) fn is_on(c: &Conn, subject: Subject, id: i64) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM totp WHERE subject = ?1 AND subject_id = ?2 AND confirmed_at IS NOT NULL)";
    Ok(c.prepare_cached(sql)?.query_row((subject, id), |r| r.get(0))?)
}

/// Checks a code of the app or a recovery code, and uses it up; `from` as in [`check_app`].
pub(crate) fn check(
    tx: &Tx,
    subject: Subject,
    id: i64,
    typed: &str,
    from: Option<&str>,
) -> Result<Checked, StoreError> {
    let Some(code) = read_recovery_code(typed) else { return check_app(tx, subject, id, typed, from) };
    Ok(if use_recovery_code(tx, subject, id, &code)? {
        Checked::Right(SignInMethod::PasswordRecovery)
    } else {
        Checked::Wrong { this_hour: 0 }
    })
}

/// Checks a code of the app and uses it up. Two forms with the same code at the same time: one wins.
///
/// `from` names a browser that is known or signed in. It has an hourly count of its own, so that strangers who know the
/// password cannot use up the tries of the owner. The count of a hundred in a row is one for all.
pub(crate) fn check_app(
    tx: &Tx,
    subject: Subject,
    id: i64,
    typed: &str,
    from: Option<&str>,
) -> Result<Checked, StoreError> {
    let hour = format!("{}{}", hour_bucket(subject, id), from.unwrap_or_default());
    let row = format!("code:{subject}:{id}:row");
    let is_blocked = |bucket: &str| Ok::<_, StoreError>(throttles::get(tx, bucket)?.and_then(|t| t.wait(tx.now())));
    if is_blocked(&row)?.is_some() {
        return Ok(Checked::OnlyRecovery);
    }
    if let Some(wait) = is_blocked(&hour)? {
        return Ok(Checked::Wait(wait));
    }
    let sql =
        "SELECT secret_enc, last_step FROM totp WHERE subject = ?1 AND subject_id = ?2 AND confirmed_at IS NOT NULL";
    let on: Option<(Vec<u8>, i64)> =
        tx.prepare_cached(sql)?.query_row((subject, id), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((sealed, last)) = on else { return Ok(Checked::Wrong { this_hour: 0 }) };
    let secret = tx.open_sealed(Purpose::Customer, &places::totp_secret(subject, id), &sealed)?;
    let step = totp::matching_step(secret.expose(), typed, tx.now(), last);
    if let Some(step) = step {
        // Whoever still has the app does not need support to remove it.
        let changed = tx
            .prepare_cached(
                "UPDATE totp SET last_step = ?3, reset_after = NULL, reset_by = NULL, reset_stop_hash = NULL
                 WHERE subject = ?1 AND subject_id = ?2 AND last_step < ?3",
            )?
            .execute((subject, id, step))?;
        if changed == 1 {
            throttles::clear(tx, &format!("code:{subject}:{id}:"))?;
            return Ok(Checked::Right(SignInMethod::PasswordTotp));
        }
    }
    throttle::fail_in_a_row(tx, &row, throttle::CODE_ROW)?;
    let this_hour = throttles::fail(tx, &hour, throttle::CODE_HOUR)?.fails;
    Ok(Checked::Wrong { this_hour })
}

fn hour_bucket(subject: Subject, id: i64) -> String {
    format!("code:{subject}:{id}:hour:")
}

/// Lets a customer try codes again who has just chosen a new password. The count in a row stays, or a mailbox alone would
/// give as many guesses as one likes.
pub(super) fn end_pauses(tx: &Tx, user: UserId) -> Result<(), StoreError> {
    throttles::clear(tx, &hour_bucket(Subject::User, user.0))
}

fn recovery_hash_text(subject: Subject, id: i64, code: &str) -> Secret<String> {
    Secret::new(format!("recovery|{subject}|{id}|{code}"))
}

/// A recovery code as it was printed, however it was typed. `None`: it is not one.
fn read_recovery_code(typed: &str) -> Option<Secret<String>> {
    let plain = typed.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| match c.to_ascii_uppercase() {
        'O' => '0',
        'I' | 'L' => '1',
        c => c,
    });
    let code = Secret::new(plain.collect::<String>());
    let fits = code.expose().len() == RECOVERY_LENGTH && code.expose().bytes().all(|b| RECOVERY_LETTERS.contains(&b));
    fits.then_some(code)
}

fn use_recovery_code(tx: &Tx, subject: Subject, id: i64, code: &Secret<String>) -> Result<bool, StoreError> {
    let text = recovery_hash_text(subject, id, code.expose());
    let mut used = 0;
    for hash in tx.vault().macs(Domain::OneTimeCode, text.expose().as_bytes()) {
        used += tx
            .prepare_cached(
                "UPDATE recovery_codes SET used_at = ?4
                 WHERE code_hash = ?1 AND subject = ?2 AND subject_id = ?3 AND used_at IS NULL",
            )?
            .execute((hash, subject, id, tx.now()))?;
    }
    if used == 0 {
        return Ok(false);
    }
    if subject == Subject::User {
        let left = recovery_codes_left(tx, subject, id)?;
        events::event(tx, UserId(id), kind::RECOVERY_CODE_USED, None, &json!({ "left": left }))?;
        let notice = Notice::RecoveryCodeUsed { left };
        outbox::push(tx, To::Customer(UserId(id)), &notice, &format!("recovery_code:{id}:{}", tx.now().get()))?;
    }
    Ok(true)
}

pub(crate) fn recovery_codes_left(c: &Conn, subject: Subject, id: i64) -> Result<u32, StoreError> {
    let sql = "SELECT count(*) FROM recovery_codes WHERE subject = ?1 AND subject_id = ?2 AND used_at IS NULL";
    Ok(c.prepare_cached(sql)?.query_row((subject, id), |r| r.get(0))?)
}

/// Replaces all recovery codes by ten new ones.
pub(crate) fn make_recovery_codes(tx: &Tx, subject: Subject, id: i64) -> Result<RecoveryCodes, StoreError> {
    tx.prepare_cached("DELETE FROM recovery_codes WHERE subject = ?1 AND subject_id = ?2")?.execute((subject, id))?;
    let mut insert = tx.prepare_cached(
        "INSERT INTO recovery_codes (code_hash, subject, subject_id, created_at) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut codes = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        // 32 letters: every byte gives one without favouring any.
        let letters = random_bytes::<RECOVERY_LENGTH>().map(|b| RECOVERY_LETTERS[usize::from(b % 32)]);
        let code = Secret::new(String::from_utf8_lossy(&letters).into_owned());
        let text = recovery_hash_text(subject, id, code.expose());
        insert.execute((tx.vault().mac(Domain::OneTimeCode, text.expose().as_bytes()), subject, id, tx.now()))?;
        let code = code.expose();
        codes.push(Secret::new(format!("{}-{}-{}-{}", &code[..4], &code[4..8], &code[8..12], &code[12..])));
    }
    Ok(RecoveryCodes(codes))
}

/// Ten codes, each good for one sign-in. Shown once.
#[derive(Clone, Debug)]
pub struct RecoveryCodes(pub Vec<Secret<String>>);

/// What a person needs to add the account to an app.
#[derive(Clone, Debug)]
pub struct CodeSetup {
    /// To type by hand: groups of four letters.
    pub secret: Secret<String>,
    /// The content of the QR code.
    pub address: Secret<String>,
}

impl CodeSetup {
    /// `issuer` and `name` are what the app shows.
    pub(crate) fn new(secret: &Secret<Vec<u8>>, issuer: &str, name: &str) -> Self {
        Self {
            secret: Secret::new(totp::secret_text(secret.expose())),
            address: Secret::new(totp::address(secret.expose(), issuer, name)),
        }
    }
}

/// Why the second factor was not changed.
#[derive(Debug, thiserror::Error)]
pub enum FactorError {
    /// Show the field for the password or a code, call [`Accounts::confirm`], and try again.
    #[error("Confirm it's you first.")]
    ConfirmFirst,
    #[error("Two-factor sign-in is on already.")]
    AlreadyOn,
    #[error("Two-factor sign-in is not on.")]
    NotOn,
    #[error("That code is not right. Wait for the next one in your app and type it here.")]
    WrongCode,
    /// The link was used, is too old, or the matter is settled.
    #[error("This link no longer works.")]
    DeadLink,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for FactorError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// A change after which every other browser has to sign in again.
#[derive(Clone, Debug)]
pub struct Renewed<T> {
    pub value: T,
    /// The answer must set these: the session has a new secret.
    pub set_cookies: Vec<SetCookie>,
}

/// How fresh a confirmation must be for the steps that change who can sign in.
pub(crate) const CONFIRMED_MINUTES: u64 = 15;

impl Accounts {
    fn just_confirmed(&self, visit: &Visit) -> Result<(), FactorError> {
        if visit.confirmed(self.store.now(), CONFIRMED_MINUTES) { Ok(()) } else { Err(FactorError::ConfirmFirst) }
    }

    /// Makes a new secret. Nothing changes until a code from the app has been typed.
    pub async fn start_codes(&self, visit: &Visit) -> Result<CodeSetup, FactorError> {
        self.just_confirmed(visit)?;
        let (user, session) = (visit.customer.user, visit.session.clone());
        let secret = self
            .store
            .write(move |tx| {
                session::must_run(tx, &session)?;
                if is_on(tx, Subject::User, user.0)? {
                    return Err(FactorError::AlreadyOn);
                }
                Ok(begin(tx, Subject::User, user.0)?)
            })
            .await?;
        Ok(self.code_setup(&secret, visit))
    }

    /// The secret that was made and not used yet: for the page again after a wrong code.
    pub async fn unfinished_codes(&self, visit: &Visit) -> Result<Option<CodeSetup>, FactorError> {
        self.just_confirmed(visit)?;
        let user = visit.customer.user;
        let secret = self.store.read(move |c| unfinished(c, Subject::User, user.0)).await?;
        Ok(secret.map(|secret| self.code_setup(&secret, visit)))
    }

    fn code_setup(&self, secret: &Secret<Vec<u8>>, visit: &Visit) -> CodeSetup {
        CodeSetup::new(secret, &self.store.settings().brand.name, &visit.customer.username)
    }

    /// Turns the second factor on with the first code from the app. All other browsers are signed out.
    pub async fn finish_codes(&self, visit: &Visit, typed: &str) -> Result<Renewed<RecoveryCodes>, FactorError> {
        self.just_confirmed(visit)?;
        let (visit, typed) = (visit.clone(), Secret::new(typed.to_owned()));
        self.store
            .write(move |tx| {
                let user = visit.customer.user;
                let codes = finish(tx, Subject::User, user.0, typed.expose())?;
                let set_cookies = tell_and_renew(tx, &visit, kind::TOTP_ON, &Notice::TotpOn { at: tx.now() })?;
                Ok(Renewed { value: codes, set_cookies })
            })
            .await
    }

    /// Turns the second factor off. The confirmation before it needed a code already.
    pub async fn stop_codes(&self, visit: &Visit) -> Result<Renewed<()>, FactorError> {
        self.just_confirmed(visit)?;
        let visit = visit.clone();
        self.store
            .write(move |tx| {
                if !remove(tx, Subject::User, visit.customer.user.0)? {
                    return Err(FactorError::NotOn);
                }
                let set_cookies = tell_and_renew(tx, &visit, kind::TOTP_OFF, &Notice::TotpOff { at: tx.now() })?;
                Ok(Renewed { value: (), set_cookies })
            })
            .await
    }

    /// Ten new recovery codes. The old ones stop working.
    pub async fn new_recovery_codes(&self, visit: &Visit) -> Result<RecoveryCodes, FactorError> {
        self.just_confirmed(visit)?;
        let (user, session, net) = (visit.customer.user, visit.session.clone(), visit.network.clone());
        self.store
            .write(move |tx| {
                session::must_run(tx, &session)?;
                if !is_on(tx, Subject::User, user.0)? {
                    return Err(FactorError::NotOn);
                }
                events::event(tx, user, kind::RECOVERY_CODES_MADE, Some(&net), &json!({}))?;
                Ok(make_recovery_codes(tx, Subject::User, user.0)?)
            })
            .await
    }
}

/// Makes a new secret for an app. It counts only after [`finish`].
pub(crate) fn begin(tx: &Tx, subject: Subject, id: i64) -> Result<Secret<Vec<u8>>, StoreError> {
    let secret = Secret::new(totp::new_secret().to_vec());
    let sealed = tx.seal(Purpose::Customer, &places::totp_secret(subject, id), secret.expose())?;
    tx.prepare_cached(
        "INSERT OR REPLACE INTO totp (subject, subject_id, secret_enc, created_at) VALUES (?1, ?2, ?3, ?4)",
    )?
    .execute((subject, id, sealed, tx.now()))?;
    Ok(secret)
}

/// The first right code turns the second factor on and gives the recovery codes.
pub(crate) fn finish(tx: &Tx, subject: Subject, id: i64, typed: &str) -> Result<RecoveryCodes, FactorError> {
    let secret = unfinished(tx, subject, id)?.ok_or(FactorError::NotOn)?;
    let step = totp::matching_step(secret.expose(), typed, tx.now(), 0).ok_or(FactorError::WrongCode)?;
    tx.prepare_cached("UPDATE totp SET confirmed_at = ?3, last_step = ?4 WHERE subject = ?1 AND subject_id = ?2")?
        .execute((subject, id, tx.now(), step))?;
    Ok(make_recovery_codes(tx, subject, id)?)
}

/// The secret that was made and not confirmed yet.
pub(crate) fn unfinished(c: &Conn, subject: Subject, id: i64) -> Result<Option<Secret<Vec<u8>>>, StoreError> {
    let sql = "SELECT secret_enc FROM totp WHERE subject = ?1 AND subject_id = ?2 AND confirmed_at IS NULL";
    let sealed: Option<Vec<u8>> = c.prepare_cached(sql)?.query_row((subject, id), |r| r.get(0)).optional()?;
    let place = places::totp_secret(subject, id);
    sealed.map(|sealed| c.open_sealed(Purpose::Customer, &place, &sealed)).transpose()
}

/// Removes the second factor with its recovery codes, also one that is not finished. `false`: none was on.
pub(crate) fn remove(tx: &Tx, subject: Subject, id: i64) -> Result<bool, StoreError> {
    let was_on = is_on(tx, subject, id)?;
    tx.prepare_cached("DELETE FROM totp WHERE subject = ?1 AND subject_id = ?2")?.execute((subject, id))?;
    tx.prepare_cached("DELETE FROM recovery_codes WHERE subject = ?1 AND subject_id = ?2")?.execute((subject, id))?;
    throttles::clear(tx, &format!("code:{subject}:{id}:"))?;
    Ok(was_on)
}

/// Event, mail, the end of all other sessions, and a new secret for this one.
fn tell_and_renew(tx: &Tx, visit: &Visit, kind: &str, notice: &Notice) -> Result<Vec<SetCookie>, StoreError> {
    let user = visit.customer.user;
    events::event(tx, user, kind, Some(&visit.network), &json!({}))?;
    outbox::push(tx, To::Customer(user), notice, &format!("{kind}:{}:{}", user.0, tx.now().get()))?;
    session::end_all(tx, user, Some(&visit.session), EndReason::SecondFactor)?;
    Ok(vec![session_cookie(&session::replace(tx, &visit.session)?)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovery_code_is_read_however_it_is_typed() {
        let read = |typed: &str| read_recovery_code(typed).map(|code| code.expose().clone());
        for typed in ["7KQ2-MZ0A-1CDE-FGH1", "7kq2 mz0a 1cde fgh1", "7KQ2MZOAICDEFGHL", " 7kq2-mzoa-lcde-fghi\n"] {
            assert_eq!(read(typed).as_deref(), Some("7KQ2MZ0A1CDEFGH1"), "{typed}");
        }
        for other in ["123456", "", "7KQ2-MZ0A-1CDE", "7KQ2-MZ0A-1CDE-FGHU", "7KQ2-MZ0A-1CDE-FGH1-X"] {
            assert_eq!(read(other), None, "{other}");
        }
    }
}
