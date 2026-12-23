//! The operators' log. Each line is written in the same transaction as the change it tells about, and carries a keyed hash
//! over itself and the line before, so that a changed, removed or swapped line is noticed.

use blance_common::UserId;
use blance_money::Micros;
use blance_store::names::ActorKind;
use blance_store::{Conn, StoreError, Tx};
use rusqlite::{OptionalExtension as _, Row};
use serde_json::{Value, json};

use crate::OpsVisit;

/// Who did it.
#[derive(Clone, Copy, Debug)]
pub enum Actor<'a> {
    Operator(&'a OpsVisit),
    /// A person at the console of the machine: `blance-server …`.
    Host(&'a str),
    /// A job of the server.
    System(&'a str),
}

/// A line to be written.
#[derive(Clone, Debug)]
pub struct Entry<'a> {
    pub actor: Actor<'a>,
    /// `order.credited`, `key.paused`: the thing and what happened to it.
    pub action: &'a str,
    /// The kind of the thing and its public id: `("order", "TU-20261223-AB12CD")`.
    pub target: (&'a str, &'a str),
    /// Ids, amounts and states only; for secrets and personal data the word `changed`.
    pub before: Option<Value>,
    pub after: Option<Value>,
    /// Money that moved. Needs a note.
    pub amount: Option<Micros>,
    /// Row of `notes`: write it with [`note`], so that the same one can stand in the ledger.
    pub note: Option<i64>,
}

impl<'a> Entry<'a> {
    pub const fn new(actor: Actor<'a>, action: &'a str, target: (&'a str, &'a str)) -> Self {
        Self { actor, action, target, before: None, after: None, amount: None, note: None }
    }
}

/// Keeps an operator's sentence. It is emptied when the customer it is about is erased.
pub fn note(tx: &Tx, about: Option<UserId>, text: &str) -> Result<i64, StoreError> {
    let text = text.trim();
    if text.chars().count() < 3 {
        return Err(StoreError::Refused("a note has at least 3 characters"));
    }
    tx.prepare_cached("INSERT INTO notes (user_id, at, text) VALUES (?1, ?2, ?3)")?.execute((about, tx.now(), text))?;
    Ok(tx.last_insert_rowid())
}

/// Writes a line. When it fails, the change must fail too: pass the error on.
pub fn audit(tx: &Tx, entry: &Entry<'_>) -> Result<(), StoreError> {
    let (kind, id, name, ip, login) = match entry.actor {
        Actor::Operator(visit) => (
            ActorKind::Operator,
            Some(visit.operator.row.0),
            visit.operator.name.as_str(),
            Some(visit.tailnet_ip.as_str()),
            visit.tailnet_login.as_deref(),
        ),
        Actor::Host(name) => (ActorKind::Host, None, name, None, None),
        Actor::System(name) => (ActorKind::System, None, name, None, None),
    };
    let note_mac = match entry.note {
        Some(row) => {
            let mut statement = tx.prepare_cached("SELECT text FROM notes WHERE id = ?1")?;
            let text: String = statement.query_row([row], |r| r.get(0))?;
            // Not a link of the chain, only the same kind of hash: the line stays right when the note is emptied.
            Some(tx.vault().chain(b"note", text.as_bytes())?.to_vec())
        }
        None => None,
    };
    let line = Line {
        at: tx.now().get(),
        kind: kind.as_str().to_owned(),
        actor: id,
        name: name.to_owned(),
        ip: ip.map(str::to_owned),
        login: login.map(str::to_owned),
        action: entry.action.to_owned(),
        target_kind: entry.target.0.to_owned(),
        target: entry.target.1.to_owned(),
        before: entry.before.as_ref().map(Value::to_string),
        after: entry.after.as_ref().map(Value::to_string),
        amount: entry.amount.map(Micros::get),
        note: entry.note,
        note_mac,
    };
    let newest = "SELECT mac FROM audit_log ORDER BY id DESC LIMIT 1";
    let previous: Vec<u8> = tx.prepare_cached(newest)?.query_row((), |r| r.get(0)).optional()?.unwrap_or_default();
    let mac = tx.vault().chain(&previous, &line.bytes())?;
    tx.prepare_cached(
        "INSERT INTO audit_log (at, actor_kind, actor_id, actor_name, tailnet_ip, tailnet_login, action, target_kind,
                                target_id, before_json, after_json, amount, note_id, note_mac, prev_mac, mac)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    )?
    .execute(rusqlite::params![
        line.at,
        line.kind,
        line.actor,
        line.name,
        line.ip,
        line.login,
        line.action,
        line.target_kind,
        line.target,
        line.before,
        line.after,
        line.amount,
        line.note,
        line.note_mac,
        previous,
        mac,
    ])?;
    Ok(())
}

/// Checks the whole log. Returns the first row that is not what was written, and the hash of the last good line: the backup
/// keeps that one apart, because a log that was cut off at the end is a good log by itself.
pub fn verify_audit(c: &Conn) -> Result<(Option<i64>, Vec<u8>), StoreError> {
    let vault = c.vault();
    let mut statement = c.prepare(
        "SELECT at, actor_kind, actor_id, actor_name, tailnet_ip, tailnet_login, action, target_kind, target_id,
                before_json, after_json, amount, note_id, note_mac, prev_mac, mac, id
         FROM audit_log ORDER BY id",
    )?;
    let mut rows = statement.query(())?;
    let mut previous = Vec::new();
    while let Some(row) = rows.next()? {
        let (stored_previous, mac): (Vec<u8>, Vec<u8>) = (row.get(14)?, row.get(15)?);
        let is_right = stored_previous == previous && vault.is_chained(&previous, &Line::read(row)?.bytes(), &mac);
        if !is_right {
            return Ok((Some(row.get(16)?), previous));
        }
        previous = mac;
    }
    Ok((None, previous))
}

/// Everything a line says, in the order of the table.
struct Line {
    at: i64,
    kind: String,
    actor: Option<i64>,
    name: String,
    ip: Option<String>,
    login: Option<String>,
    action: String,
    target_kind: String,
    target: String,
    before: Option<String>,
    after: Option<String>,
    amount: Option<i64>,
    note: Option<i64>,
    note_mac: Option<Vec<u8>>,
}

impl Line {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            at: row.get(0)?,
            kind: row.get(1)?,
            actor: row.get(2)?,
            name: row.get(3)?,
            ip: row.get(4)?,
            login: row.get(5)?,
            action: row.get(6)?,
            target_kind: row.get(7)?,
            target: row.get(8)?,
            before: row.get(9)?,
            after: row.get(10)?,
            amount: row.get(11)?,
            note: row.get(12)?,
            note_mac: row.get(13)?,
        })
    }

    /// What the hash covers. JSON, because its quotes and commas keep neighbouring fields apart.
    fn bytes(&self) -> Vec<u8> {
        json!([
            self.at,
            self.kind,
            self.actor,
            self.name,
            self.ip,
            self.login,
            self.action,
            self.target_kind,
            self.target,
            self.before,
            self.after,
            self.amount,
            self.note,
            self.note_mac,
        ])
        .to_string()
        .into_bytes()
    }
}
