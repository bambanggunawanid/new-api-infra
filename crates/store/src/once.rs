//! The same form or `Idempotency-Key` gives the same result: the table `once`, kept for 24 hours.

use blance_common::Ms;
use rusqlite::OptionalExtension as _;

use crate::{StoreError, Tx};

/// What makes a wish unique.
#[derive(Clone, Copy, Debug)]
pub struct Wish<'a> {
    /// `api:key`, `form:key`, `ops:add`, `ops:take`, `ops:codes` …
    pub scope: &'a str,
    /// The device, token, customer or operator that asks. Nobody else ever sees the answer.
    pub actor: &'a str,
    /// `vault.mac(Domain::FormToken, …)` of the hidden field `_once` or the header `Idempotency-Key`.
    pub token: &'a [u8; 32],
    /// A hash of everything that was wished.
    pub body_hash: &'a [u8; 32],
}

/// Whether to do it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Once {
    /// Nobody has asked before: do it now, in this transaction.
    First,
    /// It is done already. `answer` is the public id of what was made, `at` when.
    Again { answer: String, at: Ms },
    /// The same token was used for something else: 409 `idempotency_conflict`.
    Conflict,
}

/// Remembers the wish together with the id of what is about to be made, or says what came of it the first time.
///
/// `answer` must never be a secret. Make the public id first, call this, and create the thing only for [`Once::First`].
pub fn first(tx: &Tx, wish: &Wish<'_>, answer: &str) -> Result<Once, StoreError> {
    let sql = "SELECT body_hash, answer, at FROM once WHERE scope = ?1 AND actor = ?2 AND token = ?3";
    let before: Option<([u8; 32], String, Ms)> = tx
        .prepare_cached(sql)?
        .query_row((wish.scope, wish.actor, wish.token), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    if let Some((body_hash, answer, at)) = before {
        return Ok(if body_hash == *wish.body_hash { Once::Again { answer, at } } else { Once::Conflict });
    }
    tx.prepare_cached("INSERT INTO once (scope, actor, token, body_hash, answer, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?
        .execute((wish.scope, wish.actor, wish.token, wish.body_hash, answer, tx.now()))?;
    Ok(Once::First)
}
