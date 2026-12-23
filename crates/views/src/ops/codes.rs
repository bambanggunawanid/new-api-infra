use blance_accounts::Operator;
use blance_common::Ms;
use blance_money::Micros;
use blance_store::names::CodeState;
use blance_store::{Conn, StoreError};
use rusqlite::params_from_iter;
use serde::Serialize;

use crate::cursor::MOST_ROWS;
use crate::sql::{Where, count, sum};
use crate::{Cursor, Part, Who};

/// What a top-up code is worth now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeStatus {
    Unused,
    Used,
    /// Switched off by an operator.
    Off,
    /// Its last day is over.
    Expired,
}

/// A top-up code. The code itself is known to nobody any more (PAR-141, 142).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CodeRow {
    pub id: i64,
    pub batch: String,
    pub name: String,
    pub last4: String,
    pub amount_idr_micro: Micros,
    pub status: CodeStatus,
    pub expires_at: Option<Ms>,
    pub created_at: Ms,
    pub created_by: String,
    pub used_at: Option<Ms>,
    pub used_by: Option<Who>,
}

/// Codes of one state together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CodeSums {
    /// Codes that can still be redeemed.
    pub open: u64,
    /// What they are worth: credit that we owe.
    pub open_idr_micro: Micros,
    pub used: u64,
    pub redeemed_idr_micro: Micros,
}

/// The page of top-up codes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Codes {
    pub rows: Vec<CodeRow>,
    #[serde(serialize_with = "crate::requests::as_text")]
    pub next: Option<Cursor>,
    pub sums: CodeSums,
}

const STATUS: &str = "CASE WHEN t.state = 'unused' AND t.expires_at <= ? THEN 'expired' ELSE t.state END";

/// Top-up codes, the newest first; all of them, or those with one status, or of one batch.
pub fn codes(
    c: &Conn,
    _: &Operator,
    status: Option<CodeStatus>,
    batch: Option<&str>,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Codes, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    let now = c.now();
    let mut conditions = Where::default();
    // The row numbers are in the order of time.
    conditions.add(now).and("t.id < ?", after.and_then(|after| after.tie.parse().ok()).unwrap_or(i64::MAX));
    if let Some(status) = status {
        let word = match status {
            CodeStatus::Unused => CodeState::Unused.as_str(),
            CodeStatus::Used => CodeState::Used.as_str(),
            CodeStatus::Off => CodeState::Off.as_str(),
            CodeStatus::Expired => "expired",
        };
        conditions.and(&format!("{STATUS} = ?"), now).add(word);
    }
    conditions.maybe("t.batch = ?", batch).add(limit + 1);
    let sql = format!(
        "SELECT {STATUS}, t.id, t.batch, t.name, t.shown_last4, t.amount, t.expires_at, t.created_at, t.created_by,
                t.used_at, u.public_id, u.username
         FROM topup_codes t LEFT JOIN users u ON u.id = t.used_by {} ORDER BY t.id DESC LIMIT ?",
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement
        .query_map(params_from_iter(conditions.values()), |r| {
            let (id, name): (Option<_>, Option<String>) = (r.get(10)?, r.get(11)?);
            Ok(CodeRow {
                status: match r.get::<_, String>(0)?.as_str() {
                    "used" => CodeStatus::Used,
                    "off" => CodeStatus::Off,
                    "expired" => CodeStatus::Expired,
                    _ => CodeStatus::Unused,
                },
                id: r.get(1)?,
                batch: r.get(2)?,
                name: r.get(3)?,
                last4: r.get(4)?,
                amount_idr_micro: r.get(5)?,
                expires_at: r.get(6)?,
                created_at: r.get(7)?,
                created_by: r.get(8)?,
                used_at: r.get(9)?,
                used_by: id.zip(name).map(|(id, name)| Who { id, name }),
            })
        })?
        .collect::<Result<_, _>>()?;
    let Part { rows, next } = Part::cut(rows, limit, |row: &CodeRow| Cursor::new(row.created_at, row.id.to_string()));
    let sql = "SELECT count(*) FILTER (WHERE state = 'unused' AND (expires_at IS NULL OR expires_at > ?1)),
                      sum(amount) FILTER (WHERE state = 'unused' AND (expires_at IS NULL OR expires_at > ?1)),
                      count(*) FILTER (WHERE state = 'used'), sum(amount) FILTER (WHERE state = 'used')
               FROM topup_codes";
    let sums = c.prepare_cached(sql)?.query_row([now], |r| {
        Ok(CodeSums {
            open: count(r, 0)?,
            open_idr_micro: sum(r, 1)?,
            used: count(r, 2)?,
            redeemed_idr_micro: sum(r, 3)?,
        })
    })?;
    Ok(Codes { rows, next, sums })
}
