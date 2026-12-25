//! Every sealed column of the database, and where its values belong.

use blance_common::{KeyId, OperatorId, OrderId, UserId};
use blance_store::names::Subject;
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::Purpose;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

/// A column with sealed values.
pub(super) struct Column {
    table: &'static str,
    column: &'static str,
    pub purpose: Purpose,
    /// Columns that find the row again.
    ids: &'static [&'static str],
    /// What the place of a value is made of, as SQL.
    facts: &'static str,
    place: fn(&[Value]) -> Option<String>,
}

fn number(facts: &[Value], at: usize) -> Option<i64> {
    match facts.get(at) {
        Some(Value::Integer(number)) => Some(*number),
        _ => None,
    }
}

fn text(facts: &[Value], at: usize) -> Option<&str> {
    match facts.get(at) {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    }
}

macro_rules! columns {
    ($($table:literal . $column:literal, $purpose:ident, [$($id:literal),+], $facts:literal, $place:expr;)*) => {
        pub(super) static ALL: &[Column] = &[$(Column {
            table: $table, column: $column, purpose: Purpose::$purpose, ids: &[$($id),+], facts: $facts, place: $place,
        }),*];
    };
}

columns! {
    "users" . "email_enc", Customer, ["id"], "id", |f| Some(places::user_email(UserId(number(f, 0)?)));
    "users" . "password_enc", Customer, ["id"], "id", |f| Some(places::user_password(UserId(number(f, 0)?)));
    "signups" . "email_enc", Customer, ["id"], "id", |f| Some(places::signup_email(text(f, 0)?));
    "signups" . "password_enc", Customer, ["id"], "id", |f| Some(places::signup_password(text(f, 0)?));
    "email_proofs" . "email_enc", Customer, ["id"], "id", |f| Some(places::proof_email(text(f, 0)?));
    "totp" . "secret_enc", Customer, ["subject", "subject_id"], "subject, subject_id",
        |f| Some(places::totp_secret(Subject::parse(text(f, 0)?)?, number(f, 1)?));
    "api_keys" . "secret_enc", Customer, ["id"], "id, user_id",
        |f| Some(places::api_key(KeyId(number(f, 0)?), UserId(number(f, 1)?)));
    "orders" . "contact_enc", Customer, ["id"], "id", |f| Some(places::order_contact(text(f, 0)?.parse::<OrderId>().ok()?));
    "operators" . "password_enc", Customer, ["id"], "id", |f| Some(places::operator_password(OperatorId(number(f, 0)?)));
    "outbox" . "facts_enc", Customer, ["public_id"], "public_id", |f| Some(places::outbox_facts(text(f, 0)?.parse().ok()?));
    "outbox" . "target_enc", Customer, ["public_id"], "public_id", |f| Some(places::outbox_target(text(f, 0)?.parse().ok()?));
    "provider_keys" . "secret_enc", Provider, ["id"], "id, (SELECT base_url FROM providers p WHERE p.id = provider_id)",
        |f| places::provider_key(number(f, 0)?, text(f, 1)?).ok();
}

/// The number of the active key as it stands in a sealed value: 8 bytes after the first one.
fn active(c: &Conn, purpose: Purpose) -> Result<[u8; 8], StoreError> {
    let sql = "SELECT id FROM data_keys WHERE purpose = ?1 AND state = 'active'";
    let id: i64 = c.prepare_cached(sql)?.query_row([purpose.as_str()], |r| r.get(0))?;
    Ok(id.to_be_bytes())
}

/// How many values of a column are sealed with an old key.
pub(super) fn waiting(c: &Conn, column: &Column) -> Result<u64, StoreError> {
    let Column { table, column: name, .. } = column;
    let sql = format!("SELECT count(*) FROM {table} WHERE {name} IS NOT NULL AND substr({name}, 2, 8) <> ?1");
    let count: i64 = c.prepare_cached(&sql)?.query_row([active(c, column.purpose)?], |r| r.get(0))?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Seals up to `most` values again. `skip`: so many were found before that do not open. Returns how many were sealed, how
/// many more do not open, and whether there may be more.
pub(super) fn reseal(tx: &Tx, column: &Column, skip: u32, most: u32) -> Result<(u32, u32, bool), StoreError> {
    let Column { table, column: name, facts, ids, purpose, place } = column;
    let sql = format!(
        "SELECT {name}, {facts} FROM {table} WHERE {name} IS NOT NULL AND substr({name}, 2, 8) <> ?1
         ORDER BY {} LIMIT ?2 OFFSET ?3",
        ids.join(", ")
    );
    let mut statement = tx.prepare_cached(&sql)?;
    let width = statement.column_count();
    let rows = statement
        .query_map((active(tx, *purpose)?, most, skip), |r| {
            let facts = (1..width).map(|at| r.get(at)).collect::<Result<Vec<Value>, _>>()?;
            Ok((r.get(0)?, facts))
        })?
        .collect::<Result<Vec<(Vec<u8>, Vec<Value>)>, _>>()?;
    let same_row: Vec<String> = ids.iter().enumerate().map(|(at, id)| format!("{id} = ?{}", at + 2)).collect();
    let update = format!("UPDATE {table} SET {name} = ?1 WHERE {}", same_row.join(" AND "));
    let (mut sealed, mut closed) = (0, 0);
    for (old, facts) in &rows {
        let opened = place(facts).and_then(|place| Some((tx.open_sealed(*purpose, &place, old).ok()?, place)));
        let Some((plain, place)) = opened else {
            closed += 1;
            continue;
        };
        let new = tx.seal(*purpose, &place, plain.expose())?;
        // The columns that find the row are the first facts.
        let values = std::iter::once(Value::Blob(new)).chain(facts.iter().take(ids.len()).cloned());
        tx.prepare_cached(&update)?.execute(params_from_iter(values))?;
        sealed += 1;
    }
    Ok((sealed, closed, u32::try_from(rows.len()).unwrap_or(u32::MAX) == most))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rusqlite::Connection;

    use super::*;

    #[test]
    fn every_sealed_column_of_the_schema_is_sealed_again() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../../../store/migrations/0001_init.sql")).unwrap();
        let mut statement = db
            .prepare(
                "SELECT t.name || '.' || c.name FROM sqlite_schema t, pragma_table_info(t.name) c
                 WHERE t.type = 'table' AND c.name LIKE '%\\_enc' ESCAPE '\\'",
            )
            .unwrap();
        let schema: BTreeSet<String> = statement.query_map((), |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        let ours: BTreeSet<String> = ALL.iter().map(|c| format!("{}.{}", c.table, c.column)).collect();
        assert_eq!(ours, schema);
        for column in ALL {
            // The statement is right, and nothing is found in an empty table.
            let sql = format!("SELECT {}, {} FROM {}", column.ids.join(", "), column.facts, column.table);
            assert!(db.prepare(&sql).is_ok(), "{sql}");
        }
    }
}
