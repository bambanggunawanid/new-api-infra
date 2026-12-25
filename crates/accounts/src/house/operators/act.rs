use blance_common::{Id, OperatorId, Secret, UserId, Usr};
use blance_money::Micros;
use blance_store::names::Subject;
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::Value;

use super::session::still_here;
use crate::house::OpsError;
use crate::people::factor::{self, Checked};
use crate::{Accounts, Actor, Entry, OpsVisit, Role, StepUp, audit, note};

/// Who wants an operator's action, and the fresh code from their authenticator app when the form had the field.
#[derive(Clone, Debug)]
pub enum By {
    /// Somebody on a page of the operators' door.
    Operator { visit: OpsVisit, code: Option<Secret<String>>, seen: Option<Seen> },
    /// A person at the console of the machine, `blance-server …`. Whoever is there can do everything anyway.
    Host(String),
}

/// How far the log about a customer went when a form was made.
#[derive(Clone, Debug)]
pub struct Seen {
    customer: Id<Usr>,
    line: i64,
}

impl By {
    /// Without a code: enough for everything that is not dangerous.
    pub fn operator(visit: &OpsVisit) -> Self {
        Self::Operator { visit: visit.clone(), code: None, seen: None }
    }

    /// With the code that stood in the same form.
    pub fn with_code(visit: &OpsVisit, code: impl Into<String>) -> Self {
        Self::Operator { visit: visit.clone(), code: Some(Secret::new(code.into())), seen: None }
    }

    /// Only while nobody has done anything to this customer since the log ended at `line` ([`newest_change`]). A page has
    /// looked a moment before; here it counts, because two people or two presses may come at the same moment.
    #[must_use]
    pub fn while_untouched(mut self, customer: Id<Usr>, line: i64) -> Self {
        if let Self::Operator { seen, .. } = &mut self {
            *seen = Some(Seen { customer, line });
        }
        self
    }

    /// `name` is the user at the console, for the log.
    pub fn host(name: impl Into<String>) -> Self {
        Self::Host(name.into())
    }
}

/// Somebody whose rights were just checked, inside the transaction of their action.
#[derive(Debug)]
pub(crate) enum Acting {
    Operator { visit: OpsVisit, step: Option<StepUp> },
    Host(String),
}

impl Acting {
    /// Only an owner, or the console of the machine.
    pub(crate) fn owner(&self) -> Result<(), OpsError> {
        match self {
            Self::Operator { visit, .. } if visit.operator.role != Role::Owner => Err(OpsError::OwnerOnly),
            _ => Ok(()),
        }
    }

    /// Ending a stop: an owner any, staff only one that they have set themselves (30-accounts.md 12). `stopped` is the action
    /// that the log has for the stop.
    pub(crate) fn may_lift(&self, tx: &Tx, stopped: &str, target: (&str, &str)) -> Result<(), OpsError> {
        let Self::Operator { visit, .. } = self else { return Ok(()) };
        let sql = "SELECT actor_id FROM audit_log WHERE target_kind = ?1 AND target_id = ?2 AND action = ?3
                   ORDER BY id DESC LIMIT 1";
        let who: Option<Option<OperatorId>> = if visit.operator.role == Role::Owner {
            return Ok(());
        } else {
            tx.prepare_cached(sql)?.query_row((target.0, target.1, stopped), |r| r.get(0)).optional()?
        };
        if who.flatten() == Some(visit.operator.row) { Ok(()) } else { Err(OpsError::OwnerOnly) }
    }

    /// Undoing what they have done last to a thing of the catalogue: an owner always, staff only their own stop, and only
    /// while nobody has changed the thing since. `to`: the state that it gets, which staff may not choose but only give
    /// back.
    pub(crate) fn may_undo(&self, tx: &Tx, stopped: &str, target: (&str, &str), to: &str) -> Result<(), OpsError> {
        let Self::Operator { visit, .. } = self else { return Ok(()) };
        if visit.operator.role == Role::Owner {
            return Ok(());
        }
        let sql = "SELECT action = ?3 AND actor_id = ?4 AND before_json ->> '$.state' = ?5 FROM audit_log
                   WHERE target_kind = ?1 AND target_id = ?2 ORDER BY id DESC LIMIT 1";
        let row = (target.0, target.1, stopped, visit.operator.row, to);
        let is_own: Option<Option<bool>> = tx.prepare_cached(sql)?.query_row(row, |r| r.get(0)).optional()?;
        if is_own.flatten() == Some(true) { Ok(()) } else { Err(OpsError::OwnerOnly) }
    }

    /// A button that switches something does it once. The page knows the state as it was a second ago at most, so a second
    /// press or a colleague may have been faster. A command of the host says where a thing has to be in the end, not what
    /// was seen before.
    pub(crate) fn is_a_change(&self, is_new: bool) -> Result<(), OpsError> {
        if is_new || matches!(self, Self::Host(_)) { Ok(()) } else { Err(OpsError::Changed) }
    }

    /// Only with a fresh code.
    pub(crate) fn stepped(&self) -> Result<(), OpsError> {
        match self {
            Self::Operator { step: None, .. } => Err(OpsError::CodeNeeded),
            _ => Ok(()),
        }
    }

