//! Closing an account and, seven days later, erasing it (30-accounts.md 11, 35-security.md 9).

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Id, Ms, Network, UserId, Usr};
use blance_money::Micros;
use blance_shapes::Notice;
use blance_store::journal::ClosedKind;
use blance_store::ledger::{self, Debit, DebitFor, LedgerError};
use blance_store::names::StateBy;
use blance_store::outbox::{self, To};
use blance_store::signals::{self, Stop};
use blance_store::{StoreError, Tx, throttles};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::cookie::{self, SetCookie};
use super::events::{self, kind};
use super::factor::CONFIRMED_MINUTES;
use super::password::email_of;
use super::session::{self, EndReason};
use super::{attempts, grants};
use crate::{Accounts, OpsVisit, Visit};

const WAIT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// The customer's answer about the rest of the credit: `users.state_reason` while the account closes.
const GIVEN_UP: &str = "balance given up";
const KEPT: &str = "balance not given up";
/// Rows that change in one transaction.
const PORTION: u32 = 500;

/// Why an account was not closed.
#[derive(Debug, thiserror::Error)]
pub enum CloseError {
    /// Show the field for the password or a code, call [`Accounts::confirm`], and try again.
    #[error("Confirm it's you first.")]
    ConfirmFirst,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

/// What closing led to.
#[derive(Clone, Debug)]
pub struct Closed {
    /// When the account is erased, unless the customer signs in before.
    pub on: Ms,
    /// The answer must set these: this browser is signed out too.
    pub set_cookies: Vec<SetCookie>,
}

/// Why an account that is due is not erased yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waits {
    /// The seven days are not over, or the account is open again.
    NotDue,
    /// A request still runs.
    Running,
    /// A payment may still arrive.
    OpenPayment,
    /// There is credit that the customer has not given up: an operator decides.
    Balance(Micros),
}

impl Accounts {
    /// Closes the account of a signed-in customer. All keys, sessions and programs stop at once. `gives_up` is the answer
    /// to the question about the credit that is left.
    pub async fn close_account(&self, visit: &Visit, gives_up: bool) -> Result<Closed, CloseError> {
        if !visit.confirmed(self.store.now(), CONFIRMED_MINUTES) {
            return Err(CloseError::ConfirmFirst);
        }
        let (user, session, net) = (visit.customer.user, visit.session.clone(), visit.network.clone());
        let on = self
            .store
            .write(move |tx| {
                // Not for an account that was put on hold a moment ago: only an operator closes that one.
                session::must_run(tx, &session)?;
                let on = tx.now().plus(WAIT);
                begin_closing(tx, user, gives_up, on, Some(&net))?;
                Ok::<_, StoreError>(on)
            })
            .await?;
        Ok(Closed { on, set_cookies: vec![cookie::clear(cookie::SESSION), cookie::clear(cookie::KNOWN)] })
    }

    /// Erases every account whose time has come. A job does it once an hour. Returns how many went.
    pub async fn erase_due(self: &Arc<Self>) -> Result<u32, StoreError> {
        let due: Vec<UserId> = self
            .store
            .read(|c| {
                let sql =
                    "SELECT id FROM users WHERE state = 'closing' AND close_after <= ?1 ORDER BY close_after LIMIT 500";
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map([c.now()], |r| r.get(0))?;
                Ok::<_, StoreError>(rows.collect::<Result<_, _>>()?)
            })
            .await?;
        let mut erased = 0;
        for user in due {
            if self.store.read(move |c| waits(c, user)).await?.is_none() && self.erase(user).await? {
                erased += 1;
            }
        }
        if erased > 0 {
            // Until the log is emptied, the old pages can still be read in it.
            self.store.checkpoint().await?;
        }
        Ok(erased)
    }

    /// Why a closed account is still here, for the page of an operator. `None`: the next hour takes it.
    pub async fn erasure_waits_for(&self, _by: &OpsVisit, user: UserId) -> Result<Option<Waits>, StoreError> {
        self.store.read(move |c| waits(c, user)).await
    }

    /// First the long tables in portions, then the rest in one step. Until that step the account is only closed.
    async fn erase(&self, user: UserId) -> Result<bool, StoreError> {
        for sql in LONG_TABLES {
            while self.store.write(move |tx| portion(tx, sql, user)).await? > 0 {}
        }
        self.store.write(move |tx| erase_rest(tx, user)).await
    }
}

