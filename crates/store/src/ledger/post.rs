use blance_common::Id;
use blance_common::{Ms, OrderId, UserId, Usr};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::Live;
use rusqlite::OptionalExtension as _;

use crate::names::LedgerKind;
use crate::{StoreError, Tx, facts};

/// Why credit was not moved. Nothing was changed, so the closure may go on, for example and put the order aside.
#[derive(Clone, Debug, thiserror::Error)]
pub enum LedgerError {
    #[error("an amount must be above zero")]
    NotPositive,
    /// The balance would be larger than the product allows.
    #[error("the balance would be above Rp 1.000.000.000")]
    TooLarge,
    /// Less is free than was to be taken: the rest is held by running requests or is not there.
    #[error("only a part of this amount is free")]
    NotFree { free: Micros },
    /// The same source was already posted for somebody else or with another amount. The operators are told.
    #[error("this source was already posted for another account or amount")]
    Conflict,
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for LedgerError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// Where credit comes from. Each source counts once, whoever asks and however often (3.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreditFrom {
    /// A payment the provider has confirmed. Set `orders.credited` in the same transaction.
    Topup(OrderId),
    /// A top-up code, by the hash that stands in its row.
    Code { hash: [u8; 32] },
    /// The gift for a new account.
    Welcome,
    /// Added by an operator. `form` is the random value the form was made with; `note` a row of `notes`.
    Add { form: String, note: i64 },
    /// The balance from the old gateway.
    Import { old_id: i64 },
}

/// Credit for a customer.
#[derive(Clone, Debug)]
pub struct Credit {
    pub user: UserId,
    pub from: CreditFrom,
    pub amount: Micros,
    /// `payment:tripay`, `operator:rina`, `customer`, `system`
    pub actor: String,
}

/// Why credit is taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebitFor {
    /// Taken by an operator.
    Take { form: String, note: i64 },
    /// Given up by the customer when the account is closed.
    Closing { note: i64 },
    /// A payment taken back, whole or in part: every call is one more part. Set `orders.taken_back` in the same
    /// transaction, and compare it there with what the operator saw, so that a double click takes nothing twice.
    Reversal(OrderId),
}

/// Credit taken from a customer. `amount` is above zero.
#[derive(Clone, Debug)]
pub struct Debit {
    pub user: UserId,
    pub why: DebitFor,
    pub amount: Micros,
    pub actor: String,
}

/// A row of the ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Posted {
    /// Row number in `ledger`.
    pub id: i64,
    pub balance_after: Micros,
    pub at: Ms,
    /// `false`: it had been posted before, and this is that row. Nothing was changed.
    pub is_new: bool,
}

/// A row that is about to be written.
struct Entry<'a> {
    user: UserId,
    kind: LedgerKind,
    reference: String,
    /// Below zero for what is taken.
    amount: Micros,
    note: Option<i64>,
    actor: &'a str,
}

/// Adds credit once per source.
pub fn credit(tx: &Tx, c: &Credit) -> Result<Posted, LedgerError> {
    if !c.amount.is_positive() {
        return Err(LedgerError::NotPositive);
    }
    let (kind, reference, note) = match &c.from {
        CreditFrom::Topup(order) => (LedgerKind::Topup, order.to_string(), None),
        CreditFrom::Code { hash } => (LedgerKind::Code, code_reference(hash), None),
        CreditFrom::Welcome => (LedgerKind::Welcome, public_id(tx, c.user)?.to_string(), None),
        CreditFrom::Add { form, note } => (LedgerKind::Add, format!("form:{form}"), Some(*note)),
        CreditFrom::Import { old_id } => (LedgerKind::Import, format!("old:{old_id}"), None),
    };
    let entry = Entry { user: c.user, kind, reference, amount: c.amount, note, actor: &c.actor };
    if let Some(before) = posted_before(tx, &entry)? {
        return Ok(before);
    }
    let wallet = super::wallet(tx, c.user)?;
    if wallet.balance.saturating_add(c.amount) > MAX_AMOUNT {
        return Err(LedgerError::TooLarge);
    }
    // Any credit except the gift opens every model, and the customer is told again when the balance falls once more.
    tx.prepare_cached(
        "UPDATE wallets SET balance = balance + ?2, paid = max(paid, ?3),
                low_told_at = CASE WHEN balance + ?2 >= low_below THEN NULL ELSE low_told_at END WHERE user_id = ?1",
    )?
    .execute((c.user, c.amount, kind != LedgerKind::Welcome))?;
    post(tx, &entry, wallet.balance + c.amount)
}

