//! `/service/health`: versions, servers, jobs, backups, disk, mail, speed, keys (PAR-163).

use blance_common::Ms;
use blance_money::text;
use blance_store::catalogue::Provider;
use blance_store::jobs::JobRun;
use blance_ui::Section;
use blance_views::ops;
use serde_json::{Value, json};

use super::tabs;
use crate::act::{Done, Input, Review, Sheet, run};
use crate::desk::{Answer, Desk};
use crate::words;

/// A job that people look for first.
struct Known {
    job: &'static str,
    name: &'static str,
    /// It is late when it went well longer ago than this.
    hours: u64,
    /// What to do on the machine when it does not go well, and the command for it.
    advice: &'static str,
    command: &'static str,
}

const fn known(
    job: &'static str,
    name: &'static str,
    hours: u64,
    advice: &'static str,
    command: &'static str,
) -> Known {
    Known { job, name, hours, advice, command }
}

const KNOWN: [Known; 8] = [
    known("backup", "Backup", 26, "Free space on the machine if there is none, then make one now.", "blancectl backup"),
    known("drill", "Backup tried out", 8 * 24, "Try the newest copy out now.", "blancectl drill"),
    known("replica", "Second copy", 1, "Start the copying again.", "blancectl restart litestream"),
    known("disk", "Disk", 1, "The machine does not look after itself any more. Look once by hand.", "blancectl watch"),
    known("payments", "Asking about payments", 1, "Read what the server writes about it.", "blancectl logs core"),
    known("mail", "Sending mail", 1, "Read what the server writes about it.", "blancectl logs core"),
    known("ledger_check", "Checking the books", 26, "Read what the server writes about it.", "blancectl logs core"),
    known("purge", "Deleting what is old", 3, "Read what the server writes about it.", "blancectl logs core"),
];

const OTHERS: (&str, &str) = ("Read what the server writes about it.", "blancectl logs core");

fn find(job: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|known| known.job == job)
}

/// A job that did not go well: Today and this page name the same ones.
pub(crate) struct Trouble {
    pub job: String,
    pub name: String,
    /// `None`: it did not fail, it has not run for too long.
    pub error: Option<String>,
    pub ok_at: Option<Ms>,
    pub advice: &'static str,
    pub command: &'static str,
}

/// `None`: the job is fine.
pub(crate) fn trouble(run: &JobRun, now: Ms) -> Option<Trouble> {
    let known = find(&run.name);
    let is_late = |known: &Known| run.ok_at.is_none_or(|at| now.since(at).as_secs() > known.hours * 3_600);
    if run.error.is_none() && !known.is_some_and(is_late) {
        return None;
    }
    let (advice, command) = known.map_or(OTHERS, |known| (known.advice, known.command));
    Some(Trouble {
        job: run.name.clone(),
        name: name_of(&run.name),
        error: run.error.clone(),
        ok_at: run.ok_at,
        advice,
        command,
    })
}

fn name_of(job: &str) -> String {
    find(job).map_or_else(|| words::capital(&job.replace(['_', ':'], " ")), |known| known.name.to_owned())
}

fn bytes(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (bytes * 10, 0);
    while value >= 10_000 && unit + 1 < units.len() {
        value /= 1_000;
        unit += 1;
    }
    let (whole, tenth) = (value / 10, value % 10);
    let number =
        if whole >= 100 || tenth == 0 { text::count(whole) } else { format!("{},{tenth}", text::count(whole)) };
    text::no_break(&format!("{number} {}", units[unit]))
}

/// Small facts that a job leaves, in words.
fn facts(run: &JobRun) -> String {
    let Some(map) = run.data.as_object() else { return String::new() };
    if run.name == "disk"
        && let (Some(total), Some(free)) = (run.data["total"].as_u64(), run.data["free"].as_u64())
    {
        let used = total.saturating_sub(free).saturating_mul(100).checked_div(total).unwrap_or(0);
        return format!("{used}% used, {} free", bytes(free));
    }
    let shown = |name: &str, value: &Value| match value {
        Value::Number(n) if name == "bytes" || name == "size" => bytes(n.as_u64().unwrap_or(0)),
        Value::Number(n) => n.as_u64().map_or_else(|| n.to_string(), text::count),
        Value::String(text) => text.chars().take(60).collect(),
        other => other.to_string().chars().take(60).collect(),
    };
    let all = map.iter().filter(|(_, v)| !v.is_null()).take(4);
    let words = all.map(|(name, value)| match name.as_str() {
        "bytes" | "size" => shown(name, value),
        _ => format!("{} {}", shown(name, value), name.replace('_', " ")),
    });
    words.collect::<Vec<_>>().join(", ")
}

