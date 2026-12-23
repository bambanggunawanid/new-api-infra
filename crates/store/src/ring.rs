//! The data keys: rows of the table `data_keys`, wrapped by the master key.

use blance_common::Ms;
use blance_vault::{DataKey, Purpose, Vault, VaultError};
use rusqlite::Connection;

use crate::names::{DataKeyState, Listed as _, Word};
use crate::{Conn, StoreError, Tx};

/// All data keys. One of a purpose that only a newer version knows is left out: this version never needs it.
pub(crate) fn rows(c: &Connection) -> Result<Vec<DataKey>, StoreError> {
    let mut statement =
        c.prepare_cached("SELECT id, purpose, master_version, wrapped, state FROM data_keys ORDER BY id")?;
    let mut rows = statement.query(())?;
    let mut keys = Vec::new();
    while let Some(row) = rows.next()? {
        let purpose: String = row.get(1)?;
        let Some(purpose) = Purpose::parse(&purpose) else { continue };
        keys.push(DataKey {
            id: row.get(0)?,
            purpose,
            master_version: row.get(2)?,
            wrapped: row.get(3)?,
            active: row.get::<_, DataKeyState>(4)? == DataKeyState::Active,
        });
    }
    Ok(keys)
}

pub(crate) fn insert(c: &Connection, key: &DataKey, now: Ms) -> Result<(), StoreError> {
    let state = if key.active { DataKeyState::Active } else { DataKeyState::Old };
    c.execute(
        "INSERT INTO data_keys (id, purpose, master_version, wrapped, state, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (key.id, Word(key.purpose), key.master_version, &key.wrapped, state, now),
    )?;
    Ok(())
}

/// Makes a new active key for a purpose. Old values still open and old hashes are still found; the jobs that seal
/// again and hash again work through them afterwards.
///
/// `identity` is refused: its hashes stand for barred people and for customers at a provider, and must never change.
pub fn rotate(tx: &Tx, purpose: Purpose) -> Result<(), StoreError> {
    if purpose == Purpose::Identity {
        return Err(VaultError::NoActiveKey("identity: it is never rotated").into());
    }
    let id: i64 = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM data_keys", (), |r| r.get(0))?;
    tx.execute("UPDATE data_keys SET state = 'old' WHERE purpose = ?1 AND state = 'active'", [purpose.text()])?;
    insert(tx, &DataKey::create(id, purpose, &tx.shared().masters), tx.now())
}

/// Wraps every data key with the active master key again: the second half of changing the master key. Returns how many
/// were still wrapped by an older one.
pub fn rewrap(tx: &Tx) -> Result<u32, StoreError> {
    let masters = &tx.shared().masters;
    let mut changed = 0;
    for key in rows(tx)?.iter().filter(|key| key.master_version != masters.active().version) {
        let key = key.rewrap(masters)?;
        tx.execute(
            "UPDATE data_keys SET master_version = ?2, wrapped = ?3 WHERE id = ?1",
            (key.id, key.master_version, &key.wrapped),
        )?;
        changed += 1;
    }
    // What was written must open, or the whole change is taken back.
    Vault::open(&rows(tx)?, masters)?;
    Ok(changed)
}

/// Version and fingerprint of the active master key: what an operator compares with the paper copy.
pub fn master(c: &Conn) -> (i64, String) {
    let master = c.shared().masters.active();
    (master.version, master.fingerprint())
}

/// A data key as the health page and `keys status` show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingKey {
    pub id: i64,
    pub purpose: Purpose,
    pub master_version: i64,
    pub active: bool,
}

/// The data keys without their contents.
pub fn status(c: &Conn) -> Result<Vec<RingKey>, StoreError> {
    let keys = rows(c)?;
    Ok(keys
        .into_iter()
        .map(|k| RingKey { id: k.id, purpose: k.purpose, master_version: k.master_version, active: k.active })
        .collect())
}
