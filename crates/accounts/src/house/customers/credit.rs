//! Credit by hand (PAR-135, 35-security.md 8).

use blance_common::{Id, Usr};
use blance_money::Micros;
use blance_shapes::Notice;
use blance_store::ledger::{self, Credit, CreditFrom, Debit, DebitFor};
use blance_store::names::AccountState;
use blance_store::outbox::{self, To};
use serde_json::json;

use super::Subject;
use super::account::sentence;
use crate::house::OpsError;
use crate::house::operators::{Acting, By, Told, needed_note};
use crate::{Accounts, staff_room};

/// A line of the ledger that an operator made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreditGiven {
    pub balance_after: Micros,
    /// `false`: the same form had done it before. Nothing was changed now.
    pub is_new: bool,
}

/// More than this at once needs a fresh code, whoever gives it (accounts.md 7.1).
const WITHOUT_CODE: Micros = Micros::rupiah(1_000_000);

impl Accounts {
    /// Adds credit by hand. `form` is the random value that the form was made with: posting it again changes nothing. More
    /// than Rp 1.000.000 at once needs a fresh code; more than that in a day needs an owner.
    pub async fn add_credit(
        &self,
        by: By,
        id: Id<Usr>,
        amount: Micros,
        note: String,
        form: String,
    ) -> Result<CreditGiven, OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            if !matches!(subject.state, AccountState::Active | AccountState::Frozen) {
                return Err(OpsError::refused("Credit can only be added to an account that is not being closed."));
            }
            let form = form_value(&form)?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            if amount > WITHOUT_CODE {
                acting.stepped()?;
            }
            // Read before the credit is posted: afterwards it would count itself.
            let room = match acting {
                Acting::Operator { visit, .. } => staff_room(tx, visit.operator.row)?,
                Acting::Host(_) => None,
            };
            let from = CreditFrom::Add { form, note };
            let posted = ledger::credit(tx, &Credit { user: subject.user, from, amount, actor: acting.name() })?;
            if posted.is_new {
                if room.is_some_and(|room| amount > room) {
                    return Err(OpsError::refused("You can give at most Rp 1.000.000 a day. Ask an owner."));
                }
                let after = json!({"balance_idr_micro": posted.balance_after});
                let told = Told { amount: Some(amount), ..Told::new(after).noted(note) };
                subject.log(tx, acting, "credit.added", told)?;
            }
            Ok(CreditGiven { balance_after: posted.balance_after, is_new: posted.is_new })
        })
        .await
    }

    /// Takes credit back, never what running requests hold. Owners only, with a fresh code. The customer reads `reason` in a
    /// mail; the note stays with the operators.
    pub async fn take_credit(
        &self,
        by: By,
        id: Id<Usr>,
        amount: Micros,
        reason: String,
        note: String,
        form: String,
    ) -> Result<CreditGiven, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = Subject::find(tx, id)?.alive()?;
            let (form, reason) = (form_value(&form)?, sentence(&reason, "reason")?);
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            let why = DebitFor::Take { form: form.clone(), note };
            let posted = ledger::debit(tx, &Debit { user: subject.user, why, amount, actor: acting.name() })?;
            if posted.is_new {
                let after = json!({"balance_idr_micro": posted.balance_after});
                let told = Told { amount: Some(-amount), ..Told::new(after).noted(note) };
                subject.log(tx, acting, "credit.taken", told)?;
                let notice = Notice::CreditTakenBack {
                    amount_idr_micro: amount,
                    balance_idr_micro: posted.balance_after,
                    reason,
                };
                outbox::push(tx, To::Customer(subject.user), &notice, &format!("taken:{form}"))?;
            }
            Ok(CreditGiven { balance_after: posted.balance_after, is_new: posted.is_new })
        })
        .await
    }
}

/// The ledger keeps it for ever, so it must be what our own form had: 22 random characters.
fn form_value(form: &str) -> Result<String, OpsError> {
    if form.len() == 22 && form.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Ok(form.to_owned());
    }
    Err(OpsError::refused("This form is out of date. Load the page again."))
}
