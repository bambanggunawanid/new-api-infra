//! `blancectl watch`: once a minute, on its own, also when the server is down.

mod alarms;
mod gather;

use std::collections::BTreeMap;
use std::time::Duration;

use blance_common::Ms;
use serde::{Deserialize, Serialize};

pub use alarms::Alarm;

use crate::ctl::{Ctl, Settings};
use crate::deploy::{drive, end_overdue};
use crate::files::{Files, Own};
use crate::guard;
use crate::layout::Layout;
use crate::lock::Lock;
use crate::notice;
use crate::settings::Contacts;
use crate::state::State;
use crate::time::day;
use crate::trouble::{Result, Trouble};

/// How long access logs stay: they hold addresses of people.
const KEEP_EDGE_DAYS: u64 = 14;
const KEEP_OPS_DAYS: u64 = 90;

/// What one run leaves for the next one, in `watch.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub alarms: alarms::Memory,
    /// Restart counter of each container, and when it was last seen growing.
    pub restarts: BTreeMap<String, Restarts>,
    /// Checks that cost something run only now and then. This is when they ran, and what they found.
    pub hourly: Option<Ms>,
    pub hourly_alarms: Vec<(String, String)>,
    /// When the server was last started again because it hung.
    pub helped: Option<Ms>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restarts {
    pub count: u64,
    pub times: Vec<Ms>,
}

impl Memory {
    fn load(files: &dyn Files, layout: &Layout) -> Self {
        // Forgetting only means that one message comes twice.
        let bytes = files.read(&layout.path("watch.json")).ok().flatten().unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn save(&self, files: &dyn Files, layout: &Layout) -> Result<()> {
        let text = serde_json::to_vec(self).map_err(|error| Trouble::new(error.to_string()))?;
        files.write(&layout.path("watch.json"), &text, Own::PLAIN)
    }
}

/// One round: tidy up, look, tell.
pub fn once(ctl: &Ctl) -> Result<()> {
    let now = ctl.time.now();
    let mut memory = Memory::load(&*ctl.files, &ctl.layout);
    let mut found = Vec::new();
    for error in tidy(ctl, now) {
        ctl.line(format!("{error}"));
        found.push(Alarm::new("tidy", error.what).daily());
    }
    let settings = ctl.settings();
    let good = settings.is_err().then(|| crate::settings::good(&*ctl.files, &ctl.layout)).flatten();
    let good = good.map(|(env, host)| Settings { env, host });
    let state = ctl.state()?;
    found.extend(gather::look(ctl, settings.as_ref().ok().or(good.as_ref()), &state, &mut memory));
    if let Err(error) = &settings {
        let text = format!(
            "The settings have a mistake, and no deploy works: {}",
            error.what.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        found.push(Alarm::new("settings", text).daily());
    }
    // A mistake elsewhere in the file must not silence the message about it.
    let mut contacts =
        crate::settings::read(&*ctl.files, &ctl.layout).map(|env| Contacts::read(&env)).unwrap_or_default();
    if let Some(good) = good {
        contacts.telegram = contacts.telegram.or(good.host.contacts.telegram);
        contacts.watch_heartbeat = contacts.watch_heartbeat.or(good.host.contacts.watch_heartbeat);
    }
    for alarm in &found {
        ctl.line(&alarm.text);
    }
    let (next, message) = alarms::decide(&memory.alarms, &found, now);
    let told = message.as_ref().is_none_or(|text| tell(ctl, &contacts, text));
    if told {
        memory.alarms = next;
    }
    memory.save(&*ctl.files, &ctl.layout)?;
    if found.is_empty() && ctl.say.watched() {
        ctl.line("All is well.");
    }
    // The monitor outside raises the alarm when this machine is dead, and also when a message could not be sent.
    if told {
        notice::heartbeat(&*ctl.http, contacts.watch_heartbeat.as_ref())?;
    }
    settings.map(|_| ())
}

/// `false`: nobody was reached, so the heartbeat stays away and the message is tried again.
fn tell(ctl: &Ctl, contacts: &Contacts, text: &str) -> bool {
    match notice::telegram(&*ctl.http, contacts, text) {
        Ok(sent) => sent,
        Err(error) => {
            ctl.line(format!("{error}"));
            false
        }
    }
}

/// Work that must not wait for a person: interrupted deploys, servers past their time, old logs.
fn tidy(ctl: &Ctl, now: Ms) -> Vec<Trouble> {
    let mut errors = Vec::new();
    match Lock::for_watch(ctl) {
        Ok(Some(_lock)) => {
            let settled = drive::settle(ctl).and_then(|mut state| end_overdue(ctl, &mut state));
            errors.extend(settled.err());
        }
        Ok(None) => {}
        Err(error) => errors.push(error),
    }
    for (path, own) in guard::loose(ctl) {
        let text = format!("{} was open to other users of this machine. It is closed again.", path.display());
        errors.push(ctl.files.own(&path, own).err().unwrap_or_else(|| Trouble::new(text)));
    }
    for (door, days) in [("edge", KEEP_EDGE_DAYS), ("ops", KEEP_OPS_DAYS)] {
        errors.extend(delete_logs(ctl, door, now, days).err());
    }
    errors
}

/// PAR-321. The name carries the day, so a file that is still open is never touched.
fn delete_logs(ctl: &Ctl, door: &str, now: Ms, days: u64) -> Result<()> {
    let first = day(now.minus(Duration::from_hours(24 * days)));
    for entry in ctl.files.list(&ctl.layout.logs(door))? {
        let written = entry.name.strip_prefix("access-").and_then(|n| n.strip_suffix(".log"));
        let named = written.is_some_and(|day| day.len() == 10 && day < first.as_str());
        let aged = now.since(entry.meta.modified) > Duration::from_hours(24 * (days + 1));
        if !entry.meta.folder && (named || aged) {
            ctl.files.remove(&entry.path)?;
        }
    }
    Ok(())
}

/// `blancectl agent`: looks for a newer signed release and deploys it. For repositories that are public, where no runner
/// may exist on this machine.
pub fn agent(ctl: &Ctl, watch_seconds: u64) -> Result<()> {
    let state = ctl.state()?;
    let settings = ctl.settings()?;
    let config = ctl.files.text(&ctl.docker_config)?;
    let host = &settings.host;
    let registry =
        crate::release::registry::Registry::new(&*ctl.http, &host.image, config.as_deref(), &host.release_key)?;
    let Some(signed) = registry.newest(state.highest)? else {
        if ctl.say.watched() {
            ctl.line("No newer release.");
        }
        return Ok(());
    };
    let release = signed.release;
    if failed_before(&state, &release.digest) {
        if ctl.say.watched() {
            ctl.line(format!("{} was tried and did not stay live. It is not tried again by itself.", release.short()));
            ctl.line(format!("  To try it again: blancectl deploy {}", release.digest));
        }
        return Ok(());
    }
    if state.live.is_none() {
        return Err(
            Trouble::new("The first deploy is done by a person.").next(format!("blancectl deploy {}", release.digest))
        );
    }
    let order = crate::deploy::machine::Order {
        kind: crate::deploy::machine::Kind::Deploy,
        release,
        infra: false,
        accept_faults: false,
        watch_seconds,
    };
    drive::deploy(ctl, order)
}

fn failed_before(state: &State, digest: &str) -> bool {
    // The second is all that the notes of an older blancectl say.
    state.refused.as_deref() == Some(digest)
        || state.last.as_ref().is_some_and(|last| !last.ok && last.digest == digest)
}

#[cfg(test)]
mod tests;
