//! How long a question may take, and how it may look for its rows.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use blance_store::{Conn, StoreError, trace};
use blance_testkit::TestDb;

/// A question of a page may take this long, all its statements together. The machine that runs the tests does other
/// things too, so a slow question is asked again, and the best time counts.
const FAST: Duration = Duration::from_millis(20);
/// So many steps of SQLite's machine take a free computer half of that: more time is the fault of its neighbours.
const FEW_STEPS: u64 = 1_000_000;
const TRIES: usize = 12;

static BEGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Time that this thread has worked: other programs on the machine do not count.
fn busy() -> Duration {
    let facts = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
    let nanos = facts.split(' ').next().and_then(|n| n.parse().ok());
    nanos.map_or_else(|| BEGIN.elapsed(), Duration::from_nanos)
}

/// Asks several times, and checks how long the statements took and how they found their rows.
pub async fn fast<T: Send + 'static>(
    db: &TestDb,
    name: &str,
    ask: impl Fn(&Conn) -> Result<T, StoreError> + Clone + Send + 'static,
) -> T {
    let mut best = Duration::MAX;
    let mut ran = Vec::new();
    let mut answer = None;
    for _ in 0..TRIES {
        trace::start();
        let ask = ask.clone();
        let (found, all) = db
            .read(move |c| {
                let start = busy();
                Ok((ask(c)?, busy().saturating_sub(start)))
            })
            .await;
        answer = Some(found);
        ran = trace::stop();
        // The database measures each statement in whole milliseconds, one that waits while others run twice, and the time
        // that other programs take. From outside it is exact, but with the reading of the rows, which is slow without
        // optimisation. The smaller of the two is still more than the truth.
        best = best.min(all).min(ran.iter().map(|r| r.took).sum());
        if best < FAST / 2 {
            break;
        }
    }
    let slowest = ran.iter().max_by_key(|r| r.took).unwrap();
    let steps: u64 = ran.iter().map(|r| r.steps).sum();
    println!("{:>8.2} ms {steps:>8} steps {:>4} statements  {name}", best.as_secs_f64() * 1e3, ran.len());
    assert!(best < FAST || steps < FEW_STEPS, "{name} took {best:?}, {steps} steps, most of it: {}", slowest.sql);
    for one in ran {
        plan(db, name, one.sql).await;
    }
    answer.unwrap()
}

/// Checks how many times as much work as one walk through the hourly totals of the first customer an answer is. Time says
/// little about a question that reads very much: its speed is that of the memory, which all programs share.
pub async fn walks<T: Send + 'static>(
    db: &TestDb,
    name: &str,
    most: f64,
    ask: impl Fn(&Conn) -> Result<T, StoreError> + Clone + Send + 'static,
) {
    let walk = |c: &Conn| {
        let mut statement = c.prepare_cached("SELECT sum(cost) FROM usage_hours WHERE user_id = 1 AND hour > 0")?;
        Ok(statement.query_row((), |r| r.get::<_, i64>(0))?)
    };
    let times = steps(db, ask).await as f64 / steps(db, walk).await as f64;
    println!("{times:>8.2} walks {name}");
    assert!(times < most, "{name} is as much work as {times:.1} walks through all rows");
}

/// Steps of SQLite's machine for all statements of a question. It is asked twice, because only the second time is exact.
async fn steps<T: Send + 'static>(
    db: &TestDb,
    ask: impl Fn(&Conn) -> Result<T, StoreError> + Clone + Send + 'static,
) -> u64 {
    let mut steps = 0;
    for _ in 0..2 {
        trace::start();
        db.read(ask.clone()).await;
        steps = trace::stop().iter().map(|r| r.steps).sum();
    }
    steps
}

/// Tables that stay small, or that are read whole on purpose: every row in them is of use.
const SMALL: &[&str] =
    &["o", "holds", "models", "providers", "m", "p", "switches", "job_runs", "leases", "operators", "schema_info"];
/// Operators look through all customers, all top-up codes and all open privacy requests: thousands of rows, on purpose.
const WALKED: &[&str] = &["u", "users", "topup_codes"];

/// Indexes that hold only the few rows that wait for something: reading all of them is the question.
const FEW: &[&str] = &["outbox_due", "outbox_failed", "orders_alert", "order_payloads_unknown"];

/// No statement may walk through a large table: `SCAN` without an index that narrows it.
async fn plan(db: &TestDb, name: &str, sql: String) {
    if !sql.trim_start().to_uppercase().starts_with("SELECT") {
        return;
    }
    let explain = format!("EXPLAIN QUERY PLAN {sql}");
    let steps: Vec<String> = db
        .read(move |c| {
            let mut statement = c.prepare(&explain)?;
            let steps = statement.query_map((), |r| r.get(3))?.collect::<Result<_, _>>()?;
            Ok(steps)
        })
        .await;
    for step in &steps {
        if let Some(rest) = step.strip_prefix("SCAN ") {
            let table = rest.split(' ').next().unwrap();
            let is_walk = name.starts_with("ops") && WALKED.contains(&table);
            let is_few = FEW.iter().any(|index| rest.ends_with(&format!("INDEX {index}")));
            let is_fine = is_walk || is_few || SMALL.contains(&table) || table.starts_with('(') || table == "CONSTANT";
            assert!(is_fine, "{name} scans {table}:\n{sql}\n{steps:#?}");
        }
    }
}
