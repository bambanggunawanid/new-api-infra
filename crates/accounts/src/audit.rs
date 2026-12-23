//! The operators' log. Each line is written in the same transaction as the change it tells about, and carries a keyed hash
//! over its number, itself and the line before, so that a changed, removed or swapped line is noticed.
//!
//! Lines cut off at the end leave a log that is right by itself. Three things show them: numbers are never used again, so
//! the next line leaves a gap; the backup keeps the [`AuditHead`] of its day, which must still be there; and credit that an
//! operator gave or took needs its line.

use std::fmt;
use std::str::FromStr;

use blance_common::UserId;
use blance_money::Micros;
use blance_store::names::ActorKind;
use blance_store::{Conn, StoreError, Tx};
use data_encoding::HEXLOWER;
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
    /// A line without details. Set the other fields afterwards.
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
        id: next_id(tx)?,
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
        "INSERT INTO audit_log (id, at, actor_kind, actor_id, actor_name, tailnet_ip, tailnet_login, action, target_kind,
                                target_id, before_json, after_json, amount, note_id, note_mac, prev_mac, mac)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
    )?
    .execute(rusqlite::params![
        line.id,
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

/// The newest number ever given, also when its line is gone. The table counts it apart (AUTOINCREMENT).
fn newest_id(c: &Conn) -> Result<i64, StoreError> {
    let sql = "SELECT seq FROM sqlite_sequence WHERE name = 'audit_log'";
    Ok(c.prepare_cached(sql)?.query_row((), |r| r.get(0)).optional()?.unwrap_or(0))
}

fn next_id(c: &Conn) -> Result<i64, StoreError> {
    Ok(newest_id(c)? + 1)
}

/// The newest line of the log at one moment. The daily backup keeps it apart from the database, as the text `12:9f3c…`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditHead {
    id: i64,
    mac: Vec<u8>,
}

impl fmt::Display for AuditHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.id, HEXLOWER.encode(&self.mac))
    }
}

impl FromStr for AuditHead {
    type Err = StoreError;

    fn from_str(text: &str) -> Result<Self, StoreError> {
        let parts = text
            .trim()
            .split_once(':')
            .and_then(|(id, mac)| Some(Self { id: id.parse().ok()?, mac: HEXLOWER.decode(mac.as_bytes()).ok()? }));
        parts.filter(|head| head.mac.len() == 32).ok_or(StoreError::Refused("this is not the newest line of a log"))
    }
}

/// What is wrong with the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AuditProblem {
    /// This line is not what was written, or something is missing before it.
    #[error("Line {0} is not what was written, or a line before it is missing.")]
    Wrong(i64),
    /// Lines at the end are missing.
    #[error("Lines at the end of the log are missing.")]
    Cut,
    /// An operator gave or took credit (row of the ledger), and no line says so.
    #[error("There is no line for the credit in row {0} of the ledger.")]
    Unlogged(i64),
}

/// Checks the whole log. `kept` is the head that an earlier backup kept: it must still be in the log. Returns the first
/// problem, and the newest line that is right.
pub fn verify_audit(
    c: &Conn,
    kept: Option<&AuditHead>,
) -> Result<(Option<AuditProblem>, Option<AuditHead>), StoreError> {
    let vault = c.vault();
    let mut statement = c.prepare(
        "SELECT id, at, actor_kind, actor_id, actor_name, tailnet_ip, tailnet_login, action, target_kind, target_id,
                before_json, after_json, amount, note_id, note_mac, prev_mac, mac
         FROM audit_log ORDER BY id",
    )?;
    let mut rows = statement.query(())?;
    let (mut head, mut is_kept): (Option<AuditHead>, bool) = (None, kept.is_none());
    while let Some(row) = rows.next()? {
        let line = Line::read(row)?;
        let (stored_previous, mac): (Vec<u8>, Vec<u8>) = (row.get(15)?, row.get(16)?);
        let (last, previous) = head.as_ref().map_or((0, &[][..]), |head| (head.id, head.mac.as_slice()));
        let is_right =
            line.id == last + 1 && stored_previous == previous && vault.is_chained(previous, &line.bytes(), &mac);
        if !is_right {
            return Ok((Some(AuditProblem::Wrong(line.id)), head));
        }
        let new = AuditHead { id: line.id, mac };
        is_kept |= kept == Some(&new);
        head = Some(new);
    }
    if !is_kept || newest_id(c)? != head.as_ref().map_or(0, |head| head.id) {
        return Ok((Some(AuditProblem::Cut), head));
    }
    Ok((unlogged(c)?.map(AuditProblem::Unlogged), head))
}

/// The first row of the ledger that an operator made and that no line tells about. Both name the same note.
fn unlogged(c: &Conn) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT l.id FROM ledger l JOIN operators o ON l.actor = 'operator:' || o.name
               WHERE l.kind IN ('add', 'take') AND l.note_id NOT IN
                     (SELECT note_id FROM audit_log WHERE note_id IS NOT NULL) ORDER BY l.id LIMIT 1";
    Ok(c.prepare(sql)?.query_row((), |r| r.get(0)).optional()?)
}

/// Everything a line says, in the order of the table.
struct Line {
    id: i64,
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
            id: row.get(0)?,
            at: row.get(1)?,
            kind: row.get(2)?,
            actor: row.get(3)?,
            name: row.get(4)?,
            ip: row.get(5)?,
            login: row.get(6)?,
            action: row.get(7)?,
            target_kind: row.get(8)?,
            target: row.get(9)?,
            before: row.get(10)?,
            after: row.get(11)?,
            amount: row.get(12)?,
            note: row.get(13)?,
            note_mac: row.get(14)?,
        })
    }

    /// What the hash covers. JSON, because its quotes and commas keep neighbouring fields apart.
    fn bytes(&self) -> Vec<u8> {
        json!([
            self.id,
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