/// Closes an account that is active or on hold: at the wish of its customer, or by an operator who has their word. It is
/// erased at `on`, when nothing speaks against it. Signing in before opens an account that was active; one that was on
/// hold keeps its reason in `users.on_hold` and waits for an operator.
pub(crate) fn begin_closing(
    tx: &Tx,
    user: UserId,
    gives_up: bool,
    on: Ms,
    net: Option<&Network>,
) -> Result<(), StoreError> {
    let balance = ledger::wallet(tx, user)?.balance;
    let sql =
        "UPDATE users SET on_hold = CASE state WHEN 'frozen' THEN coalesce(state_reason, '') END, state = 'closing',
                      state_reason = ?2, state_at = ?3, close_after = ?4
               WHERE id = ?1 AND state IN ('active', 'frozen') RETURNING public_id";
    let answer = if gives_up { GIVEN_UP } else { KEPT };
    let id: Option<Id<Usr>> =
        tx.prepare_cached(sql)?.query_row((user, answer, tx.now(), on), |r| r.get(0)).optional()?;
    let id = id.ok_or(StoreError::Refused("this account is closed already"))?;
    stop_everything(tx, user, EndReason::Closed)?;
    signals::send(tx, &Stop::User(id))?;
    events::event(tx, user, kind::CLOSING, net, &json!({ "balance_idr_micro": balance, "gives_up": gives_up }))?;
    let notice = Notice::AccountClosing { on, balance_idr_micro: balance };
    outbox::push(tx, To::Customer(user), &notice, &format!("closing:{}:{}", user.0, on.get()))?;
    Ok(())
}

/// Ends sessions, programs and Telegram links of an account that is closed or put on hold.
pub(crate) fn stop_everything(tx: &Tx, user: UserId, why: EndReason) -> Result<(), StoreError> {
    session::end_all(tx, user, None, why)?;
    grants::end_all(tx, user, why.as_str())?;
    tx.prepare_cached(
        "UPDATE telegram_links SET state = 'ended', ended_at = ?2, code_hash = NULL, claimed_name = NULL
         WHERE user_id = ?1 AND state <> 'ended'",
    )?
    .execute((user, tx.now()))?;
    Ok(())
}