/// Takes credit, but never what running requests hold.
pub fn debit(tx: &Tx, d: &Debit) -> Result<Posted, LedgerError> {
    if !d.amount.is_positive() {
        return Err(LedgerError::NotPositive);
    }
    let (kind, reference, note) = match &d.why {
        DebitFor::Take { form, note } => (LedgerKind::Take, format!("form:{form}"), Some(*note)),
        DebitFor::Closing { note } => (LedgerKind::Take, format!("close:{}", public_id(tx, d.user)?), Some(*note)),
        DebitFor::Reversal(order) => {
            let sql =
                "SELECT count(*) + 1 FROM ledger WHERE kind = 'reversal' AND ref >= ?1 || '/' AND ref < ?1 || '0'";
            let part: i64 = tx.prepare_cached(sql)?.query_row([order], |r| r.get(0))?;
            (LedgerKind::Reversal, format!("{order}/{part}"), None)
        }
    };
    let entry = Entry { user: d.user, kind, reference, amount: -d.amount, note, actor: &d.actor };
    if let Some(before) = posted_before(tx, &entry)? {
        return Ok(before);
    }
    let wallet = super::wallet(tx, d.user)?;
    if d.amount > wallet.free {
        return Err(LedgerError::NotFree { free: wallet.free });
    }
    tx.prepare_cached("UPDATE wallets SET balance = balance - ?2 WHERE user_id = ?1")?.execute((d.user, d.amount))?;
    let posted = post(tx, &entry, wallet.balance - d.amount)?;
    if kind == LedgerKind::Reversal {
        // Everything that was paid went back: what is left is the welcome gift, and it pays only for some models (3.4).
        tx.prepare_cached(
            "UPDATE wallets SET paid = 0 WHERE user_id = ?1 AND NOT EXISTS
             (SELECT 1 FROM ledger WHERE user_id = ?1 AND kind IN ('code', 'add', 'import')) AND
             (SELECT coalesce(sum(amount), 0) FROM ledger WHERE user_id = ?1 AND kind IN ('topup', 'reversal')) <= 0",
        )?
        .execute([d.user])?;
    }
    Ok(posted)
}

/// The reference of a top-up code: the start of its hash. Row numbers of codes are used again after a delete.
pub(super) fn code_reference(hash: &[u8; 32]) -> String {
    hash[..16].iter().fold(String::from("code:"), |text, byte| text + &format!("{byte:02x}"))
}

fn public_id(tx: &Tx, user: UserId) -> Result<Id<Usr>, StoreError> {
    tx.prepare_cached("SELECT public_id FROM users WHERE id = ?1")?
        .query_row([user], |r| r.get(0))
        .optional()?
        .ok_or(StoreError::NotFound("the customer"))
}

/// The row that this source has already made. With another customer or amount it is not the same thing posted twice, but
/// a mistake that somebody has to look at.
fn posted_before(tx: &Tx, entry: &Entry<'_>) -> Result<Option<Posted>, LedgerError> {
    let sql = "SELECT id, user_id, amount, balance_after, at FROM ledger WHERE kind = ?1 AND ref = ?2";
    let before: Option<(i64, UserId, Micros, Micros, Ms)> = tx
        .prepare_cached(sql)?
        .query_row((entry.kind, &entry.reference), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .optional()?;
    let Some((id, user, amount, balance_after, at)) = before else { return Ok(None) };
    if (user, amount) != (entry.user, entry.amount) {
        tx.alert(
            format!("ledger:{}:{}", entry.kind, entry.reference),
            format!(
                "The source {} {} was already posted for another account or amount. It was refused.",
                entry.kind, entry.reference
            ),
        );
        return Err(LedgerError::Conflict);
    }
    Ok(Some(Posted { id, balance_after, at, is_new: false }))
}

fn post(tx: &Tx, entry: &Entry<'_>, balance_after: Micros) -> Result<Posted, LedgerError> {
    let id = tx
        .prepare_cached(
            "INSERT INTO ledger (user_id, at, kind, amount, balance_after, ref, actor, note_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .insert((
            entry.user,
            tx.now(),
            entry.kind,
            entry.amount,
            balance_after,
            &entry.reference,
            entry.actor,
            entry.note,
        ))?;
    if tx.is_listened(entry.user) {
        tx.emit(entry.user, Live::Balance { balance: facts::balance(tx, entry.user)? });
    }
    Ok(Posted { id, balance_after, at: tx.now(), is_new: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_3_5_a_code_is_named_by_the_first_32_hex_characters_of_its_hash() {
        let mut hash = [0u8; 32];
        hash[0] = 0xab;
        hash[15] = 0x01;
        hash[16] = 0xff;
        assert_eq!(code_reference(&hash), "code:ab000000000000000000000000000001");
    }
}
