use std::time::Duration;

use blance_common::Ms;
use serde_json::json;

use super::{Alarm, Memory};
use crate::accesslog::count;
use crate::backup::continuous;
use crate::ctl::{Ctl, Settings};
use crate::deploy::smoke;
use crate::docker::Container;
use crate::files::size;
use crate::guard;
use crate::http::Ask;
use crate::lock::Lock;
use crate::state::State;
use crate::time::long;
use crate::verify::doors;

const HOUR: Duration = Duration::from_hours(1);
/// A write-ahead log this large means that nobody copies it into the database any more.
const LARGE_WAL: u64 = 200_000_000;
/// How long the bucket may be behind the database.
const REPLICA_BEHIND: Duration = Duration::from_mins(15);

/// Looks at everything and returns what is wrong.
pub fn look(ctl: &Ctl, settings: Option<&Settings>, state: &State, memory: &mut Memory) -> Vec<Alarm> {
    let now = ctl.time.now();
    let mut found = Vec::new();
    let containers = match ctl.docker.containers() {
        Ok(containers) => containers,
        Err(error) => {
            found.push(Alarm::new("docker", format!("Docker does not answer: {}", error.what)).after(2));
            return found;
        }
    };
    let server = server(ctl, state, &containers, memory);
    if server.is_none()
        && let Some(settings) = settings
        && state.live.is_some()
        && let Err(error) = doors::reaches_server(ctl, &settings.host)
    {
        found.push(Alarm::new("edge", error.to_string().replace("\n ", "")).after(3));
    }
    found.extend(server);
    found.extend(restarts(&containers, memory, now));
    found.extend(memory_use(ctl, state, &containers));
    found.extend(errors(ctl, now));
    found.extend(disk(ctl));
    found.extend(regular(ctl, settings, now));
    if ctl.files.exists("/var/run/reboot-required".as_ref()) {
        found
            .push(Alarm::new("reboot", "A security update waits for a restart. At a quiet hour: sudo reboot.").daily());
    }
    // Things that cost a request to somebody else, or a little time.
    if memory.hourly.is_none_or(|at| now.since(at) >= HOUR) {
        memory.hourly = Some(now);
        let slow = [firewall(ctl), certificates(ctl, settings, now), replica(ctl, settings, state, &containers, now)];
        let slow = slow.concat();
        memory.hourly_alarms = slow.into_iter().map(|a| (a.key, a.text)).collect();
        record(ctl, state);
    }
    found.extend(memory.hourly_alarms.iter().map(|(key, text)| Alarm::new(key, text).daily()));
    found
}

fn server(ctl: &Ctl, state: &State, containers: &[Container], memory: &mut Memory) -> Option<Alarm> {
    let slot = state.live?;
    let why = match smoke::get(ctl, slot, "ops", "/readyz", None) {
        Ok(page) if page.status == 200 => return None,
        Ok(page) => format!("{} {}", page.status, smoke::first_line(&page.body)),
        Err(error) => error.what,
    };
    // Docker starts a program again that ended, never one that hangs.
    let now = ctl.time.now();
    let bad = memory.alarms.get("core").map_or(0, |seen| seen.count) + 1;
    let hangs = containers.iter().any(|c| c.service == slot.service() && c.health == "unhealthy");
    let rested = memory.helped.is_none_or(|at| now.since(at) > Duration::from_mins(15));
    let mut help = String::new();
    if bad >= 3 && hangs && rested && !Lock::is_taken(&ctl.layout) {
        memory.helped = Some(now);
        let name = containers.iter().find(|c| c.service == slot.service()).map_or("", |c| c.name.as_str());
        help = match ctl.docker.restart(name) {
            Ok(()) => " It hung and was started again.".to_owned(),
            Err(error) => format!(" Starting it again failed: {}", error.what),
        };
    }
    Some(
        Alarm::new("core", format!("The server does not answer: {why}.{help} Look: blancectl logs {}", slot.service()))
            .after(3),
    )
}