fn waits(c: &blance_store::Conn, user: UserId) -> Result<Option<Waits>, StoreError> {
    let sql = "SELECT u.state_reason, w.balance, w.held,
                      EXISTS (SELECT 1 FROM orders WHERE user_id = u.id AND state IN ('created', 'pending'))
               FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1 AND u.state = 'closing' AND u.close_after <= ?2";
    let row: Option<(Option<String>, Micros, Micros, bool)> = c
        .prepare_cached(sql)?
        .query_row((user, c.now()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?;
    Ok(match row {
        None => Some(Waits::NotDue),
        Some((_, _, held, _)) if held.is_positive() => Some(Waits::Running),
        Some((_, _, _, true)) => Some(Waits::OpenPayment),
        Some((answer, balance, ..)) if balance >= Micros::rupiah(1) && answer.as_deref() != Some(GIVEN_UP) => {
            Some(Waits::Balance(balance))
        }
        Some(_) => None,
    })
}

/// Tables that can hold very many rows of one customer.
const LONG_TABLES: [&str; 5] = [
    "UPDATE requests SET ip = NULL, client = NULL, country = NULL, upstream_id = NULL WHERE id IN
     (SELECT id FROM requests WHERE user_id = ?1
      AND (ip IS NOT NULL OR client IS NOT NULL OR country IS NOT NULL OR upstream_id IS NOT NULL) LIMIT ?2)",
    "DELETE FROM refusals WHERE (user_id, hour, key_id, code, model) IN
     (SELECT user_id, hour, key_id, code, model FROM refusals WHERE user_id = ?1 LIMIT ?2)",
    "DELETE FROM security_events WHERE id IN (SELECT id FROM security_events WHERE user_id = ?1 LIMIT ?2)",
    "DELETE FROM order_payloads WHERE id IN
     (SELECT p.id FROM order_payloads p JOIN orders o ON o.id = p.order_id WHERE o.user_id = ?1 LIMIT ?2)",
    "DELETE FROM outbox WHERE id IN (SELECT id FROM outbox WHERE user_id = ?1 LIMIT ?2)",
];

fn portion(tx: &Tx, sql: &str, user: UserId) -> Result<usize, StoreError> {
    Ok(tx.prepare_cached(sql)?.execute((user, PORTION))?)
}

/// What a table keeps when its customer is erased. `?1` is the customer.
const REST: [&str; 19] = [
    "DELETE FROM signups WHERE email_key = (SELECT email_key FROM users WHERE id = ?1)",
    "UPDATE notes SET text = '' WHERE user_id = ?1",
    "DELETE FROM device_requests WHERE user_id = ?1",
    "DELETE FROM telegram_links WHERE user_id = ?1",
    "DELETE FROM sessions WHERE user_id = ?1",
    "DELETE FROM email_proofs WHERE user_id = ?1",
    "DELETE FROM password_resets WHERE user_id = ?1",
    "DELETE FROM sign_in_challenges WHERE subject = 'user' AND subject_id = ?1",
    "DELETE FROM recovery_codes WHERE subject = 'user' AND subject_id = ?1",
    "DELETE FROM totp WHERE subject = 'user' AND subject_id = ?1",
    "DELETE FROM security_events WHERE user_id = ?1",
    "DELETE FROM outbox WHERE user_id = ?1",
    "DELETE FROM end_users WHERE user_id = ?1 AND state = 'ok'",
    "UPDATE privacy_requests SET answer = NULL WHERE user_id = ?1",
    "UPDATE devices SET name = 'erased', token_hash = NULL, created_ip = NULL, last_ip = NULL WHERE user_id = ?1",
    // This hash may not be empty, so it becomes a random one that nobody has the token for.
    "UPDATE personal_tokens SET name = 'erased', token_hash = randomblob(32), shown_last4 = '' WHERE user_id = ?1",
    "UPDATE api_keys SET name = 'erased', ip_nets = NULL, state_reason = NULL WHERE user_id = ?1",
    "UPDATE orders SET contact_enc = NULL, received = NULL, checkout_url = NULL, pay_code = NULL, qr_text = NULL,
            country = NULL, last_error = NULL, form_token = NULL WHERE user_id = ?1",
    "UPDATE users SET username = 'erased-' || id, display_name = '', email_enc = NULL, email_key = NULL,
            email_verified_at = NULL, password_enc = NULL, password_changed_at = NULL, must_reset = 0, state = 'erased',
            state_reason = NULL, close_after = NULL, on_hold = NULL, account_kind = NULL, restricted_owner = NULL,
            time_zone = 'Asia/Jakarta', language = 'en', theme = 'system', terms_version = NULL, terms_at = NULL,
            privacy_version = NULL, max_per_minute = NULL, max_running = NULL, notices = '{}', risk_flags = '[]',
            remark = '', old_gateway_id = NULL, last_sign_in_at = NULL WHERE id = ?1",
];

/// Gives the balance up, empties everything personal and says goodbye, in one transaction. `false`: it has to wait after all.
fn erase_rest(tx: &Tx, user: UserId) -> Result<bool, StoreError> {
    if waits(tx, user)?.is_some() {
        return Ok(false);
    }
    let email = email_of(tx, user)?;
    let (id, now): (String, Ms) =
        (tx.prepare_cached("SELECT public_id FROM users WHERE id = ?1")?.query_row([user], |r| r.get(0))?, tx.now());
    let keys: Vec<blance_common::KeyId> = tx
        .prepare_cached("SELECT id FROM api_keys WHERE user_id = ?1 AND state <> 'deleted'")?
        .query_map([user], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for key in keys {
        ledger::close_key(tx, key, StateBy::System, None)?;
    }
    attempts::forget(tx, user)?;
    for sql in REST {
        tx.prepare_cached(sql)?.execute([user])?;
    }
    throttles::clear(tx, &format!("code:user:{}:", user.0))?;
    let balance = ledger::wallet(tx, user)?.balance;
    if balance.is_positive() {
        // Written after the notes were emptied: this one says nothing about the person.
        let note = crate::note(tx, Some(user), "balance given up at closure")?;
        let debit = Debit { user, why: DebitFor::Closing { note }, amount: balance, actor: "customer".to_owned() };
        ledger::debit(tx, &debit).map_err(|error| match error {
            LedgerError::Store(error) => error,
            other => StoreError::Unreadable(other.to_string()),
        })?;
    }
    tx.prepare_cached("UPDATE users SET state_at = ?2 WHERE id = ?1")?.execute((user, now))?;
    if let Some(email) = email {
        // The last mail. It belongs to nobody any more, and its address goes when it is sent.
        let to = To::Address { user: None, email: email.expose() };
        outbox::push(tx, to, &Notice::AccountErased {}, &format!("erased:{id}"))?;
    }
    tx.closed(ClosedKind::AccountErased, id);
    Ok(true)
}