    /// How ledger, settings and switches name them: `operator:rina`, `host:root`.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Operator { visit, .. } => visit.operator.actor(),
            Self::Host(name) => format!("host:{name}"),
        }
    }

    pub(crate) const fn actor(&self) -> Actor<'_> {
        match self {
            Self::Operator { visit, .. } => Actor::Operator(visit),
            Self::Host(name) => Actor::Host(name.as_str()),
        }
    }

    /// Writes the line of the operators' log. Every action ends with one.
    pub(crate) fn log(&self, tx: &Tx, action: &str, target: (&str, &str), what: Told) -> Result<(), OpsError> {
        let Told { before, after, amount, note } = what;
        Ok(audit(tx, &Entry { actor: self.actor(), action, target, before, after, amount, note })?)
    }
}

/// What a line of the log says beside action and target.
#[derive(Clone, Debug, Default)]
pub(crate) struct Told {
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub amount: Option<Micros>,
    pub note: Option<i64>,
}

impl Told {
    pub(crate) fn change(before: Value, after: Value) -> Self {
        Self { before: Some(before), after: Some(after), ..Self::default() }
    }

    pub(crate) fn new(after: Value) -> Self {
        Self { after: Some(after), ..Self::default() }
    }

    pub(crate) fn noted(self, note: i64) -> Self {
        Self { note: Some(note), ..self }
    }
}

/// Keeps the note of an action. Money and changes of state need one (PAR-120).
pub(crate) fn needed_note(tx: &Tx, about: Option<UserId>, text: &str) -> Result<i64, OpsError> {
    if text.trim().chars().count() < 3 {
        return Err(OpsError::NoteNeeded);
    }
    if text.chars().count() > 2_000 {
        return Err(OpsError::wrong("note", "Use at most 2.000 characters for the note."));
    }
    Ok(note(tx, about, text)?)
}

impl Accounts {
    /// Runs an operator's action in one transaction: rights as they are now, then the code, then the action.
    ///
    /// A wrong code is counted although nothing else happens. When the action is refused after a right code, everything is
    /// taken back, and the code can be used again.
    pub(crate) async fn act<T: Send + 'static>(
        &self,
        by: By,
        action: impl FnOnce(&Tx, &Acting) -> Result<T, OpsError> + Send + 'static,
    ) -> Result<T, OpsError> {
        self.store()
            .write(move |tx| {
                let acting = match by {
                    By::Host(name) => Acting::Host(name),
                    By::Operator { mut visit, code, seen } => {
                        // Role and session may have changed since the page was loaded.
                        let Some(operator) = still_here(tx, &visit)? else { return Ok(Err(OpsError::SignedOut)) };
                        visit.operator = operator;
                        let step = match code {
                            Some(code) => match typed(tx, visit.operator.row, code.expose())? {
                                Ok(step) => Some(step),
                                Err(error) => return Ok(Err(error)),
                            },
                            None => None,
                        };
                        if let Some(Seen { customer, line }) = seen
                            && newest_change(tx, &customer.to_string())? != line
                        {
                            return Err(OpsError::Changed);
                        }
                        Acting::Operator { visit, step }
                    }
                };
                action(tx, &acting).map(Ok)
            })
            .await?
    }

    /// Checks a code for an action of another crate that opens its own transaction. The code is used up here, whatever
    /// comes of the action. Where the action can run inside a closure, use [`step_up`] in the same transaction.
    pub async fn step_up(&self, visit: &OpsVisit, code: impl Into<String>) -> Result<StepUp, OpsError> {
        let (visit, code) = (visit.clone(), Secret::new(code.into()));
        self.store()
            .write(move |tx| step_up(tx, &visit, code.expose()))
            .await
            .unwrap_or_else(|error: StoreError| Err(error.into()))
    }
}

/// The newest line of the log about a customer, looking aside: whatever anybody has done to them since makes another one.
pub fn newest_change(c: &Conn, customer: &str) -> Result<i64, StoreError> {
    let sql = "SELECT coalesce(max(id), 0) FROM audit_log
               WHERE target_kind = 'customer' AND target_id = ?1 AND action <> 'customer.viewed'";
    Ok(c.prepare_cached(sql)?.query_row([customer], |r| r.get(0))?)
}

/// Checks the code of a form inside the transaction of its action.
///
/// The outer error is the database's. An inner error means that a wrong code was counted: end the closure with `Ok`, so
/// that the count is committed, and do nothing else.
pub fn step_up(tx: &Tx, visit: &OpsVisit, code: &str) -> Result<Result<StepUp, OpsError>, StoreError> {
    match still_here(tx, visit)? {
        Some(operator) => typed(tx, operator.row, code),
        None => Ok(Err(OpsError::SignedOut)),
    }
}

fn typed(tx: &Tx, operator: OperatorId, code: &str) -> Result<Result<StepUp, OpsError>, StoreError> {
    // A recovery code opens the door and nothing else.
    Ok(match factor::check_app(tx, Subject::Operator, operator.0, code, None)? {
        Checked::Right(_) => Ok(StepUp { operator }),
        Checked::Wrong { .. } => Err(OpsError::WrongCode),
        Checked::Wait(wait) => Err(OpsError::Wait(wait)),
        Checked::OnlyRecovery => Err(OpsError::OnlyRecovery),
    })
}
