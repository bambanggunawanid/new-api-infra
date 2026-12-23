use blance_common::{Id, Key as KeyRef, KeyId, Ms, Secret, UserId};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::{CapPeriod, KeyKind, KeyState, Live};
use blance_vault::{Domain, Purpose};
use rusqlite::{OptionalExtension as _, Row};

use super::period;
use crate::journal::ClosedKind;
use crate::names::{KeyStatus, StateBy, Word};
use crate::{Conn, StoreError, Tx, facts, places};

/// The money of a key as it is at one moment. Pages, API, command line and bot never compute any of it themselves (3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyMoney {
    pub cap: Micros,
    pub period: CapPeriod,
    /// In the current period.
    pub spent: Micros,
    /// Held by running requests, also by those that began in an earlier period.
    pub held: Micros,
    /// Cap less spent and held, never below zero.
    pub left: Micros,
    /// Since the key was made.
    pub spent_ever: Micros,
    pub period_start: Ms,
    /// `None` for the period `total`.
    pub period_end: Option<Ms>,
    pub state: KeyState,
    /// It was deleted. Its numbers still count, for example against the allowance of the token that made it.
    pub deleted: bool,
}

/// The columns of `api_keys k` that [`read_money`] reads, in its order.
pub(crate) const MONEY: &str = "k.cap, k.cap_period, k.period_start, k.spent, k.held, k.spent_ever, k.stopped_at, k.state, k.expires_at, \
     k.last_used_at, k.created_at";

/// Reads the columns of [`MONEY`], the first of which is `at`. A period that is over is over here too, although the row
/// says so only after the next request.
pub(crate) fn read_money(row: &Row<'_>, at: usize, now: Ms) -> rusqlite::Result<KeyMoney> {
    let (cap, period) = (row.get(at)?, row.get::<_, Word<CapPeriod>>(at + 1)?.0);
    let (since, held, spent_ever) = (row.get(at + 2)?, row.get(at + 4)?, row.get(at + 5)?);
    let (stopped_at, expires_at): (Option<Ms>, Option<Ms>) = (row.get(at + 6)?, row.get(at + 8)?);
    let (last_used_at, created_at): (Option<Ms>, Ms) = (row.get(at + 9)?, row.get(at + 10)?);
    let status: KeyStatus = row.get(at + 7)?;
    let moment = period::moment(now, created_at, last_used_at);
    let started = period::due(period, created_at, since, moment);
    let spent = if started.is_some() { Micros::ZERO } else { row.get(at + 3)? };
    let stopped = stopped_at.is_some() && started.is_none();
    Ok(KeyMoney {
        cap,
        period,
        spent,
        held,
        left: cap.minus_or_zero(spent.saturating_add(held)),
        spent_ever,
        period_start: started.unwrap_or(since),
        period_end: period::end(period, moment),
        state: match status {
            KeyStatus::Blocked | KeyStatus::Deleted => KeyState::Blocked,
            KeyStatus::Paused => KeyState::Paused,
            KeyStatus::Active if expires_at.is_some_and(|at| at <= now) => KeyState::Expired,
            KeyStatus::Active if stopped || is_at_cap(cap, spent) => KeyState::AtCap,
            KeyStatus::Active if is_near_cap(cap, spent) => KeyState::NearCap,
            KeyStatus::Active if last_used_at.is_none() => KeyState::Unused,
            KeyStatus::Active => KeyState::Working,
        },
        deleted: status == KeyStatus::Deleted,
    })
}

/// Less than Rp 1 of the cap is left.
pub(super) fn is_at_cap(cap: Micros, spent: Micros) -> bool {
    cap.minus_or_zero(spent) < Micros::rupiah(1)
}

/// 80 % or more of the cap is spent.
pub(super) fn is_near_cap(cap: Micros, spent: Micros) -> bool {
    i128::from(spent.get()) * 5 >= i128::from(cap.get()) * 4
}

