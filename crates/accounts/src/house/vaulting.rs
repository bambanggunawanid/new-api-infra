//! The paper copy of the master key, and new keys for everything that is sealed or hashed (accounts.md 3.2 and 9.3).
//!
//! A new data key counts at once: new values are sealed with it, old ones still open. A job then seals everything again in
//! portions of 200 rows. A day after the last old value is gone, the old key is thrown away. Old keys for hashes stay:
//! nobody can hash the token of a signed-in device again, only look it up.

mod columns;

use std::time::Duration;

use blance_common::{KeyId, Ms, UserId};
use blance_store::ring::{self, RingKey};
use blance_store::{Conn, StoreError, Tx, places, settings};
use blance_vault::{Domain, Purpose};
use serde_json::{Value, json};

use super::OpsError;
use super::operators::{By, Told};
use crate::Accounts;

const PORTION: u32 = 200;
/// Rows in `settings` that the program keeps for itself.
const COPY: &str = "vault.copy_confirmed";
const RESEAL: &str = "vault.reseal";
/// A pass that found nothing is repeated after this time: another server may have used the old key for a last second.
const AGAIN: Duration = Duration::from_secs(60 * 60);
/// An old key goes this long after the change.
const KEEP_OLD: Duration = Duration::from_secs(24 * 60 * 60);

/// What `keys status` and the page Health show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultStatus {
    pub master_version: i64,
    /// First 8 characters of the hash of the master key; the same stands on the paper copy.
    pub fingerprint: String,
    /// When somebody last typed the fingerprint from the paper copy of this key. `None`: never, and the owner must do it.
    pub copy_confirmed_at: Option<Ms>,
    pub keys: Vec<RingKey>,
    /// Values that still wait to be sealed with a new key.
    pub waiting: u64,
    /// Values that did not open when everything was sealed again the last time. Somebody has to look at them.
    pub closed: u64,
}

/// What one pass over the sealed values did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resealed {
    pub values: u64,
    /// API keys that can be found with the new key for hashes.
    pub hashes: u64,
    /// Values that do not open any more, for example of a provider that has moved. They are left as they are.
    pub closed: u64,
}

impl Accounts {
    /// Everything about the keys that seal and hash, for `keys status` and the page Health.
    pub async fn vault_status(&self) -> Result<VaultStatus, StoreError> {
        self.store().read(status).await
    }

    /// `keys confirm-copy`: the person reads the fingerprint from the paper, not from the screen (accounts.md 9.3).
    pub async fn confirm_master_copy(&self, by: By, typed: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let (version, fingerprint) = ring::master(tx);
            if typed.trim().to_lowercase() != fingerprint {
                return Err(OpsError::wrong(
                    "fingerprint",
                    "This is not the fingerprint of the master key in use. Compare the paper copy with the settings of the server.",
                ));
            }
            Self::remember(tx, COPY, &json!({"fingerprint": fingerprint, "at": tx.now()}))?;
            acting.log(tx, "vault.copy_confirmed", ("master_key", &version.to_string()), Told::default())
        })
        .await
    }

    /// `keys rewrap`: wraps every data key with the first key of `CORE_MASTER_KEYS`. When this has returned, the older master
    /// key is not needed any more. Returns how many data keys had to be wrapped again.
    pub async fn rewrap_data_keys(&self, by: By) -> Result<u32, OpsError> {
        self.act(by, |tx, acting| {
            acting.owner()?;
            acting.stepped()?;
            let changed = ring::rewrap(tx)?;
            let (version, _) = ring::master(tx);
            let told = Told::new(json!({"data_keys": changed}));
            acting.log(tx, "vault.rewrapped", ("master_key", &version.to_string()), told)?;
            Ok(changed)
        })
        .await
    }

    /// `keys rotate <purpose>`: makes a new data key. The job does the rest; [`Accounts::reseal`] does it at once.
    pub async fn rotate_data_key(&self, by: By, purpose: Purpose) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            if purpose == Purpose::Identity {
                return Err(OpsError::refused(
                    "The key for identities is never changed: barred people and names at providers depend on it.",
                ));
            }
            acting.stepped()?;
            ring::rotate(tx, purpose)?;
            Self::remember(tx, RESEAL, &json!({"since": tx.now(), "next": tx.now()}))?;
            acting.log(tx, "vault.rotated", ("data_key", purpose.as_str()), Told::default())
        })
        .await
    }

    /// Seals and hashes again whatever still uses an old key. Safe to repeat and to stop at any moment.
    pub async fn reseal(&self) -> Result<Resealed, StoreError> {
        let mut done = Resealed::default();
        for column in columns::ALL {
            let mut closed = 0;
            loop {
                let (sealed, unreadable, more) =
                    self.store().write(move |tx| columns::reseal(tx, column, closed, PORTION)).await?;
                done.values += u64::from(sealed);
                closed += unreadable;
                if !more {
                    break;
                }
            }
            done.closed += u64::from(closed);
        }
        let mut after = Some(KeyId(0));
        while let Some(last) = after {
            let (changed, closed, next) = self.store().write(move |tx| rehash(tx, last)).await?;
            done.hashes += u64::from(changed);
            done.closed += u64::from(closed);
            after = next;
        }
        Ok(done)
    }

    /// The job behind [`Accounts::rotate_data_key`].
    pub(crate) async fn reseal_when_due(&self) -> Result<(), StoreError> {
        let marker = self.store().read(|c| settings::recall(c, RESEAL)).await?.unwrap_or_default();
        let time = |name: &str| marker.get(name).and_then(Value::as_str).and_then(Ms::parse);
        let (Some(since), Some(next)) = (time("since"), time("next")) else { return Ok(()) };
        if self.store().now() < next {
            return Ok(());
        }
        let done = self.reseal().await?;
        if done.closed > 0 {
            tracing::warn!(values = done.closed, "some sealed values do not open; they were left as they are");
        }
        self.store()
            .write(move |tx| {
                // Somebody has made another new key in the meantime. Its own pass comes next.
                if settings::recall(tx, RESEAL)?.as_ref() != Some(&marker) {
                    return Ok(());
                }
                let is_quiet = done.values == 0 && done.hashes == 0;
                let next = if is_quiet && tx.now().since(since) >= KEEP_OLD {
                    forget_old_keys(tx)?;
                    json!({"closed": done.closed})
                } else {
                    let next = if is_quiet { tx.now().plus(AGAIN) } else { tx.now() };
                    json!({"since": since, "next": next, "closed": done.closed})
                };
                Self::remember(tx, RESEAL, &next)
            })
            .await
    }
}

