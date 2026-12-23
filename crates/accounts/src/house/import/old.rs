//! Reads the database of the old gateway.

use std::path::Path;

use blance_common::Secret;
use rusqlite::{Connection, OpenFlags, Row};

use super::{ImportError, journal_of};

/// Everything that is taken over, as it stands there.
pub(super) struct Old {
    pub users: Vec<OldUser>,
    pub keys: Vec<OldKey>,
    pub channels: Vec<OldChannel>,
    /// Accounts that are not customers.
    pub others: Vec<OldOther>,
    /// Payments of the old payment service that are not finished, as `number (state)`.
    pub open_payments: Vec<String>,
}

pub(super) struct OldUser {
    pub id: i64,
    pub name: String,
    pub display_name: String,
    pub password: Secret<String>,
    pub email: String,
    pub is_disabled: bool,
    pub quota: i64,
    pub remark: String,
    /// Seconds; 0 when it is not known.
    pub created_at: i64,
    pub last_login_at: i64,
}

pub(super) struct OldOther {
    pub id: i64,
    pub name: String,
    pub quota: i64,
    /// Keys that are not deleted.
    pub keys: i64,
    pub is_staff: bool,
}

pub(super) struct OldKey {
    pub id: i64,
    pub user: i64,
    pub key: Secret<String>,
    pub status: i64,
    pub name: String,
    /// Seconds; -1: never. Every other number that is not in the future means that the key has ended.
    pub expires_at: i64,
    pub remain: i64,
    pub used: i64,
    pub is_unlimited: bool,
    pub models: Option<String>,
    pub addresses: String,
    pub group: String,
}

pub(super) struct OldChannel {
    pub kind: i64,
    pub name: String,
    pub key: Secret<String>,
    pub base_url: String,
}

fn open(path: &Path) -> Result<Connection, ImportError> {
    if !path.is_file() {
        return Err(ImportError::Missing(path.display().to_string()));
    }
    let journal = journal_of(path);
    if std::fs::metadata(&journal).is_ok_and(|file| file.len() > 0) {
        return Err(ImportError::Unwritten(journal.display().to_string()));
    }
    let strange = |error: rusqlite::Error| ImportError::Unreadable(error.to_string());
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(strange)?;
    // From here on nothing can be written, whatever a statement says.
    db.pragma_update(None, "query_only", true).map_err(strange)?;
    // A damaged file can still be read, with fewer rows. The sums would not show it: they compare what was read.
    let health: String = db.query_row("PRAGMA integrity_check(1)", (), |r| r.get(0)).map_err(strange)?;
    if health != "ok" {
        let first = health.lines().last().unwrap_or_default().to_owned();
        return Err(ImportError::Unreadable(format!("the file is damaged ({first})")));
    }
    Ok(db)
}

fn all<T>(db: &Connection, sql: &str, read: impl Fn(&Row<'_>) -> rusqlite::Result<T>) -> Result<Vec<T>, ImportError> {
    let strange = |error: rusqlite::Error| ImportError::Unreadable(error.to_string());
    let mut statement = db.prepare(sql).map_err(strange)?;
    let rows = statement.query_map((), read).map_err(strange)?;
    rows.collect::<Result<_, _>>().map_err(strange)
}

pub(super) fn read(path: &Path, billing: Option<&Path>) -> Result<Old, ImportError> {
    let db = open(path)?;
    // One transaction, so that users and keys belong to one moment.
    db.execute_batch("BEGIN").map_err(|error| ImportError::Unreadable(error.to_string()))?;
    let users = all(
        &db,
        "SELECT id, coalesce(username, ''), coalesce(display_name, ''), coalesce(password, ''), coalesce(email, ''),
                coalesce(status, 1) <> 1, coalesce(quota, 0), coalesce(remark, ''), coalesce(created_at, 0),
                coalesce(last_login_at, 0)
         FROM users WHERE role = 1 AND deleted_at IS NULL ORDER BY id",
        |r| {
            Ok(OldUser {
                id: r.get(0)?,
                name: r.get(1)?,
                display_name: r.get(2)?,
                password: Secret::new(r.get(3)?),
                email: r.get(4)?,
                is_disabled: r.get(5)?,
                quota: r.get(6)?,
                remark: r.get(7)?,
                created_at: r.get(8)?,
                last_login_at: r.get(9)?,
            })
        },
    )?;
    let keys = all(
        &db,
        "SELECT t.id, t.user_id, coalesce(t.\"key\", ''), coalesce(t.status, 1), coalesce(t.name, ''),
                coalesce(t.expired_time, -1), coalesce(t.remain_quota, 0), coalesce(t.used_quota, 0),
                coalesce(t.unlimited_quota, 0), CASE WHEN t.model_limits_enabled THEN coalesce(t.model_limits, '') END,
                coalesce(t.allow_ips, ''), coalesce(t.\"group\", '')
         FROM tokens t JOIN users u ON u.id = t.user_id
         WHERE t.deleted_at IS NULL AND u.role = 1 AND u.deleted_at IS NULL ORDER BY t.id",
        |r| {
            Ok(OldKey {
                id: r.get(0)?,
                user: r.get(1)?,
                key: Secret::new(r.get(2)?),
                status: r.get(3)?,
                name: r.get(4)?,
                expires_at: r.get(5)?,
                remain: r.get(6)?,
                used: r.get(7)?,
                is_unlimited: r.get(8)?,
                models: r.get(9)?,
                addresses: r.get(10)?,
                group: r.get(11)?,
            })
        },
    )?;
    let channels = all(
        &db,
        "SELECT coalesce(type, 0), coalesce(name, ''), \"key\", coalesce(base_url, '') FROM channels ORDER BY id",
        |r| Ok(OldChannel { kind: r.get(0)?, name: r.get(1)?, key: Secret::new(r.get(2)?), base_url: r.get(3)? }),
    )?;
    // 10 is an administrator there, 100 the first one.
    let others = all(
        &db,
        "SELECT id, coalesce(username, ''), coalesce(quota, 0), coalesce(role, 0) >= 10,
                (SELECT count(*) FROM tokens t WHERE t.user_id = users.id AND t.deleted_at IS NULL)
         FROM users WHERE role IS NOT 1 AND deleted_at IS NULL ORDER BY id",
        |r| Ok(OldOther { id: r.get(0)?, name: r.get(1)?, quota: r.get(2)?, is_staff: r.get(3)?, keys: r.get(4)? }),
    )?;
    let open_payments = billing.map(payments).transpose()?.unwrap_or_default();
    Ok(Old { users, keys, channels, others, open_payments })
}

/// Payments that may still bring credit. They have to be finished by hand.
fn payments(path: &Path) -> Result<Vec<String>, ImportError> {
    let db = open(path)?;
    let done = "'credited', 'cancelled', 'expired', 'failed', 'reversed', 'closed'";
    all(&db, &format!("SELECT id || ' (' || status || ')' FROM orders WHERE status NOT IN ({done}) ORDER BY id"), |r| {
        r.get(0)
    })
}
