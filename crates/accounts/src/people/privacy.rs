//! Requests about personal data: copy, correction, erasure, restriction, objection. The law gives 72 hours.

use std::time::Duration;

use blance_common::{Id, Ms, UserId, Usr};
use blance_shapes::Notice;
use blance_store::names::{PrivacyKind, PrivacyState};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;

use super::newcomer::bar_email;
use super::password;
use crate::{Accounts, OpsVisit, Visit};

const DUE: Duration = Duration::from_secs(72 * 60 * 60);
/// So long before the end the operators are reminded.
const REMIND: Duration = Duration::from_secs(24 * 60 * 60);
const BARRED_YEARS: u64 = 3;

/// A request about personal data.
#[derive(Clone, Debug)]
pub struct PrivacyRequest {
    pub row: i64,
    pub customer: Id<Usr>,
    pub username: String,
    pub kind: PrivacyKind,
    pub received_at: Ms,
    /// 72 hours after it came.
    pub due_at: Ms,
    pub state: PrivacyState,
    pub answer: Option<String>,
    pub closed_at: Option<Ms>,
}

impl Accounts {
    /// A signed-in customer asks. The same question while one is open changes nothing. Returns when the answer is due.
    pub async fn ask_privacy(&self, visit: &Visit, kind: PrivacyKind) -> Result<Ms, StoreError> {
        let user = visit.customer.user;
        self.store.write(move |tx| add(tx, user, kind)).await
    }

    /// The requests of a customer, the newest first.
    pub async fn privacy_requests(&self, visit: &Visit) -> Result<Vec<PrivacyRequest>, StoreError> {
        let user = visit.customer.user;
        self.store.read(move |c| list(c, "p.user_id = ?1 ORDER BY p.id DESC LIMIT 100", user.0)).await
    }

    /// For the operators: open requests first, the most urgent one on top, then the newest closed ones.
    pub async fn all_privacy_requests(&self, _by: &OpsVisit) -> Result<Vec<PrivacyRequest>, StoreError> {
        let order =
            "?1 = 1 ORDER BY p.state = 'open' DESC, CASE p.state WHEN 'open' THEN p.due_at ELSE -p.id END LIMIT 200";
        self.store.read(move |c| list(c, order, 1)).await
    }

    /// Reminds the operators of requests that are due within a day. A job does it once an hour.
    pub(crate) async fn remind_of_privacy(&self) -> Result<(), StoreError> {
        let soon = self.store.now().plus(REMIND);
        let due =
            self.store.read(move |c| list(c, "p.state = 'open' AND p.due_at <= ?1 LIMIT 100", soon.get())).await?;
        if due.is_empty() {
            return Ok(());
        }
        self.store
            .write(move |tx| {
                for request in &due {
                    let notice = Notice::PrivacyDue { user_id: request.customer, due: request.due_at };
                    outbox::push(tx, To::Operators, &notice, &format!("privacy_due:{}", request.row))?;
                }
                Ok(())
            })
            .await
    }
}

/// Writes a request down: by the customer, or by an operator who got it by mail and has checked who wrote.
pub fn add(tx: &Tx, user: UserId, kind: PrivacyKind) -> Result<Ms, StoreError> {
    let sql = "SELECT due_at FROM privacy_requests WHERE user_id = ?1 AND kind = ?2 AND state = 'open'";
    let open: Option<Ms> = tx.prepare_cached(sql)?.query_row((user, kind), |r| r.get(0)).optional()?;
    if let Some(due) = open {
        return Ok(due);
    }
    let due = tx.now().plus(DUE);
    tx.prepare_cached(
        "INSERT INTO privacy_requests (user_id, kind, received_at, verified_at, due_at, state) VALUES (?1, ?2, ?3, ?3, ?4, 'open')",
    )?
    .execute((user, kind, tx.now(), due))?;
    Ok(due)
}

/// An operator closes a request, and the customer gets the answer by mail. `false`: it was closed before. The caller writes
/// the line in the operators' log in the same transaction.
pub fn answer(tx: &Tx, _by: &OpsVisit, row: i64, state: PrivacyState, answer: &str) -> Result<bool, StoreError> {
    if state == PrivacyState::Open || answer.trim().chars().count() < 3 {
        return Err(StoreError::Refused("an answer has at least 3 characters"));
    }
    let sql = "UPDATE privacy_requests SET state = ?2, answer = ?3, closed_at = ?4 WHERE id = ?1 AND state = 'open'
               RETURNING user_id";
    let user: Option<UserId> =
        tx.prepare_cached(sql)?.query_row((row, state, answer.trim(), tx.now()), |r| r.get(0)).optional()?;
    let Some(user) = user else { return Ok(false) };
    let notice = Notice::PrivacyAnswer { answer: answer.trim().to_owned() };
    outbox::push(tx, To::Customer(user), &notice, &format!("privacy_answer:{row}"))?;
    Ok(true)
}

/// Keeps the address of an account that was closed for abuse, or banned by a model maker, from coming back for three
/// years. Only a hash is kept. The caller has checked the operator and writes the log.
pub fn bar_customer(tx: &Tx, user: UserId, reason: &str) -> Result<(), StoreError> {
    if let Some(email) = password::email_of(tx, user)? {
        bar_email(tx, email.expose(), reason, BARRED_YEARS)?;
    }
    Ok(())
}

fn list(c: &Conn, rest: &str, by: i64) -> Result<Vec<PrivacyRequest>, StoreError> {
    let mut statement = c.prepare_cached(&format!(
        "SELECT p.id, u.public_id, u.username, p.kind, p.received_at, p.due_at, p.state, p.answer, p.closed_at
         FROM privacy_requests p JOIN users u ON u.id = p.user_id WHERE {rest}"
    ))?;
    let rows = statement.query_map([by], |r| {
        Ok(PrivacyRequest {
            row: r.get(0)?,
            customer: r.get(1)?,
            username: r.get(2)?,
            kind: r.get(3)?,
            received_at: r.get(4)?,
            due_at: r.get(5)?,
            state: r.get(6)?,
            answer: r.get(7)?,
            closed_at: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
