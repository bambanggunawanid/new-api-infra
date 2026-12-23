use blance_common::{Id, Key, Ms, Req, Usr};
use blance_money::Micros;
use blance_store::{Conn, StoreError};
use rusqlite::{Row, params_from_iter};
use serde::Serialize;

use super::Query;
use super::sums::explain;
use crate::cursor::Cursor;
use crate::sql::count;

/// Requests that were refused before they began: one key, one cause, one model and one hour together (50-web.md 0.12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RefusedGroup {
    /// The newest one. The others have no id of their own any more.
    pub id: Id<Req>,
    /// When the newest one was refused.
    pub at: Ms,
    /// The first one. The group stands here in the list, because this never moves.
    pub first_at: Ms,
    /// `None`: too many different causes in this hour, counted together.
    pub key_id: Option<Id<Key>>,
    pub key_name: String,
    pub tile: u32,
    /// Empty: it asked for something that is not on our list.
    pub model: String,
    pub code: String,
    pub times: u64,
    pub http_status: u16,
    /// What was left for the newest one.
    pub left_idr_micro: Option<Micros>,
    /// The most it could have cost.
    pub needed_idr_micro: Option<Micros>,
    /// The input it brought.
    pub tokens: Option<u64>,
    /// The output it asked for.
    pub limit: Option<u64>,
    pub says: &'static str,
    pub fix: &'static str,
    /// Only for operators.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub customer: Option<crate::Who>,
}

impl RefusedGroup {
    pub(crate) fn place(&self) -> Cursor {
        let key = self.key_id.map_or_else(String::new, |id| id.to_string());
        let customer = self.customer.as_ref().map_or_else(String::new, |who| who.id.to_string());
        // Request ids begin with "req_", so at the same moment they come first.
        Cursor::new(self.first_at, format!("ref_{key}{customer}-{}-{}", self.code, self.model))
    }
}

const COLUMNS: &str = "f.last_request, f.last_at, f.first_at, k.public_id, k.name, k.tile, f.model, f.code, f.count, \
     f.http_status, f.last_left, f.last_needed, f.last_tokens, f.last_limit, f.hour";

fn read(row: &Row<'_>) -> rusqlite::Result<RefusedGroup> {
    let code: String = row.get(7)?;
    let (says, fix) = explain(&code);
    let number = |column: usize| -> rusqlite::Result<Option<u64>> {
        Ok(row.get::<_, Option<i64>>(column)?.and_then(|n| u64::try_from(n).ok()))
    };
    Ok(RefusedGroup {
        id: row.get(0)?,
        at: row.get(1)?,
        first_at: row.get(2)?,
        key_id: row.get(3)?,
        key_name: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        tile: row.get::<_, Option<u32>>(5)?.unwrap_or(0),
        model: row.get(6)?,
        code,
        times: count(row, 8)?,
        http_status: row.get(9)?,
        left_idr_micro: row.get(10)?,
        needed_idr_micro: row.get(11)?,
        tokens: number(12)?,
        limit: number(13)?,
        says,
        fix,
        customer: None,
    })
}

/// Refused groups of a query after a place, the newest first, at least `limit` when there are as many.
pub(crate) fn refused(
    c: &Conn,
    q: &Query,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Vec<RefusedGroup>, StoreError> {
    if !q.wants_refused() {
        return Ok(Vec::new());
    }
    let mut q = q.clone();
    if let Some(after) = after {
        q.span.to = q.span.to.min(Ms::new(after.at.get() + 1));
    }
    let conditions = q.of_refusals();
    let (who, index, join) = if q.user.is_none() {
        (", u.public_id, u.username", "INDEXED BY refusals_hour", "LEFT JOIN users u ON u.id = f.user_id")
    } else {
        ("", "", "")
    };
    let sql = format!(
        "SELECT {COLUMNS}{who} FROM refusals f {index} LEFT JOIN api_keys k ON k.id = f.key_id {join} {} ORDER BY f.hour DESC",
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let mut rows = statement.query(params_from_iter(conditions.values()))?;
    let mut groups: Vec<RefusedGroup> = Vec::new();
    // Within an hour the rows are in the order of their keys, so an hour is read to its end before it is sorted.
    let mut last_hour = i64::MAX;
    while let Some(row) = rows.next()? {
        let hour: i64 = row.get(14)?;
        if hour != last_hour && groups.len() > limit {
            break;
        }
        last_hour = hour;
        let mut group = read(row)?;
        if q.user.is_none() {
            let id: Option<Id<Usr>> = row.get(15)?;
            let name: Option<String> = row.get(16)?;
            group.customer = id.zip(name).map(|(id, name)| crate::Who { id, name });
        }
        let place = group.place();
        if after.is_none_or(|after| after.is_before(place.at, &place.tie)) {
            groups.push(group);
        }
    }
    groups.sort_by_cached_key(|group| {
        let place = group.place();
        std::cmp::Reverse((place.at, place.tie))
    });
    groups.truncate(limit);
    Ok(groups)
}

/// The group whose newest request has this id. Only the newest id of an hour is kept (50-web.md 0.12).
pub(crate) fn refused_one(
    c: &Conn,
    user: blance_common::UserId,
    id: Id<Req>,
) -> Result<Option<RefusedGroup>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM refusals f LEFT JOIN api_keys k ON k.id = f.key_id
         WHERE f.user_id = ?1 AND f.last_request = ?2 ORDER BY f.hour DESC LIMIT 1"
    );
    Ok(rusqlite::OptionalExtension::optional(c.prepare_cached(&sql)?.query_row((user, id), read))?)
}
