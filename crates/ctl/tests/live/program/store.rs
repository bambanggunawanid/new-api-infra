//! The database of the stand-in: one row for every request that was answered, so that lost and doubled ones can be counted.

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension as _, params};

use crate::Failure;

pub const FILE: &str = "/data/blance.db";
/// How long a server counts as alive after its last sign.
const ALIVE_MS: i64 = 10_000;

pub fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    i64::try_from(now.as_millis()).unwrap_or(i64::MAX)
}

pub fn open(file: &str) -> Result<Connection, Failure> {
    let db = Connection::open(file)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;
         CREATE TABLE IF NOT EXISTS request(id INTEGER PRIMARY KEY, nonce TEXT UNIQUE, slot TEXT, at INTEGER);
         CREATE TABLE IF NOT EXISTS job(id INTEGER PRIMARY KEY, slot TEXT, at INTEGER);
         CREATE TABLE IF NOT EXISTS server(slot TEXT PRIMARY KEY, until INTEGER);
         CREATE TABLE IF NOT EXISTS api_key(name TEXT PRIMARY KEY, state TEXT);
         CREATE TABLE IF NOT EXISTS note(name TEXT PRIMARY KEY, value TEXT);",
    )?;
    Ok(db)
}

pub fn note(db: &Connection, name: &str) -> Result<Option<String>, Failure> {
    Ok(db.query_row("SELECT value FROM note WHERE name = ?1", [name], |row| row.get(0)).optional()?)
}

pub fn set_note(db: &Connection, name: &str, value: &str) -> Result<(), Failure> {
    db.execute("INSERT INTO note VALUES(?1, ?2) ON CONFLICT(name) DO UPDATE SET value = ?2", [name, value])?;
    Ok(())
}

/// Says that this server lives, takes the background jobs when nobody alive has them, and does one job when they are its own.
pub fn beat(db: &mut Connection, slot: &str) -> Result<(), Failure> {
    let now = now();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO server VALUES(?1, ?2) ON CONFLICT(slot) DO UPDATE SET until = ?2",
        params![slot, now + ALIVE_MS],
    )?;
    let holder = note(&tx, "active")?.unwrap_or_default();
    let lives: Option<i64> = tx
        .query_row("SELECT until FROM server WHERE slot = ?1 AND until > ?2", params![holder, now], |r| r.get(0))
        .optional()?;
    if lives.is_none() {
        set_note(&tx, "active", slot)?;
    } else if holder == slot {
        tx.execute("INSERT INTO job(slot, at) VALUES(?1, ?2)", params![slot, now])?;
    }
    tx.commit()?;
    Ok(())
}

/// The last act of a server that was told to stop.
pub fn leave(db: &Connection, slot: &str) -> Result<(), Failure> {
    db.execute("DELETE FROM server WHERE slot = ?1", [slot])?;
    Ok(())
}

pub fn alive(db: &Connection) -> Result<u32, Failure> {
    Ok(db.query_row("SELECT count(*) FROM server WHERE until > ?1", [now()], |row| row.get(0))?)
}

pub fn count(db: &Connection, table: &str) -> Result<i64, Failure> {
    Ok(db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))?)
}
