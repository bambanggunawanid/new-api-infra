use blance_common::{Id, Key as KeyRef, KeyId, Ms, Req};
use blance_shapes::{Key, KeyChange, KeySwitch};
use blance_store::journal::ClosedKind;
use blance_store::ledger::{self, KeyMoney};
use blance_store::names::{KeyStatus, StateBy};
use blance_store::signals::{self, Stop};
use blance_store::{StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::{Door, Field, KeyError, Row, limits, show};
use crate::house::events::{self, kind};
use crate::{Accounts, Visit};

impl Accounts {
    /// Changes what is present in `change` (PAR-056 to PAR-058); in force with the next request.
    ///
    /// `change.version` must be the one the caller has seen. Only a pause is done whatever the version is: stopping must
    /// not fail because somebody else has just changed the name.
    pub async fn update_key(&self, door: impl Into<Door>, id: Id<KeyRef>, change: KeyChange) -> Result<Key, KeyError> {
        let door = door.into();
        self.store().write(move |tx| update(tx, &door, id, &change)).await
    }

    /// Pauses a key at once. Running requests finish, unless `stop_running` ends them too.
    pub async fn pause_key(&self, door: impl Into<Door>, id: Id<KeyRef>, stop_running: bool) -> Result<Key, KeyError> {
        let change = KeyChange { switch: Some(KeySwitch::Paused), stop_running, ..KeyChange::default() };
        self.update_key(door, id, change).await
    }

    /// Ends the running requests of a key; the key itself stays as it is. They are charged for what was delivered.
    pub async fn stop_key_requests(&self, door: impl Into<Door>, id: Id<KeyRef>) -> Result<(), KeyError> {
        let door = door.into();
        self.store()
            .write(move |tx| {
                let door = door.checked(tx)?;
                let key = Row::of(tx, door.user(), id)?;
                Ok(signals::send(tx, &Stop::Key(key.id))?)
            })
            .await
    }

    /// Ends one running request of this customer. `false`: it had ended already.
    pub async fn stop_request(&self, visit: &Visit, id: Id<Req>) -> Result<bool, KeyError> {
        let user = visit.customer.user;
        self.store()
            .write(move |tx| {
                let sql = "SELECT state = 'running' FROM requests WHERE public_id = ?1 AND user_id = ?2";
                let runs: Option<bool> = tx.prepare_cached(sql)?.query_row((id, user), |r| r.get(0)).optional()?;
                let runs = runs.ok_or(KeyError::NotFound)?;
                if runs {
                    signals::send(tx, &Stop::Request(id))?;
                }
                Ok(runs)
            })
            .await
    }

    /// Deletes a key for good (PAR-059). What runs with it is stopped; its name and its usage stay in the lists.
    pub async fn delete_key(&self, door: impl Into<Door>, id: Id<KeyRef>) -> Result<(), KeyError> {
        let door = door.into();
        self.store()
            .write(move |tx| {
                let door = door.checked(tx)?;
                let key = Row::of(tx, door.user(), id)?;
                close(tx, key.row, id, StateBy::Customer, None)?;
                let detail = json!({"key_id": id, "key_name": key.name, "by": door.name()});
                Ok(events::event(tx, door.user(), kind::KEY_DELETED, door.network(), &detail)?)
            })
            .await
    }
}

/// Deletes a key and ends what runs with it.
pub(crate) fn close(tx: &Tx, row: KeyId, id: Id<KeyRef>, by: StateBy, why: Option<&str>) -> Result<(), StoreError> {
    if ledger::close_key(tx, row, by, why)? {
        signals::send(tx, &Stop::Key(id))?;
    }
    Ok(())
}

/// `api_keys.state_reason` of a pause by the bot begins with this; the link's id follows. The bot may take back its own
/// pause and no other (30-accounts.md 17).
pub(crate) const FROM_TELEGRAM: &str = "telegram:";

/// Pauses a key. Everything that pauses one comes through here, so the journal always hears of it. `false`: it was paused
/// already.
pub(crate) fn pause(tx: &Tx, row: KeyId, id: Id<KeyRef>, by: StateBy, why: Option<&str>) -> Result<bool, StoreError> {
    let sql = "UPDATE api_keys SET state = 'paused', state_by = ?2, state_reason = ?3, state_at = ?4, updated_at = ?4,
                      version = version + 1 WHERE id = ?1 AND state = 'active'";
    if tx.prepare_cached(sql)?.execute((row, by, why, tx.now()))? == 1 {
        tx.closed(ClosedKind::KeyPaused, id.to_string());
        return Ok(true);
    }
    // Somebody else wants it paused too, so the bot must not undo its pause any more. When that is another person in the
    // bot, neither of them can: the website is left.
    let sql = "UPDATE api_keys SET state_by = ?2, state_reason = ?3, state_at = ?4, updated_at = ?4, version = version + 1
               WHERE id = ?1 AND state = 'paused' AND substr(state_reason, 1, length(?5)) = ?5 AND state_reason IS NOT ?6";
    let kept = why.filter(|why| !why.starts_with(FROM_TELEGRAM));
    tx.prepare_cached(sql)?.execute((row, by, kept, tx.now(), FROM_TELEGRAM, why))?;
    Ok(false)
}

fn update(tx: &Tx, door: &Door, id: Id<KeyRef>, change: &KeyChange) -> Result<Key, KeyError> {
    let door = &door.checked(tx)?;
    let user = door.user();
    let key = Row::of(tx, user, id)?;
    let pause = KeyChange {
        version: change.version,
        switch: Some(KeySwitch::Paused),
        stop_running: change.stop_running,
        ..KeyChange::default()
    };
    if key.version != change.version && *change != pause {
        return Err(KeyError::VersionConflict);
    }

    let wanted = Wanted::check(tx, &key, change)?;
    let before = ledger::key_money(tx, key.row, tx.now())?;
    // The cap first: the ledger tells the streams about it, and may not name a version that never comes to be.
    let after = set_cap(tx, &key, change, &before)?;
    let mut more = apply(tx, &key, &wanted, change)?;
    if widens(&before, &after) {
        more.push("cap raised");
    }
    if !more.is_empty() {
        door.may_widen(tx, Some(&key))?;
    }
    for what in more {
        events::tell_key(tx, user, kind::KEY_WIDER, door.network(), (id, &wanted.name), what, door.name())?;
    }
    switch_off(tx, door, &key, change)?;
    one_step(tx, &key)?;
    Ok(show(tx, user, key.row)?)
}

/// One change is one step of the version, whatever it has touched. A program whose answer was lost knows by it whether the
/// change was its own.
fn one_step(tx: &Tx, before: &Row) -> Result<(), StoreError> {
    let sql = "UPDATE api_keys SET version = ?2 WHERE id = ?1 AND version > ?2";
    tx.prepare_cached(sql)?.execute((before.row, before.version + 1))?;
    Ok(())
}

/// The key as it is to be, apart from its cap.
struct Wanted {
    name: String,
    models: Option<Vec<String>>,
    addresses: Option<Vec<String>>,
    expires_at: Option<Ms>,
}

impl Wanted {
    fn check(tx: &Tx, key: &Row, change: &KeyChange) -> Result<Self, KeyError> {
        let mut wrong: Vec<Field> = Vec::new();
        let mut note = |field: Field| wrong.push(field);
        let name = change.name.as_ref().map_or_else(|| Ok(key.name.clone()), |name| limits::name(name));
        let name = name.map_err(&mut note).unwrap_or_default();
        if let Some(cap) = change.cap_idr_micro {
            limits::check_cap(cap).unwrap_or_else(&mut note);
        }
        let known = key.models.as_deref().unwrap_or_default();
        let models = match &change.models {
            Some(list) => list.as_ref().map(|list| limits::models(tx, list, known)).transpose(),
            None => Ok(key.models.clone()),
        };
        let models = models.map_err(&mut note).unwrap_or_default();
        let addresses = match &change.addresses {
            Some(list) => list.as_ref().map(|list| limits::addresses(list)).transpose(),
            None => Ok(key.addresses.clone()),
        };
        let addresses = addresses.map_err(&mut note).unwrap_or_default();
        let expires_at = match change.expires_at {
            // A form sends the date back that it was given; only another one must be in the future.
            Some(at) if at != key.expires_at => at.map(|at| limits::expires(at, tx.now())).transpose(),
            _ => Ok(key.expires_at),
        };
        let expires_at = expires_at.map_err(&mut note).unwrap_or_default();
        if !wrong.is_empty() {
            return Err(KeyError::Wrong(wrong));
        }
        Ok(Self { name, models, addresses, expires_at })
    }
}

/// Higher, or again more often; or it lets more be spent now than before, which a change of the period can do.
fn widens(before: &KeyMoney, after: &KeyMoney) -> bool {
    limits::more_cap((before.cap, before.period), (after.cap, after.period)) || after.left > before.left
}

/// Writes name, limits and a resumed state. Returns what lets more be spent, in the words of the mail.
fn apply(tx: &Tx, key: &Row, wanted: &Wanted, change: &KeyChange) -> Result<Vec<&'static str>, KeyError> {
    let mut more = Vec::new();
    if limits::more_models(key.models.as_deref(), wanted.models.as_deref())
        || limits::more_addresses(key.addresses.as_deref(), wanted.addresses.as_deref())
        || limits::later_end(key.expires_at, wanted.expires_at)
    {
        more.push("limit removed");
    }
    let is_new = wanted.name != key.name
        || wanted.models != key.models
        || wanted.addresses != key.addresses
        || wanted.expires_at != key.expires_at;
    if is_new {
        let json = |list: &Option<Vec<String>>| list.as_ref().map(|list| json!(list).to_string());
        tx.prepare_cached(
            "UPDATE api_keys SET name = ?2, models = ?3, ip_nets = ?4, expires_at = ?5, updated_at = ?6,
                    version = version + 1 WHERE id = ?1",
        )?
        .execute((
            key.row,
            &wanted.name,
            json(&wanted.models),
            json(&wanted.addresses),
            wanted.expires_at,
            tx.now(),
        ))?;
    }
    if change.switch == Some(KeySwitch::Working) {
        match key.status {
            KeyStatus::Blocked => return Err(KeyError::StoppedByUs),
            KeyStatus::Paused => {
                tx.prepare_cached(
                    "UPDATE api_keys SET state = 'active', state_by = 'customer', state_reason = NULL, state_at = ?2,
                            updated_at = ?2, version = version + 1 WHERE id = ?1",
                )?
                .execute((key.row, tx.now()))?;
                more.push("running again");
            }
            KeyStatus::Active | KeyStatus::Deleted => {}
        }
    }
    Ok(more)
}

fn set_cap(tx: &Tx, key: &Row, change: &KeyChange, before: &KeyMoney) -> Result<KeyMoney, KeyError> {
    let cap = change.cap_idr_micro.unwrap_or(before.cap);
    let period = change.cap_period.unwrap_or(before.period);
    if (cap, period) == (before.cap, before.period) {
        return Ok(*before);
    }
    Ok(ledger::set_cap(tx, key.row, cap, period, tx.now())?)
}

/// Pauses the key and stops what runs, when that was asked for.
fn switch_off(tx: &Tx, door: &Door, key: &Row, change: &KeyChange) -> Result<(), KeyError> {
    if change.switch == Some(KeySwitch::Paused) && pause(tx, key.row, key.id, StateBy::Customer, None)? {
        let detail = json!({"key_id": key.id, "key_name": key.name, "by": door.name()});
        events::event(tx, door.user(), kind::KEY_PAUSED, door.network(), &detail)?;
    }
    if change.stop_running {
        signals::send(tx, &Stop::Key(key.id))?;
    }
    Ok(())
}
