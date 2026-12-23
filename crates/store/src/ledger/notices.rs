use blance_common::{Id, Key, Ms, UserId, Usr};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Notice};

use crate::outbox::{self, To};
use crate::{StoreError, Tx};

/// What a notice about a cap says.
pub(super) struct Cap<'a> {
    pub user: UserId,
    pub key_id: Id<Key>,
    pub key_name: &'a str,
    pub cap: Micros,
    pub period: CapPeriod,
    pub period_start: Ms,
}

impl Cap<'_> {
    /// Once in each period and for each cap (3.4).
    fn dedupe(&self, level: &str) -> String {
        format!("{level}:{}:{}:{}", self.key_id, self.period_start.get(), self.cap.get())
    }

    /// 80 % is spent.
    pub fn near(&self, tx: &Tx, spent: Micros) -> Result<(), StoreError> {
        let notice = Notice::KeyNearCap {
            key_id: self.key_id,
            key_name: self.key_name.to_owned(),
            spent_idr_micro: spent,
            cap_idr_micro: self.cap,
            cap_period: self.period,
        };
        push(tx, self.user, &notice, &self.dedupe("cap80"))
    }

    /// Nothing is left, or a request was refused for the cap.
    pub fn reached(&self, tx: &Tx) -> Result<(), StoreError> {
        let notice = Notice::KeyAtCap {
            key_id: self.key_id,
            key_name: self.key_name.to_owned(),
            cap_idr_micro: self.cap,
            cap_period: self.period,
        };
        push(tx, self.user, &notice, &self.dedupe("cap100"))
    }
}

/// The balance has fallen below the customer's own level.
pub(super) fn low_balance(tx: &Tx, user: UserId, user_id: Id<Usr>, balance: Micros) -> Result<(), StoreError> {
    let notice = Notice::LowBalance { balance_idr_micro: balance };
    push(tx, user, &notice, &format!("low:{user_id}:{}", tx.now().get()))
}

/// A notice that cannot be written, for example because an address does not open, must never stop the money.
fn push(tx: &Tx, user: UserId, notice: &Notice, dedupe: &str) -> Result<(), StoreError> {
    if let Err(error) = tx.attempt(|tx| outbox::push(tx, To::Customer(user), notice, dedupe))? {
        tracing::error!(kind = notice.kind().as_str(), %error, "a notice could not be queued");
    }
    Ok(())
}
