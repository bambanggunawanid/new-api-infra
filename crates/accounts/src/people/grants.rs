//! What a customer has let in besides browsers: command line, desktop app and personal tokens. All of them end together
//! when the account is in doubt.

use blance_common::{Dev, Id, Key, KeyId, UserId};
use blance_shapes::Live;
use blance_store::journal::ClosedKind;
use blance_store::ledger;
use blance_store::names::StateBy;
use blance_store::signals::{self, Stop};
use blance_store::{StoreError, Tx, facts};

/// Ends every device and personal token of a customer. The key that a device used itself is deleted, because it lives on
/// that device. Other keys made with a device or token are paused: they may be at work in a customer's product, and one
/// press on their page starts them again.
pub(crate) fn end_all(tx: &Tx, user: UserId, reason: &str) -> Result<u32, StoreError> {
    let now = tx.now();
    let devices: Vec<Id<Dev>> = tx
        .prepare_cached(
            "UPDATE devices SET ended_at = ?2, end_reason = ?3, token_hash = NULL
             WHERE user_id = ?1 AND ended_at IS NULL RETURNING public_id",
        )?
        .query_map((user, now, reason), |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for device in &devices {
        signals::send(tx, &Stop::Device(*device))?;
    }
    let tokens = tx
        .prepare_cached("UPDATE personal_tokens SET ended_at = ?2 WHERE user_id = ?1 AND ended_at IS NULL")?
        .execute((user, now))?;
    let own: Vec<KeyId> = tx
        .prepare_cached("SELECT id FROM api_keys WHERE user_id = ?1 AND kind = 'device' AND state <> 'deleted'")?
        .query_map([user], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for key in own {
        ledger::close_key(tx, key, StateBy::System, Some(reason))?;
    }
    let made: Vec<(KeyId, Id<Key>)> = tx
        .prepare_cached(
            "UPDATE api_keys SET state = 'paused', state_by = 'system', state_reason = ?3, state_at = ?2, updated_at = ?2,
                    version = version + 1
             WHERE user_id = ?1 AND state = 'active' AND (device_id IS NOT NULL OR token_id IS NOT NULL)
             RETURNING id, public_id",
        )?
        .query_map((user, now, reason), |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (key, id) in made {
        tx.closed(ClosedKind::KeyPaused, id.to_string());
        if tx.is_listened(user) {
            tx.emit(user, Live::KeyState { key: facts::key(tx, key)? });
        }
    }
    Ok(u32::try_from(devices.len() + tokens).unwrap_or(u32::MAX))
}
