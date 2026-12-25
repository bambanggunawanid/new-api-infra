//! Who may become a customer, and what a new one gets.

use std::time::Duration;

use blance_common::{Id, Ms, Network, UserId, Usr, wib};
use blance_money::Micros;
use blance_store::ledger::{self, Credit, CreditFrom, LedgerError};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose};
use serde_json::json;

use super::events::{self, kind};
use super::sign_up::SignUpCodeError;
use super::waiting::Row;

/// How long one mailbox cannot get a second welcome gift.
const ONE_GIFT: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// Whether an address belongs to an account, or may go back to one with a link that still works, or is barred.
pub(crate) fn is_email_taken(c: &Conn, email: &str) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM users WHERE email_key = ?1)
               OR EXISTS (SELECT 1 FROM email_proofs WHERE email_key = ?1 AND purpose = 'undo' AND used_at IS NULL
                          AND expires_at > ?2)";
    let hash = c.vault().mac(Domain::Email, email.as_bytes());
    let taken: bool = c.prepare_cached(sql)?.query_row((hash, c.now()), |r| r.get(0))?;
    Ok(taken || is_barred(c, email)?)
}

pub(super) fn barred_text(email: &str) -> String {
    format!("email|{email}")
}

/// Whether an account with this address was closed for abuse.
pub(super) fn is_barred(c: &Conn, email: &str) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM barred WHERE value_hash = ?1 AND delete_after > ?2)";
    let hash = c.vault().mac(Domain::Barred, barred_text(email).as_bytes());
    Ok(c.prepare_cached(sql)?.query_row((hash, c.now()), |r| r.get(0))?)
}

/// The three-year mark against an address after abuse. It says nothing readable and survives the erasure.
pub(super) fn bar_email(tx: &Tx, email: &str, reason: &str, years: u64) -> Result<(), StoreError> {
    let until = tx.now().plus(Duration::from_secs(years * 365 * 24 * 60 * 60));
    bar(tx, &barred_text(email), reason, until)
}

pub(super) fn bar(tx: &Tx, text: &str, reason: &str, until: Ms) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO barred (value_hash, kind, reason, created_at, delete_after) VALUES (?1, 'email', ?2, ?3, ?4)
         ON CONFLICT (value_hash) DO UPDATE SET delete_after = max(delete_after, excluded.delete_after)",
    )?
    .execute((tx.vault().mac(Domain::Barred, text.as_bytes()), reason, tx.now(), until))?;
    Ok(())
}

pub(super) fn is_disposable(email: &str) -> bool {
    let domain = email.rsplit_once('@').map_or("", |(_, domain)| domain);
    let is_in = |known: &str| domain == known || domain.strip_suffix(known).is_some_and(|rest| rest.ends_with('.'));
    include_str!("disposable.txt").lines().any(|known| !known.is_empty() && is_in(known))
}

/// Makes the customer, the wallet and perhaps the welcome gift.
pub(super) fn make_customer(
    tx: &Tx,
    row: &Row,
    net: &Network,
    may_gift: bool,
) -> Result<(UserId, bool), SignUpCodeError> {
    let now = tx.now();
    // Rows are never deleted, so the next number is free. It is needed before the row exists: values are sealed to it.
    let user: UserId = tx.prepare_cached("SELECT coalesce(max(id), 0) + 1 FROM users")?.query_row((), |r| r.get(0))?;
    let email = row.email.expose();
    let flags = if is_disposable(email) { json!(["disposable_email"]) } else { json!([]) };
    tx.prepare_cached(
        "INSERT INTO users (id, public_id, username, email_enc, email_key, email_verified_at, password_enc,
                            password_changed_at, country, account_kind, restricted_owner, terms_version, terms_at,
                            privacy_version, risk_flags, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6, ?8, ?9, ?10, ?11, ?6, ?12, ?13, ?6)",
    )?
    .execute(rusqlite::params![
        user,
        Id::<Usr>::random(),
        row.username,
        tx.seal(Purpose::Customer, &places::user_email(user), email.as_bytes())?,
        tx.vault().mac(Domain::Email, email.as_bytes()),
        now,
        tx.seal(Purpose::Customer, &places::user_password(user), row.password.expose().as_bytes())?,
        row.country,
        row.account_kind,
        row.restricted_owner,
        row.terms,
        row.privacy,
        flags.to_string(),
    ])?;
    ledger::open_wallet(tx, user)?;
    events::event(tx, user, kind::SIGNED_UP, Some(net), &json!({}))?;
    tx.prepare_cached("DELETE FROM signups WHERE id = ?1")?.execute([&row.id])?;
    let is_gift = may_gift && !is_disposable(email) && give_welcome(tx, user, email)?;
    Ok((user, is_gift))
}

/// The gift for a new account, while the day's total lasts, once for a mailbox.
pub(super) fn give_welcome(tx: &Tx, user: UserId, email: &str) -> Result<bool, StoreError> {
    let signup = &tx.settings().signup;
    if signup.welcome_idr <= 0 {
        return Ok(false);
    }
    let sql = "SELECT coalesce(sum(amount), 0) FROM ledger WHERE kind = 'welcome' AND at >= ?1";
    let today: Micros = tx.prepare_cached(sql)?.query_row([wib::day_start(tx.now())], |r| r.get(0))?;
    let gift = Micros::rupiah(signup.welcome_idr);
    if today.saturating_add(gift) > Micros::rupiah(signup.welcome_daily_idr) {
        return Ok(false);
    }
    let mailbox = format!("gift|{}", mailbox(email));
    let sql = "SELECT EXISTS (SELECT 1 FROM barred WHERE value_hash = ?1 AND delete_after > ?2)";
    let hash = tx.vault().mac(Domain::Barred, mailbox.as_bytes());
    if tx.prepare_cached(sql)?.query_row((hash, tx.now()), |r| r.get(0))? {
        return Ok(false);
    }
    bar(tx, &mailbox, "welcome gift given", tx.now().plus(ONE_GIFT))?;
    let credit = Credit { user, from: CreditFrom::Welcome, amount: gift, actor: "system".to_owned() };
    match ledger::credit(tx, &credit) {
        Ok(posted) => Ok(posted.is_new),
        Err(LedgerError::Store(error)) => Err(error),
        Err(error) => Err(StoreError::Unreadable(error.to_string())),
    }
}

/// The mailbox behind an address: `b.u.d.i+shop@gmail.com` is `budi@gmail.com`.
pub(super) fn mailbox(email: &str) -> String {
    let (local, domain) = email.rsplit_once('@').unwrap_or((email, ""));
    let local = local.split('+').next().unwrap_or(local);
    match domain {
        "gmail.com" | "googlemail.com" => format!("{}@gmail.com", local.replace('.', "")),
        _ => format!("{local}@{domain}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_mailbox_has_one_name() {
        for (email, own) in [
            ("b.u.d.i+shop@gmail.com", "budi@gmail.com"),
            ("budi@googlemail.com", "budi@gmail.com"),
            ("b.udi+x@example.com", "b.udi@example.com"),
        ] {
            assert_eq!(mailbox(email), own);
        }
        assert!(is_disposable("x@mailinator.com") && is_disposable("x@eu.mailinator.com"));
        assert!(!is_disposable("x@notmailinator.com") && !is_disposable("x@gmail.com"));
    }
}
