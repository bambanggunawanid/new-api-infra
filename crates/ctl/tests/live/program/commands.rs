//! What `docker exec` and `docker run` call: small questions to the running server, and work on the file.

use std::fs;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::{Failure, mood, store, var};

/// What was closed, blocked and switched off. A restore replays it.
const JOURNAL: &str = "/journal/closed.jsonl";

pub async fn run(args: &[&str]) -> Result<(), Failure> {
    match args {
        ["health"] => {
            let answer = get(&var("BLANCE_PUBLIC_BIND")?, "/healthz").await?;
            if answer.status().is_success() { Ok(()) } else { Err(format!("health: {}", answer.status()).into()) }
        }
        ["probe", "get", door, path] => {
            let at = var(if *door == "ops" { "BLANCE_OPS_BIND" } else { "BLANCE_PUBLIC_BIND" })?;
            let answer = get(&at, path).await?;
            println!("{}", json!({ "status": answer.status().as_u16(), "headers": {}, "body": answer.text().await? }));
            Ok(())
        }
        ["probe", "stream"] => stream().await,
        ["probe", "facts"] => facts(),
        ["take-active"] => {
            if mood() == "no-jobs" {
                return Err("the jobs are held by somebody else".into());
            }
            store::set_note(&store::open(store::FILE)?, "active", &var("BLANCE_SLOT")?)
        }
        ["record", name, ..] => {
            store::set_note(&store::open(store::FILE)?, &format!("record-{name}"), &store::now().to_string())
        }
        ["backup-into", to] => {
            store::open(store::FILE)?.execute("VACUUM INTO ?1", [to])?;
            Ok(())
        }
        ["check-config"] => master_key().map(|_| ()),
        ["migrate", "--dry-run"] if mood() == "too-old" => {
            Err("This database needs version 9.9 or newer. Nothing was changed.".into())
        }
        ["migrate", "--dry-run"] => Ok(()),
        ["doctor", "--json"] => doctor(),
        ["after-restore", operator] => after_restore(operator),
        ["key", act, name] => key(act, name),
        ["numbers"] => {
            let db = store::open(store::FILE)?;
            println!(
                "{}",
                json!({ "requests": store::count(&db, "request")?, "jobs": store::count(&db, "job")?, "overlaps": overlaps(&db)? })
            );
            Ok(())
        }
        other => Err(format!("unknown command {other:?}").into()),
    }
}

async fn get(at: &str, path: &str) -> Result<reqwest::Response, Failure> {
    Ok(client()?.get(format!("http://{at}{path}")).send().await?)
}

fn client() -> Result<reqwest::Client, Failure> {
    Ok(reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(4)).build()?)
}

async fn stream() -> Result<(), Failure> {
    let begin = Instant::now();
    let mut answer = client()?
        .post(format!("http://{}/v1/messages", var("BLANCE_PUBLIC_BIND")?))
        .header("authorization", format!("Bearer {}", var("VERIFY_API_KEY")?))
        .body(var("VERIFY_MODEL")?)
        .send()
        .await?;
    let status = answer.status().as_u16();
    let (mut text, mut times) = (String::new(), Vec::new());
    while let Some(piece) = answer.chunk().await? {
        text.push_str(&String::from_utf8_lossy(&piece));
        times.push(begin.elapsed().as_millis());
    }
    let spread = times.last().zip(times.first()).map_or(0, |(last, first)| last - first);
    let ended = text.contains("message_stop");
    println!(
        "{}",
        json!({ "status": status, "events": text.matches("data:").count(), "spread_ms": spread, "ended": ended, "message": text.chars().take(80).collect::<String>() })
    );
    Ok(())
}

fn facts() -> Result<(), Failure> {
    let db = store::open(store::FILE)?;
    let last: Option<i64> = db.query_row("SELECT max(at) FROM request", [], |row| row.get(0))?;
    println!(
        "{}",
        json!({
            "active_slot": store::note(&db, "active")?, "live_servers": store::alive(&db)?, "pending_migrations": 0,
            "mail": "ok", "payments": { "provider": "none" }, "cap_required": true, "ledger_problems": 0,
            "master_key_confirmed": true, "unapproved_providers": [], "approved_providers": 1, "terms_published": true,
            "usd_rate_set": true, "newest_ledger_at": last.map(rfc3339)
        })
    );
    Ok(())
}

fn rfc3339(ms: i64) -> String {
    blance_common::Ms::new(ms).rfc3339()
}

/// The first master key of the settings file that only the container sees.
pub fn master_key() -> Result<String, Failure> {
    let settings = fs::read_to_string("/run/secrets/core.env")?;
    let key = settings
        .lines()
        .find_map(|line| line.strip_prefix("CORE_MASTER_KEYS="))
        .ok_or("CORE_MASTER_KEYS is missing")?;
    Ok(key.trim_matches(['\'', '"']).to_owned())
}

fn doctor() -> Result<(), Failure> {
    let mut problems = Vec::new();
    let mut last = None;
    match look() {
        Ok((found, at)) => (problems, last) = (found, at),
        Err(error) => problems.push(error.to_string()),
    }
    println!("{}", json!({ "ok": problems.is_empty(), "problems": problems, "newest_ledger_at": last.map(rfc3339) }));
    if problems.is_empty() { Ok(()) } else { Err("the database is not good".into()) }
}

fn look() -> Result<(Vec<String>, Option<i64>), Failure> {
    if !fs::exists(store::FILE)? {
        return Err("there is no database".into());
    }
    let db = store::open(store::FILE)?;
    let whole: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    let mut problems = Vec::new();
    if whole != "ok" {
        problems.push(whole);
    }
    if store::note(&db, "master")?.is_some_and(|key| master_key().ok() != Some(key)) {
        problems.push("The master key does not open this database.".to_owned());
    }
    Ok((problems, db.query_row("SELECT max(at) FROM request", [], |row| row.get(0))?))
}

fn after_restore(operator: &str) -> Result<(), Failure> {
    let db = store::open(store::FILE)?;
    store::set_note(&db, "operator", operator)?;
    for line in fs::read_to_string(JOURNAL).unwrap_or_default().lines() {
        let line: serde_json::Value = serde_json::from_str(line)?;
        db.execute("UPDATE api_key SET state = 'closed' WHERE name = ?1", [line["id"].as_str()])?;
    }
    Ok(())
}

fn key(act: &str, name: &str) -> Result<(), Failure> {
    let db = store::open(store::FILE)?;
    match act {
        "add" => db.execute("INSERT INTO api_key VALUES(?1, 'works')", [name])?,
        "close" => {
            use std::io::Write as _;
            let mut journal = fs::OpenOptions::new().create(true).append(true).open(JOURNAL)?;
            writeln!(journal, "{}", json!({ "kind": "key_closed", "id": name }))?;
            db.execute("UPDATE api_key SET state = 'closed' WHERE name = ?1", [name])?
        }
        _ => {
            let state: String = db.query_row("SELECT state FROM api_key WHERE name = ?1", [name], |row| row.get(0))?;
            println!("{state}");
            1
        }
    };
    Ok(())
}

/// How often the background jobs changed from one server to the other and back within a second: both had them.
fn overlaps(db: &rusqlite::Connection) -> Result<usize, Failure> {
    let mut rows = db.prepare("SELECT slot, at FROM job ORDER BY id")?;
    let jobs: Vec<(String, i64)> =
        rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?;
    Ok(jobs.windows(3).filter(|w| w[0].0 != w[1].0 && w[1].0 != w[2].0 && w[2].1 - w[0].1 < 1500).count())
}