/// The only way to read a key's money.
pub fn key_money(c: &Conn, key: KeyId, now: Ms) -> Result<KeyMoney, StoreError> {
    c.prepare_cached(&format!("SELECT {MONEY} FROM api_keys k WHERE k.id = ?1"))?
        .query_row([key], |r| read_money(r, 0, now))
        .optional()?
        .ok_or(StoreError::NotFound("the key"))
}

/// A key to be made.
#[derive(Clone, Debug)]
pub struct AddKey {
    pub id: Id<KeyRef>,
    pub user: UserId,
    pub kind: KeyKind,
    pub name: String,
    /// Which pattern and colour it has everywhere.
    pub tile: u32,
    /// The whole key. It is stored sealed and as a hash.
    pub secret: Secret<String>,
    /// `sk-blc-7Kq2`
    pub shown_prefix: String,
    pub shown_last4: String,
    pub cap: Micros,
    pub period: CapPeriod,
    pub expires_at: Option<Ms>,
    /// `None`: every model.
    pub models: Option<Vec<String>>,
    /// Networks in the form `203.0.113.0/24`. `None`: every address.
    pub addresses: Option<Vec<String>>,
    /// Row number of the device whose token made it.
    pub device: Option<i64>,
    /// Row number of the personal token that made it.
    pub token: Option<i64>,
    /// Only for keys from the old gateway: what they have spent there.
    pub spent: Micros,
}

/// Makes a key. Its hash is `mac(Domain::ApiKey, key)`: look keys up with `vault.macs(Domain::ApiKey, key)`.
pub fn add_key(tx: &Tx, key: &AddKey) -> Result<KeyId, StoreError> {
    check_cap(key.cap)?;
    if key.spent.is_negative() {
        return Err(StoreError::Refused("a key cannot have spent less than nothing"));
    }
    // The sealed value names the row it belongs to, so the number is needed first. Rows of keys are never deleted, and
    // nobody else writes now: the number is free.
    let id = KeyId(tx.prepare_cached("SELECT coalesce(max(id), 0) + 1 FROM api_keys")?.query_row((), |r| r.get(0))?);
    let secret = key.secret.expose().as_bytes();
    let sealed = tx.seal(Purpose::Customer, &places::api_key(id, key.user), secret)?;
    let hash = tx.vault().mac(Domain::ApiKey, secret);
    let json = |list: &Option<Vec<String>>| list.as_ref().map(|list| serde_json::json!(list).to_string());
    let now = tx.now();
    let period_start = period::start(key.period, now, now);
    tx.prepare_cached(
        "INSERT INTO api_keys (id, public_id, user_id, kind, name, tile, lookup_hash, secret_enc, shown_prefix,
                               shown_last4, cap, cap_period, period_start, spent, spent_ever, expires_at, models, ip_nets,
                               device_id, token_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?20)",
    )?
    .execute(rusqlite::params![
        id,
        key.id,
        key.user,
        Word(key.kind),
        key.name,
        key.tile,
        hash,
        sealed,
        key.shown_prefix,
        key.shown_last4,
        key.cap,
        Word(key.period),
        period_start,
        key.spent,
        key.expires_at,
        json(&key.models),
        json(&key.addresses),
        key.device,
        key.token,
        now,
    ])?;
    tell(tx, key.user, id)?;
    Ok(id)
}