/// More than two new starts within ten minutes.
fn restarts(containers: &[Container], memory: &mut Memory, now: Ms) -> Vec<Alarm> {
    memory.restarts.retain(|name, _| containers.iter().any(|c| c.name == *name));
    let mut found = Vec::new();
    for container in containers {
        let first = !memory.restarts.contains_key(&container.name);
        let seen = memory.restarts.entry(container.name.clone()).or_default();
        if container.restarts > seen.count && !first {
            let new = usize::try_from(container.restarts - seen.count).unwrap_or(9).min(9);
            seen.times.extend(std::iter::repeat_n(now, new));
        }
        seen.count = container.restarts;
        seen.times.retain(|at| now.since(*at) < Duration::from_mins(10));
        if seen.times.len() > 2 {
            let why = if container.out_of_memory { ", for lack of memory" } else { "" };
            found.push(Alarm::new(
                format!("restarts:{}", container.service),
                format!(
                    "{} started again {} times in 10 minutes{why}. Look: blancectl logs {}",
                    container.service,
                    seen.times.len(),
                    container.service
                ),
            ));
        }
    }
    found
}

fn memory_use(ctl: &Ctl, state: &State, containers: &[Container]) -> Option<Alarm> {
    let slot = state.live?;
    let container = containers.iter().find(|c| c.service == slot.service() && c.running())?;
    let percent = ctl.docker.memory(&container.name).ok()?;
    (percent > 70.0).then(|| {
        Alarm::new(
            "memory",
            format!("The server uses {percent:.0} % of its memory. blancectl deploy --same starts it fresh."),
        )
        .after(5)
    })
}

fn errors(ctl: &Ctl, now: Ms) -> Option<Alarm> {
    let rate = count(&*ctl.files, &ctl.layout, now.minus(Duration::from_mins(5)), now, None).ok()?;
    let requests = rate.asked();
    if rate.is_bad() {
        let text = format!("{} of {requests} requests of the last 5 minutes ended in an error of ours.", rate.errors);
        return Some(Alarm::new("errors", text));
    }
    if rate.is_closed() {
        let text = format!(
            "{} of {requests} requests of the last 5 minutes were turned away with 503, from {} of {} customers. Is everything \
             stopped on purpose? blancectl server switch list",
            rate.busy, rate.lost, rate.people
        );
        return Some(Alarm::new("closed", text).after(2));
    }
    rate.is_silent().then(|| {
        let text = format!(
            "{} of {requests} requests of the last 5 minutes got no answer, and the customers gave up. blancectl logs core",
            rate.left
        );
        Alarm::new("silent", text).after(2)
    })
}

fn disk(ctl: &Ctl) -> Vec<Alarm> {
    let mut found = Vec::new();
    if let Ok(space) = ctl.files.space(&ctl.layout.root) {
        let used = 100 - space.free_percent().min(100);
        let text =
            format!("The disk is {used} % full, {} are free. docker image prune --all helps first.", size(space.free));
        if used >= 90 {
            found.push(Alarm::new("disk-critical", text));
        } else if used >= 80 {
            found.push(Alarm::new("disk", text).daily());
        }
    }
    let wal = ctl.files.meta(&ctl.layout.path("data/blance.db-wal")).ok().flatten().map_or(0, |m| m.size);
    if wal > LARGE_WAL {
        found.push(
            Alarm::new(
                "wal",
                format!(
                    "The database's log has grown to {}. Restart Litestream: blancectl restart litestream",
                    size(wal)
                ),
            )
            .after(5),
        );
    }
    found
}

/// Backup and drill. A machine without a single copy is told after its first day, not in its first minute.
fn regular(ctl: &Ctl, settings: Option<&Settings>, now: Ms) -> Vec<Alarm> {
    if settings.is_none() || !ctl.files.exists(&ctl.layout.database()) {
        return Vec::new();
    }
    let notes = crate::notes::load(&*ctl.files, &ctl.layout);
    let begun = ctl.files.meta(&ctl.layout.path(".begun")).ok().flatten().map(|m| m.modified);
    let mut found = Vec::new();
    for (name, limit, what) in [("backup", HOUR * 26, "backup"), ("drill", HOUR * 24 * 8, "restore drill")] {
        let note = notes.get(name);
        if let Some(error) = note.and_then(|n| n.error.as_ref()) {
            found.push(Alarm::new(
                name,
                format!(
                    "The last {what} failed: {}. blancectl {name} tries again",
                    crate::deploy::smoke::first_line(error)
                ),
            ));
            continue;
        }
        let Some(last) = note.and_then(|n| n.ok_at).or(begun) else { continue };
        let age = now.since(last);
        if age > limit {
            found.push(Alarm::new(name, format!("There was no {what} for {}. blancectl {name}", long(age))).daily());
        }
    }
    found
}