fn job(run: &JobRun, now: Ms) -> Value {
    let trouble = trouble(run, now);
    let state = match &trouble {
        Some(Trouble { error: Some(_), .. }) => ("stopped", "Failed", "is-stop"),
        Some(_) => ("near", "Too long ago", "is-near"),
        None => ("done", "Went well", ""),
    };
    json!({
        "name": name_of(&run.name), "state": state, "ok_at": run.ok_at, "facts": facts(run),
        "error": run.error.as_deref().map(words::reason),
        "advice": trouble.as_ref().map(|t| json!({"says": t.advice, "command": t.command})),
    })
}

pub(super) async fn page(desk: Desk) -> Answer {
    let health = desk.ask(ops::health).await?;
    let vault = desk.ops.accounts.vault_status().await?;
    let (now, live) = (desk.now(), desk.ops.relay.health());
    let catalogue = desk.ops.store().catalogue();
    // The ones that people look for stand on top, also when they never ran.
    let mut jobs: Vec<Value> = KNOWN
        .iter()
        .map(|known| match health.jobs.iter().find(|run| run.name == known.job) {
            Some(run) => job(run, now),
            None => json!({
                "name": known.name, "state": ("unused", "Never ran", ""), "ok_at": null, "error": null, "facts": "",
                "advice": null,
            }),
        })
        .collect();
    let others = health.jobs.iter().filter(|run| find(&run.name).is_none());
    jobs.extend(others.map(|run| job(run, now)));
    let bad = jobs.iter().filter(|job| job["state"][2] != "").count();
    let alive = |until: Ms| until > now;
    let name = |p: &Provider| p.name.clone();
    let speeds: Vec<Value> = live
        .speed
        .first_byte_p95
        .iter()
        .map(|(id, ms)| json!({"name": catalogue.provider(*id).map(name), "ms": ms}))
        .collect();
    let data = json!({
        "tabs": tabs(), "version": health.version, "schema": health.schema, "schema_at": health.schema_at, "bad": bad,
        "servers": health.servers.iter().map(|s| json!({
            "slot": s.slot, "version": s.version, "started_at": s.started_at, "instance": s.instance, "is_this": s.is_this,
            "active": s.active, "seen_at": s.until,
            "state": if alive(s.until) { ("working", "Running", "") } else { ("blocked", "Stopped", "") },
        })).collect::<Vec<_>>(),
        "jobs": jobs,
        "outbox": health.outbox, "holds": health.holds, "oldest_hold_at": health.oldest_hold_at,
        "database": bytes(health.database_bytes), "requests_from": health.requests_from,
        "in_flight": live.in_flight, "body": bytes(live.body_bytes), "speeds": speeds,
        "own_ms": health.speed.own_p95_us.map(words::ms),
        "own_day": health.speed.own_day.iter().map(|(_, us)| *us as f64 / 1_000.0).collect::<Vec<_>>(),
        "vault": {
            "fingerprint": vault.fingerprint, "version": vault.master_version, "copy_confirmed_at": vault.copy_confirmed_at,
            "waiting": vault.waiting, "closed": vault.closed, "keys": vault.keys.len(),
        },
        "may": desk.is_owner(),
    });
    desk.page(Section::Service, "Health", "ops/service/health.html", data).await
}

/// The person reads the fingerprint from the paper, so this page never shows it (accounts.md 9.3).
pub(super) async fn confirm_copy(desk: Desk) -> Answer {
    let back = ("/service/health", "Health");
    let sheet = Sheet::new(Section::Service, back, "Compare the paper copy", "of the master key.")
        .ask(Input::text("fingerprint", "Fingerprint on the paper").hint("8 characters, printed below the key."))
        .says("Take the paper out and read from it, not from a screen. Then you know that it exists and that it is the right one.")
        .for_owners()
        .says("Without this key nobody can open the sealed parts of a backup: addresses, keys of customers, keys of providers.")
        .at_once();
    let review = |_: &_| Ok(Review::new("", "Compare the paper copy"));
    run(&desk, sheet, review, async |form, by| {
        desk.ops.accounts.confirm_master_copy(by, form.get("fingerprint").to_owned()).await?;
        Ok(Done::to("/service/health", "The paper copy fits. Put it back to its safe place."))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short_and_never_break() {
        let shown = [0, 999, 1_500, 26_000_000_000, 1_300_000].map(bytes);
        assert_eq!(shown, ["0\u{a0}B", "999\u{a0}B", "1,5\u{a0}KB", "26\u{a0}GB", "1,3\u{a0}MB"]);
    }

    #[test]
    fn a_disk_says_how_full_it_is() {
        let run = JobRun {
            name: "disk".to_owned(),
            started_at: None,
            finished_at: None,
            ok_at: None,
            error: None,
            data: json!({"total": 100_000_000_000u64, "free": 26_000_000_000u64}),
        };
        assert_eq!(facts(&run), "74% used, 26\u{a0}GB free");
        assert_eq!(job(&run, Ms::new(1_798_000_000_000))["state"][1], "Too long ago");
    }
}
