use blance_accounts::Operator;
use blance_common::Ms;
use blance_store::jobs::{self, JobRun};
use blance_store::names::Scope;
use blance_store::switches::Target;
use blance_store::{APP_VERSION, Conn, StoreError, leases, ledger};
use rusqlite::OptionalExtension as _;
use serde::Serialize;
use serde_json::Value;

use crate::days::DAY;
use crate::sql::count;

/// A server that has a row, alive or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Server {
    pub instance: String,
    /// `blue` or `green`
    pub slot: String,
    pub version: String,
    pub started_at: Option<Ms>,
    /// It renews this every five seconds. In the past: it has stopped, or its clock is wrong.
    pub until: Ms,
    /// It runs the jobs.
    pub active: bool,
    /// It answers this question.
    pub is_this: bool,
}

/// Mails and messages on their way out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Outbox {
    pub waiting: u64,
    /// The one that should have gone first.
    pub oldest_due: Option<Ms>,
    /// Given up in the last day.
    pub failed: u64,
}

/// How fast we are, from the minutes of the last hour, and how fast the providers are: the two numbers of 80-server.md 6.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Speed {
    /// Time that we add before a request is sent, 95 of 100 requests, microseconds.
    pub own_p95_us: Option<i64>,
    /// The same by quarter of an hour, for the last day.
    pub own_day: Vec<(Ms, i64)>,
}

/// The facts of the health page that stand in the database (PAR-163).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Health {
    pub version: &'static str,
    /// Newest step of the schema, and when it was taken.
    pub schema: i64,
    pub schema_at: Ms,
    pub servers: Vec<Server>,
    /// Name, times, error and facts of the last run of every job. `blancectl` writes `backup`, `drill`, `disk`, `replica`.
    #[serde(serialize_with = "job_rows")]
    pub jobs: Vec<JobRun>,
    pub outbox: Outbox,
    pub holds: u64,
    pub oldest_hold_at: Option<Ms>,
    pub database_bytes: u64,
    /// Older requests are kept as hourly totals only.
    pub requests_from: Ms,
    pub speed: Speed,
}

fn job_rows<S: serde::Serializer>(jobs: &[JobRun], s: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Row<'a> {
        name: &'a str,
        started_at: Option<Ms>,
        finished_at: Option<Ms>,
        ok_at: Option<Ms>,
        error: Option<&'a str>,
        data: &'a Value,
    }
    s.collect_seq(jobs.iter().map(|job| Row {
        name: &job.name,
        started_at: job.started_at,
        finished_at: job.finished_at,
        ok_at: job.ok_at,
        error: job.error.as_deref(),
        data: &job.data,
    }))
}

/// How the service is doing.
pub fn health(c: &Conn, _: &Operator) -> Result<Health, StoreError> {
    let active = leases::active(c)?;
    let servers = leases::all(c)?
        .into_iter()
        .map(|lease| Server {
            active: active.as_deref() == Some(&lease.instance),
            is_this: lease.instance == c.instance(),
            slot: lease.about.slot,
            version: lease.about.version,
            started_at: lease.about.started_at,
            until: lease.until,
            instance: lease.instance,
        })
        .collect();
    let (schema, schema_at) = c
        .prepare_cached("SELECT version, applied_at FROM schema_info ORDER BY version DESC LIMIT 1")?
        .query_row((), |r| Ok((r.get(0)?, r.get(1)?)))?;
    let (holds, oldest_hold_at) = ledger::open_holds(c)?;
    let pages: i64 = c.query_row("PRAGMA page_count", (), |r| r.get(0))?;
    let size: i64 = c.query_row("PRAGMA page_size", (), |r| r.get(0))?;
    Ok(Health {
        version: APP_VERSION,
        schema,
        schema_at,
        servers,
        jobs: jobs::all(c)?,
        outbox: outbox(c)?,
        holds,
        oldest_hold_at,
        database_bytes: u64::try_from(pages.saturating_mul(size)).unwrap_or(0),
        requests_from: c.settings().requests_from,
        speed: speed(c)?,
    })
}