/// Changes cap and period; takes effect with the next request (3.4). Any cap above 0 is accepted, also one below what was
/// spent: the key is then simply at its cap. Counts `version` up, like every change that a person makes to a key.
pub fn set_cap(tx: &Tx, key: KeyId, cap: Micros, period: CapPeriod, now: Ms) -> Result<KeyMoney, StoreError> {
    check_cap(cap)?;
    let old = Before::read(tx, key)?;
    let moment = period::moment(now, old.created_at, old.last_used_at);
    let (start, spent) = if period == old.period {
        period::due(period, old.created_at, old.period_start, moment)
            .map_or((old.period_start, old.spent), |start| (start, Micros::ZERO))
    } else if period == CapPeriod::Total {
        (old.created_at, old.spent_ever)
    } else {
        let start = period::start(period, old.created_at, moment);
        (start, spent_since(tx, old.user, key, start)?)
    };
    tx.prepare_cached(
        "UPDATE api_keys SET cap = ?2, cap_period = ?3, period_start = ?4, spent = ?5, near_told_at = NULL,
                stopped_at = NULL, updated_at = ?6, version = version + 1 WHERE id = ?1",
    )?
    .execute((key, cap, Word(period), start, spent, tx.now()))?;
    tell(tx, old.user, key)?;
    key_money(tx, key, now)
}

/// What [`set_cap`] has to know about a key.
struct Before {
    user: UserId,
    period: CapPeriod,
    period_start: Ms,
    spent: Micros,
    spent_ever: Micros,
    created_at: Ms,
    last_used_at: Option<Ms>,
}

impl Before {
    fn read(tx: &Tx, key: KeyId) -> Result<Self, StoreError> {
        let sql = "SELECT user_id, cap_period, period_start, spent, spent_ever, created_at, last_used_at
                   FROM api_keys WHERE id = ?1";
        tx.prepare_cached(sql)?
            .query_row([key], |r| {
                Ok(Self {
                    user: r.get(0)?,
                    period: r.get::<_, Word<_>>(1)?.0,
                    period_start: r.get(2)?,
                    spent: r.get(3)?,
                    spent_ever: r.get(4)?,
                    created_at: r.get(5)?,
                    last_used_at: r.get(6)?,
                })
            })
            .optional()?
            .ok_or(StoreError::NotFound("the key"))
    }
}

/// The cost of a key's requests since a period began. The hourly totals say it faster than the requests and just as
/// exactly: periods begin at a full hour, and before a key was made it had no requests.
fn spent_since(tx: &Tx, user: UserId, key: KeyId, start: Ms) -> Result<Micros, StoreError> {
    let hour = Ms::new(start.get() - start.get().rem_euclid(super::settle::HOUR));
    let sql = "SELECT coalesce(sum(cost), 0) FROM usage_hours WHERE user_id = ?1 AND hour >= ?2 AND key_id = ?3";
    Ok(tx.prepare_cached(sql)?.query_row((user, hour, key), |r| r.get(0))?)
}

/// Deletes a key: it never works again and its secret is gone. Its row stays for old requests. What runs now is still
/// settled; send a signal to stop it. `false`: it was deleted before.
pub fn close_key(tx: &Tx, key: KeyId, by: StateBy, reason: Option<&str>) -> Result<bool, StoreError> {
    let sql = "UPDATE api_keys SET state = 'deleted', secret_enc = NULL, lookup_hash = NULL, state_by = ?2,
                      state_reason = ?3, state_at = ?4, updated_at = ?4, version = version + 1
               WHERE id = ?1 AND state <> 'deleted' RETURNING user_id, public_id";
    let gone: Option<(UserId, Id<KeyRef>)> =
        tx.prepare_cached(sql)?.query_row((key, by, reason, tx.now()), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if let Some((user, id)) = gone {
        tx.closed(ClosedKind::KeyDeleted, id.to_string());
        tx.emit(user, Live::KeyDeleted { key_id: id });
    }
    Ok(gone.is_some())
}

fn check_cap(cap: Micros) -> Result<(), StoreError> {
    if cap.is_positive() && cap <= MAX_AMOUNT {
        Ok(())
    } else {
        Err(StoreError::Refused("a cap is above 0 and at most Rp 1.000.000.000"))
    }
}

/// Sends the key as it is now to whoever watches.
pub(super) fn tell(tx: &Tx, user: UserId, key: KeyId) -> Result<(), StoreError> {
    if tx.is_listened(user) {
        tx.emit(user, Live::KeyState { key: facts::key(tx, key)? });
    }
    Ok(())
}
