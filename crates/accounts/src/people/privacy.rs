//! Requests about personal data: copy, correction, erasure, restriction, objection. The law gives 72 hours.

use std::time::Duration;

use blance_common::{Id, Ms, UserId, Usr};
use blance_shapes::Notice;
use blance_store::names::{PrivacyKind, PrivacyState};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::newcomer::bar_email;
use super::password;
use crate::house::OpsError;
use crate::house::customers::Subject;
use crate::house::operators::{By, Told, needed_note};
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

    /// An operator writes down a request that came by mail, after checking who wrote. Returns when the answer is due.
    pub async fn note_privacy(&self, by: By, id: Id<Usr>, kind: PrivacyKind, note: String) -> Result<Ms, OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?.alive()?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            let due = add(tx, subject.user, kind)?;
            subject.log(tx, acting, "privacy.noted", Told::new(json!({"kind": kind, "due": due})).noted(note))?;
            Ok(due)
        })
        .await
    }

    /// Closes a request as done or refused. Owners only: doing it is theirs too. The customer gets `answer` by mail, as it was typed.
    pub async fn answer_privacy(&self, by: By, row: i64, state: PrivacyState, answer: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let answer = answer.trim();
            if !(3..=4_000).contains(&answer.chars().count()) {
                return Err(OpsError::wrong("answer", "Write 3 to 4.000 characters. The customer reads this."));
            }
            if state == PrivacyState::Open {
                return Err(OpsError::wrong("state", "Choose done or refused."));
            }
            let sql = "UPDATE privacy_requests SET state = ?2, answer = ?3, closed_at = ?4
                       WHERE id = ?1 AND state = 'open' RETURNING user_id, kind";
            let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?));
            let open: Option<(UserId, PrivacyKind)> =
                tx.prepare_cached(sql)?.query_row((row, state, answer, tx.now()), read).optional()?;
            let (user, kind) = open.ok_or_else(|| OpsError::refused("This request was answered already."))?;
            let notice = Notice::PrivacyAnswer { answer: answer.to_owned() };
            outbox::push(tx, To::Customer(user), &notice, &format!("privacy_answer:{row}"))?;
            let told = Told::new(json!({"kind": kind, "state": state}));
            acting.log(tx, "privacy.answered", ("privacy_request", &row.to_string()), told)
        })
        .await
    }

    /// Keeps the address of an account that was closed for abuse, or banned by a model maker, from coming back for three
    /// years. Only a hash is kept. Owners only, with a fresh code.
    pub async fn bar_customer(&self, by: By, id: Id<Usr>, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = Subject::find(tx, id)?.alive()?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            let email = password::email_of(tx, subject.user)?;
            let email = email.ok_or_else(|| OpsError::refused("This account has no address."))?;
            bar_email(tx, email.expose(), "abuse", BARRED_YEARS)?;
            subject.log(tx, acting, "customer.barred", Told::default().noted(note))
        })
        .await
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

/// Writes a request down. The same one while it is open changes nothing.
fn add(tx: &Tx, user: UserId, kind: PrivacyKind) -> Result<Ms, StoreError> {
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