fn firewall(ctl: &Ctl) -> Vec<Alarm> {
    let found = guard::firewall(ctl).err();
    found.map(|error| Alarm::new("firewall", error.to_string().replace("\n ", ""))).into_iter().collect()
}

fn certificates(ctl: &Ctl, settings: Option<&Settings>, now: Ms) -> Vec<Alarm> {
    let Some(settings) = settings else { return Vec::new() };
    let mut found = Vec::new();
    for origin in [&settings.host.site, &settings.host.api] {
        let Ok(answer) = ctl.http.send(&Ask::get(origin.at("/healthz"))) else { continue };
        let left = answer.certificate_until.map(|until| until.since(now));
        if left.is_some_and(|left| left < HOUR * 24 * 14) {
            found.push(Alarm::new(
                format!("certificate:{}", origin.host()),
                format!(
                    "The certificate of {} ends in {}. Look in Cloudflare: SSL/TLS, Edge certificates",
                    origin.host(),
                    long(left.unwrap_or_default())
                ),
            ));
        }
    }
    found
}

/// Compares the newest piece in the bucket with the last change of the database.
fn replica(ctl: &Ctl, settings: Option<&Settings>, state: &State, containers: &[Container], now: Ms) -> Vec<Alarm> {
    if !settings.is_some_and(|s| s.host.replica) {
        return Vec::new();
    }
    if let Some(settings) = settings
        && let Some(why) = continuous::waits(ctl, settings)
            .unwrap_or_else(Some)
            .or(continuous::elsewhere(ctl, settings).unwrap_or_else(Some))
    {
        ctl.record(state, "replica", Some(&why.what), &json!({ "at": now }));
        return vec![Alarm::new("replica", why.to_string().replace("\n ", ""))];
    }
    let alarm = |text: String| vec![Alarm::new("replica", format!("{text} Look: blancectl logs litestream"))];
    let Some(container) = containers.iter().find(|c| c.service == "litestream" && c.running()) else {
        return alarm("The continuous copy of the database does not run.".to_owned());
    };
    // All levels: the lowest one holds only the last five minutes, and an idle database leaves it empty.
    let args = ["litestream", "ltx", "-config", "/etc/blance/litestream.yml", "-level", "all", "/data/blance.db"];
    let output =
        match ctl.docker.exec(&container.name, &args, &std::collections::BTreeMap::new(), Duration::from_mins(1)) {
            Ok(output) if output.ok() => output,
            Ok(output) => return alarm(format!("The bucket of the continuous copy cannot be read: {}", output.tail())),
            Err(error) => return alarm(error.what),
        };
    let newest = output.text().split_whitespace().filter_map(Ms::parse).max();
    let changed = ["data/blance.db-wal", "data/blance.db"]
        .into_iter()
        .filter_map(|name| ctl.files.meta(&ctl.layout.path(name)).ok().flatten())
        .map(|meta| meta.modified)
        .max();
    let behind = match (newest, changed) {
        (Some(newest), Some(changed)) => changed.since(newest),
        _ => return alarm("The bucket of the continuous copy is empty.".to_owned()),
    };
    let late = behind > REPLICA_BEHIND;
    let error = late.then(|| format!("The continuous copy is {} behind.", long(behind)));
    ctl.record(state, "replica", error.as_deref(), &json!({ "behind_seconds": behind.as_secs(), "at": now }));
    error.map(alarm).unwrap_or_default()
}

/// Numbers for Service, Health in the operator console.
fn record(ctl: &Ctl, state: &State) {
    if let Ok(space) = ctl.files.space(&ctl.layout.root) {
        ctl.record(state, "disk", None, &json!({ "total": space.total, "free": space.free }));
    }
}