fn status(c: &Conn) -> Result<VaultStatus, StoreError> {
    let (master_version, fingerprint) = ring::master(c);
    let copy = settings::recall(c, COPY)?.unwrap_or_default();
    let is_same = copy.get("fingerprint").and_then(Value::as_str) == Some(&fingerprint);
    let copy_confirmed_at = copy.get("at").and_then(Value::as_str).and_then(Ms::parse).filter(|_| is_same);
    let mut waiting = 0;
    for column in columns::ALL {
        waiting += columns::waiting(c, column)?;
    }
    let closed = settings::recall(c, RESEAL)?.and_then(|marker| marker.get("closed")?.as_u64()).unwrap_or(0);
    Ok(VaultStatus { master_version, fingerprint, copy_confirmed_at, keys: ring::status(c)?, waiting, closed })
}

/// Hashes the next 200 API keys with the newest key. Returns how many changed, how many do not open, and where to go on.
fn rehash(tx: &Tx, after: KeyId) -> Result<(u32, u32, Option<KeyId>), StoreError> {
    let sql = "SELECT id, user_id, secret_enc, lookup_hash FROM api_keys
               WHERE id > ?1 AND state <> 'deleted' ORDER BY id LIMIT ?2";
    type Row = (KeyId, UserId, Vec<u8>, [u8; 32]);
    let mut statement = tx.prepare_cached(sql)?;
    let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
    let rows = statement.query_map((after, PORTION), read)?.collect::<Result<Vec<Row>, _>>()?;
    let (mut changed, mut closed) = (0, 0);
    for (key, user, sealed, old) in &rows {
        let Ok(secret) = tx.open_sealed(Purpose::Customer, &places::api_key(*key, *user), sealed) else {
            closed += 1;
            continue;
        };
        let new = tx.vault().mac(Domain::ApiKey, secret.expose());
        if new != *old {
            tx.prepare_cached("UPDATE api_keys SET lookup_hash = ?2 WHERE id = ?1")?.execute((key, new))?;
            changed += 1;
        }
    }
    let is_full = u32::try_from(rows.len()).unwrap_or(u32::MAX) == PORTION;
    Ok((changed, closed, rows.last().filter(|_| is_full).map(|row| row.0)))
}

/// Throws old sealing keys away once nothing is sealed with them. Copies of the database from before still need them, and
/// have them.
fn forget_old_keys(tx: &Tx) -> Result<(), StoreError> {
    for purpose in [Purpose::Customer, Purpose::Provider] {
        let mut waiting = 0;
        for column in columns::ALL.iter().filter(|column| column.purpose == purpose) {
            waiting += columns::waiting(tx, column)?;
        }
        if waiting == 0 {
            tx.prepare_cached("DELETE FROM data_keys WHERE purpose = ?1 AND state = 'old'")?
                .execute([purpose.as_str()])?;
        }
    }
    Ok(())
}
