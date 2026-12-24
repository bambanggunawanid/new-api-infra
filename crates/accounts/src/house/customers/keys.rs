//! One key of a customer, from the operator's side (PAR-138). There is no way to read it here.

use blance_common::{Id, Key, KeyId, UserId, Usr};
use blance_shapes::Notice;
use blance_store::Tx;
use blance_store::journal::ClosedKind;
use blance_store::names::{KeyStatus, StateBy};
use blance_store::outbox::{self, To};
use blance_store::signals::{self, Stop};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::Subject;
use super::account::sentence;
use crate::Accounts;
use crate::house::events::{event, kind};
use crate::house::keys::show;
use crate::house::operators::{By, Told, needed_note};
use crate::house::{OpsError, keys};
use crate::text::one_line;

struct Row {
    row: KeyId,
    name: String,
    state: KeyStatus,
    state_by: Option<StateBy>,
}

fn find(tx: &Tx, user: UserId, key: Id<Key>) -> Result<Row, OpsError> {
    let sql =
        "SELECT id, name, state, state_by FROM api_keys WHERE public_id = ?1 AND user_id = ?2 AND state <> 'deleted'";
    let read =
        |r: &rusqlite::Row<'_>| Ok(Row { row: r.get(0)?, name: r.get(1)?, state: r.get(2)?, state_by: r.get(3)? });
    tx.prepare_cached(sql)?.query_row((key, user), read).optional()?.ok_or(OpsError::NotFound("The key"))
}

/// Stops a key so that its customer cannot resume it, ends what runs, and writes the journal line.
pub(crate) fn block(tx: &Tx, row: KeyId, key: Id<Key>, by: StateBy, reason: &str) -> Result<(), OpsError> {
    tx.prepare_cached(
        "UPDATE api_keys SET state = 'blocked', state_by = ?2, state_reason = ?3, state_at = ?4, updated_at = ?4,
                version = version + 1 WHERE id = ?1 AND state <> 'deleted'",
    )?
    .execute((row, by, reason, tx.now()))?;
    signals::send(tx, &Stop::Key(key))?;
    tx.closed(ClosedKind::KeyBlocked, key.to_string());
    Ok(())
}

impl Accounts {
    /// Stops one key of a customer. They read `reason` in a mail and cannot resume the key themselves.
    pub async fn block_key(
        &self,
        by: By,
        id: Id<Usr>,
        key: Id<Key>,
        reason: String,
        note: String,
    ) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            let old = find(tx, subject.user, key)?;
            if old.state == KeyStatus::Blocked {
                return Err(OpsError::refused("This key is stopped already."));
            }
            let reason = sentence(&reason, "reason")?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            block(tx, old.row, key, StateBy::Operator, &reason)?;
            event(tx, subject.user, kind::KEY_BLOCKED, None, &json!({"key_id": key, "key_name": old.name}))?;
            let notice = Notice::KeyBlocked { key_id: key, key_name: old.name, reason };
            outbox::push(tx, To::Customer(subject.user), &notice, &format!("blocked:{key}:{}", tx.now().get()))?;
            show(tx, subject.user, old.row)?;
            let told = Told::change(json!({"state": old.state}), json!({"state": "blocked"})).noted(note);
            acting.log(tx, "key.blocked", ("key", &key.to_string()), told)
        })
        .await
    }

    /// Lets a stopped key work again, with a fresh code; staff only one that they stopped themselves. When an operator stopped the whole account, that stays. A key that
    /// was found in public never works again: whoever copied it still has it, and the customer makes a new one.
    pub async fn allow_key(&self, by: By, id: Id<Usr>, key: Id<Key>, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            let old = find(tx, subject.user, key)?;
            if old.state != KeyStatus::Blocked {
                return Err(OpsError::refused("This key is not stopped by us."));
            }
            if old.state_by == Some(StateBy::System) {
                return Err(OpsError::refused(
                    "This key was found in public, so it stays stopped. The customer makes a new one.",
                ));
            }
            acting.may_lift(tx, "key.blocked", ("key", &key.to_string()))?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            tx.prepare_cached(
                "UPDATE api_keys SET state = 'active', state_by = 'operator', state_reason = NULL, state_at = ?2,
                        updated_at = ?2, version = version + 1 WHERE id = ?1",
            )?
            .execute((old.row, tx.now()))?;
            show(tx, subject.user, old.row)?;
            let told = Told::change(json!({"state": "blocked"}), json!({"state": "active"})).noted(note);
            acting.log(tx, "key.allowed", ("key", &key.to_string()), told)
        })
        .await
    }

    /// A key was found in public: stops it for good and tells the customer where. `false`: it is not one of ours, or it was
    /// stopped for this already.
    pub async fn key_is_public(&self, key: blance_common::Secret<String>, place: String) -> Result<bool, OpsError> {
        self.store()
            .write(move |tx| {
                let Some(row) = keys::find_key(tx, &key)? else { return Ok(false) };
                let sql = "SELECT user_id, public_id, name, cap_period FROM api_keys
                           WHERE id = ?1 AND NOT (state = 'blocked' AND state_by = 'system')";
                let read = |r: &rusqlite::Row<'_>| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, blance_store::names::Word<_>>(3)?.0))
                };
                let found = tx.prepare_cached(sql)?.query_row([row], read).optional()?;
                let Some((user, id, name, cap_period)): Option<(UserId, Id<Key>, String, _)> = found else {
                    return Ok(false);
                };
                let place = one_line(&place, 300);
                block(tx, row, id, StateBy::System, "it was found in public")?;
                event(tx, user, kind::KEY_BLOCKED, None, &json!({"key_id": id, "key_name": name, "why": "public"}))?;
                let notice = Notice::KeyLeaked { key_id: id, key_name: name, place, cap_period };
                outbox::push(tx, To::Customer(user), &notice, &format!("leaked:{id}"))?;
                show(tx, user, row)?;
                let id = id.to_string();
                crate::audit(tx, &crate::Entry::new(crate::Actor::System("leaks"), "key.blocked", ("key", &id)))?;
                Ok(true)
            })
            .await
    }
}