pub(super) fn outbox(c: &Conn) -> Result<Outbox, StoreError> {
    let sql = "SELECT count(*), min(next_at) FROM outbox INDEXED BY outbox_due WHERE state IN ('queued', 'sending')";
    let (waiting, oldest_due) = c.prepare_cached(sql)?.query_row((), |r| Ok((count(r, 0)?, r.get(1)?)))?;
    let sql = "SELECT count(*) FROM outbox INDEXED BY outbox_failed WHERE state = 'failed' AND created_at >= ?1";
    let failed = c.prepare_cached(sql)?.query_row([c.now().get() - DAY], |r| count(r, 0))?;
    Ok(Outbox { waiting, oldest_due, failed })
}

/// The newest value of a number, when it is not older than an hour.
pub(super) fn newest_minute(c: &Conn, name: &str) -> Result<Option<i64>, StoreError> {
    let sql = "SELECT value FROM minutes WHERE at >= ?1 AND name = ?2 ORDER BY at DESC LIMIT 1";
    Ok(c.prepare_cached(sql)?.query_row((c.now().get() - DAY / 24, name), |r| r.get(0)).optional()?)
}

/// The largest value of each quarter of an hour of the last day.
pub(super) fn quarters(c: &Conn, name: &str) -> Result<Vec<(Ms, i64)>, StoreError> {
    const QUARTER: i64 = DAY / 96;
    let now = c.now();
    let mut quarters: Vec<(Ms, i64)> = Vec::new();
    for (at, value) in jobs::minutes(c, name, Ms::new(now.get() - DAY), now)? {
        let at = Ms::new(at.get() - at.get().rem_euclid(QUARTER));
        match quarters.last_mut() {
            Some(last) if last.0 == at => last.1 = last.1.max(value),
            _ => quarters.push((at, value)),
        }
    }
    Ok(quarters)
}

fn speed(c: &Conn) -> Result<Speed, StoreError> {
    Ok(Speed { own_p95_us: newest_minute(c, "core_p95_us")?, own_day: quarters(c, "core_p95_us")? })
}

/// An emergency stop, with the name of what it stops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SwitchRow {
    pub scope: Scope,
    /// As the switch is lifted again.
    pub target: String,
    /// The name of the provider, the model, the customer or the key. Empty for the others.
    pub name: String,
    pub reason: String,
    pub public_text: Option<String>,
    pub stop_running: bool,
    pub set_by: String,
    pub set_at: Ms,
    pub until: Option<Ms>,
    /// `false`: its time is over, and nothing is stopped any more.
    pub in_force: bool,
}

/// Every stop that is set, the newest first.
pub fn switches(c: &Conn, _: &Operator) -> Result<Vec<SwitchRow>, StoreError> {
    all_switches(c)
}

pub(super) fn all_switches(c: &Conn) -> Result<Vec<SwitchRow>, StoreError> {
    let catalogue = c.catalogue();
    let named = |sql: &str, id: String| -> Result<String, StoreError> {
        Ok(c.prepare_cached(sql)?.query_row([id], |r| r.get(0)).optional()?.unwrap_or_default())
    };
    const CUSTOMER: &str = "SELECT username FROM users WHERE public_id = ?1";
    let provider = |id| catalogue.provider(id).map_or_else(String::new, |p| p.name.clone());
    let mut rows = Vec::new();
    for switch in &catalogue.switches {
        let name = match &switch.target {
            Target::Provider(id) => provider(*id),
            Target::Model(id) => catalogue.model_by_id(*id).map_or_else(String::new, |m| m.slug.clone()),
            Target::Customer(id) => named(CUSTOMER, id.to_string())?,
            Target::CustomerProvider(id, at) => format!("{} at {}", named(CUSTOMER, id.to_string())?, provider(*at)),
            Target::Key(id) => named("SELECT name FROM api_keys WHERE public_id = ?1", id.to_string())?,
            _ => String::new(),
        };
        rows.push(SwitchRow {
            scope: switch.target.scope(),
            target: switch.target.text(),
            name,
            reason: switch.reason.clone(),
            public_text: switch.public_text.clone(),
            stop_running: switch.stop_running,
            set_by: switch.set_by.clone(),
            set_at: switch.set_at,
            until: switch.until,
            in_force: switch.is_in_force(c.now()),
        });
    }
    Ok(rows)
}
