use blance_common::{KeyId, RequestId, UserId};
use blance_money::Micros;
use blance_shapes::Live;
use rusqlite::OptionalExtension as _;

use super::period::Span;
use crate::names::Word;
use crate::{StoreError, Tx, facts};

/// What became of a hold when the real size of the input was known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resized {
    /// The hold is this large now.
    Done { hold: Micros },
    /// The difference is not worth a change.
    Kept { hold: Micros },
    /// Key or balance have no room for the raise. Cancel the provider call, and settle in this same transaction with
    /// [`Ending::Stopped`](super::Ending::Stopped), the code `input_larger_than_reserved` and
    /// [`Bill::Us`](super::Bill::Us).
    NoRoom { hold: Micros, room: Micros },
    /// The request holds nothing any more: it was settled, or released because this server was taken for dead.
    Gone,
}

/// Whether a hold should follow the real input: more than Rp 50 and more than 20 % away (3.3). Ask before writing.
pub fn is_worth_resizing(hold: Micros, amount: Micros) -> bool {
    let difference = i128::from(hold.get()) - i128::from(amount.get());
    let difference = difference.abs();
    difference > i128::from(Micros::rupiah(50).get()) && difference * 5 > i128::from(hold.get())
}

/// Sets the hold of a running request to `amount`: what the reported input costs, plus the output limit at its dearest.
///
/// A raise must fit into `max(0, min(balance − held, cap − spent − held))`, and a hold of an earlier period of the key is
/// never raised.
pub fn resize(tx: &Tx, request: RequestId, amount: Micros) -> Result<Resized, StoreError> {
    let sql = "SELECT h.amount, h.user_id, h.key_id, h.created_at, w.balance - w.held, k.cap - k.spent - k.held,
                      k.cap_period, k.period_start, k.created_at, k.last_used_at
               FROM holds h JOIN api_keys k ON k.id = h.key_id JOIN wallets w ON w.user_id = h.user_id
               WHERE h.request_id = ?1";
    let found: Option<(Micros, UserId, KeyId, bool, Micros, Micros)> = tx
        .prepare_cached(sql)?
        .query_row([request], |r| {
            let span = Span {
                period: r.get::<_, Word<_>>(6)?.0,
                start: r.get(7)?,
                created_at: r.get(8)?,
                last_used_at: r.get(9)?,
            };
            let in_period = span.contains(r.get(3)?);
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, in_period, r.get(4)?, r.get(5)?))
        })
        .optional()?;
    let Some((hold, user, key, in_period, free, under_cap)) = found else { return Ok(Resized::Gone) };
    let amount = amount.max(Micros::ZERO);
    if !is_worth_resizing(hold, amount) {
        return Ok(Resized::Kept { hold });
    }
    let room = if in_period { free.min(under_cap).max(Micros::ZERO) } else { Micros::ZERO };
    if amount.minus_or_zero(hold) > room {
        return Ok(Resized::NoRoom { hold, room });
    }
    let more = amount - hold;
    tx.prepare_cached("UPDATE holds SET amount = ?2 WHERE request_id = ?1")?.execute((request, amount))?;
    tx.prepare_cached("UPDATE requests SET hold_last = ?2 WHERE id = ?1")?.execute((request, amount))?;
    tx.prepare_cached("UPDATE wallets SET held = held + ?2 WHERE user_id = ?1")?.execute((user, more))?;
    tx.prepare_cached("UPDATE api_keys SET held = held + ?2 WHERE id = ?1")?.execute((key, more))?;
    if tx.is_listened(user) {
        tx.emit(user, Live::Balance { balance: facts::balance(tx, user)? });
    }
    Ok(Resized::Done { hold: amount })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_3_3_a_hold_follows_only_differences_above_50_rupiah_and_20_percent() {
        let rp = Micros::rupiah;
        assert!(!is_worth_resizing(rp(200), rp(150)), "exactly Rp 50");
        assert!(is_worth_resizing(rp(200), rp(149)));
        assert!(!is_worth_resizing(rp(1_000), rp(800)), "exactly 20 %");
        assert!(is_worth_resizing(rp(1_000), rp(799)));
        assert!(is_worth_resizing(rp(1_000), rp(1_201)));
        assert!(!is_worth_resizing(rp(10), Micros::ZERO), "everything, but only Rp 10");
        assert!(is_worth_resizing(Micros::ZERO, Micros::new(i64::MAX)));
    }
}
