//! What jobs did and how the service is doing: the tables `job_runs` and `minutes`. Host facts arrive the same way:
//! `blancectl` writes the rows `backup`, `drill`, `disk` and `replica`.

use blance_common::Ms;
use rusqlite::{OptionalExtension as _, Row};
use serde_json::Value;

use crate::{Conn, StoreError, Tx};

/// The last run of a job.
#[derive(Clone, Debug, PartialEq)]
pub struct JobRun {
    pub name: String,
    pub started_at: Option<Ms>,
    pub finished_at: Option<Ms>,
    /// The last time it went well.
    pub ok_at: Option<Ms>,
    /// Why the last run failed. `None`: it went well.
    pub error: Option<String>,
    /// Small facts for the health page.
    pub data: Value,
}

fn read(r: &Row<'_>) -> rusqlite::Result<JobRun> {
    let data: String = r.get(5)?;
    Ok(JobRun {
        name: r.get(0)?,
        started_at: r.get(1)?,
        finished_at: r.get(2)?,
        ok_at: r.get(3)?,
        error: r.get(4)?,
        data: serde_json::from_str(&data).unwrap_or_default(),
    })
}

/// A job begins.
pub fn started(tx: &Tx, name: &str) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO job_runs (name, started_at) VALUES (?1, ?2)
         ON CONFLICT (name) DO UPDATE SET started_at = excluded.started_at",
    )?
    .execute((name, tx.now()))?;
    Ok(())
}

/// A job has ended, well or not. `data` replaces the old facts when there are new ones.
pub fn finished(tx: &Tx, name: &str, error: Option<&str>, data: Option<&Value>) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO job_runs (name, finished_at, ok_at, error, data)
         VALUES (?1, ?2, CASE WHEN ?3 IS NULL THEN ?2 END, ?3, coalesce(?4, '{}'))
         ON CONFLICT (name) DO UPDATE SET finished_at = excluded.finished_at,
         ok_at = coalesce(excluded.ok_at, ok_at), error = excluded.error, data = coalesce(?4, data)",
    )?
    .execute((name, tx.now(), error, data.map(Value::to_string)))?;
    Ok(())
}

const RUN: &str = "SELECT name, started_at, finished_at, ok_at, error, data FROM job_runs";

/// The last run of one job. `None`: it never ran.
pub fn last(c: &Conn, name: &str) -> Result<Option<JobRun>, StoreError> {
    Ok(c.prepare_cached(&format!("{RUN} WHERE name = ?1"))?.query_row([name], read).optional()?)
}

/// The last run of every job, by name.
pub fn all(c: &Conn) -> Result<Vec<JobRun>, StoreError> {
    let mut statement = c.prepare_cached(&format!("{RUN} ORDER BY name"))?;
    let runs = statement.query_map((), read)?.collect::<Result<_, _>>()?;
    Ok(runs)
}

/// Keeps small numbers for the operators' charts, for example `core_p95_us`. They are deleted after 30 days.
pub fn minute(tx: &Tx, at: Ms, values: &[(&str, i64)]) -> Result<(), StoreError> {
    let at = Ms::new(at.get() - at.get().rem_euclid(60_000));
    let mut statement = tx.prepare_cached(
        "INSERT INTO minutes (at, name, value) VALUES (?1, ?2, ?3)
         ON CONFLICT (at, name) DO UPDATE SET value = excluded.value",
    )?;
    for (name, value) in values {
        statement.execute((at, name, value))?;
    }
    Ok(())
}

/// One number over time, oldest first; `to` is not included.
pub fn minutes(c: &Conn, name: &str, from: Ms, to: Ms) -> Result<Vec<(Ms, i64)>, StoreError> {
    let sql = "SELECT at, value FROM minutes WHERE at >= ?1 AND at < ?2 AND name = ?3 ORDER BY at";
    let mut statement = c.prepare_cached(sql)?;
    let values = statement.query_map((from, to, name), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    Ok(values)
}
