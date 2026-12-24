//! The proof that a copy can be used: once a week, without touching the live database.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::Secret;

use super::{Findings, SERVER_FOLDER, audit, doctor, keep, newest, offsite, seal, slip, whole};
use crate::ctl::{Ctl, Settings};
use crate::docker::Once;
use crate::files::{Entry, Own};
use crate::layout::CORE_UID;
use crate::lock::Lock;
use crate::notice;
use crate::state::State;
use crate::time::{long, shown};
use crate::trouble::{Result, Trouble};

/// How far the continuous copy may be behind.
const BEHIND: Duration = Duration::from_mins(10);

/// `blancectl drill`. With `key_file` the newest nightly copy is opened too.
pub fn drill(ctl: &Ctl, key_file: Option<&Path>) -> Result<()> {
    // It changes nothing that a deploy needs, so it holds none up.
    let _lock = Lock::backup(ctl, "drill")?;
    let state = ctl.state()?;
    let settings = ctl.settings()?;
    ctl.line("Restoring into a scratch folder. The live database is not touched.");
    let scratch = ctl.layout.path("drill");
    ctl.files.remove(&scratch)?;
    ctl.files.folder(&scratch, SERVER_FOLDER)?;
    let result = parts(ctl, &state, &settings, &scratch, key_file);
    // It holds a readable copy of the database.
    ctl.files.remove(&scratch)?;
    match result {
        Ok(opened) => {
            ctl.record(&state, "drill", None, &serde_json::json!({ "opened": opened }));
            if let Err(error) = notice::heartbeat(&*ctl.http, settings.host.drill_heartbeat.as_ref()) {
                ctl.line(format!("  {error}"));
            }
            ctl.line(if opened {
                "The drill passed."
            } else {
                "The files are whole, but no copy was opened: the private key is not on this machine, and the continuous copy is off.\n  \
                 Next: once a month sudo blancectl drill --key-file <file with the private key>"
            });
            Ok(())
        }
        Err(error) => {
            ctl.record(&state, "drill", Some(&error.what), &serde_json::json!({}));
            Err(error.during("The drill failed"))
        }
    }
}

/// `Ok(true)` when a copy was really opened and checked.
fn parts(ctl: &Ctl, state: &State, settings: &Settings, scratch: &Path, key_file: Option<&Path>) -> Result<bool> {
    let release = state.live_release().ok_or_else(|| Trouble::new("Nothing runs here yet."))?;
    let image = ctl.image(settings, release);
    let mut opened = false;
    if settings.host.replica {
        let folder = fresh(ctl, scratch, "replica")?;
        replica(ctl, settings, &folder)?;
        let findings = checked(ctl, &image, &folder)?;
        ctl.line(format!("  The continuous copy opens and all sums agree{}.", age(&findings)));
        behind(ctl, state, &findings)?;
        ctl.files.remove(&folder)?;
        opened = true;
    }
    let copy = newest(ctl)?.ok_or_else(|| Trouble::new("There is no nightly copy.").next("blancectl backup"))?;
    let folder = copy.path.parent().unwrap_or(&copy.path);
    let stamp = keep::stamp_of(&copy.name).unwrap_or_default();
    whole(ctl, folder, stamp).map_err(|error| error.next("blancectl backup"))?;
    if !seal::looks_sealed(&copy.path)? {
        return Err(Trouble::new(format!("{} is not an encrypted copy.", copy.path.display())).next("blancectl backup"));
    }
    ctl.line(format!("  The nightly copy from {} is whole.", shown(copy.meta.modified)));
    audit::compare(ctl, state)?;
    if let Some(place) = settings.host.offsite.as_deref().map(offsite::Place::parse) {
        far(ctl, state, &place, &fresh(ctl, scratch, "far")?)?;
    }
    if let Some(path) = key_file {
        let key = ctl.files.text(path)?.ok_or_else(|| Trouble::new(format!("{} does not exist.", path.display())))?;
        open(ctl, &image, &copy, folder, stamp, &Secret::new(key), &fresh(ctl, scratch, "nightly")?)?;
        opened = true;
    }
    Ok(opened)
}

/// Opens the nightly copy and the journal beside it.
fn open(
    ctl: &Ctl,
    image: &str,
    copy: &Entry,
    folder: &Path,
    stamp: &str,
    key: &Secret<String>,
    scratch: &Path,
) -> Result<()> {
    let database = scratch.join("blance.db");
    seal::unseal(&copy.path, &database, key)?;
    ctl.files.own(&database, Own::new(CORE_UID, CORE_UID, 0o600))?;
    let findings = checked(ctl, image, scratch)?;
    if let Some(slip) = slip(ctl, copy)
        && slip.audit_head != findings.audit_head
    {
        return Err(Trouble::new("The audit log in the nightly copy is not the one that was noted beside it.")
            .next("Somebody changed the copy: runbook, data got out"));
    }
    ctl.line(format!("  The nightly copy opens with your key and all sums agree{}.", age(&findings)));
    let journal = folder.join(keep::journal_name(stamp));
    if ctl.files.exists(&journal) {
        let plain = scratch.join("closed.jsonl");
        seal::unseal(&journal, &plain, key)?;
        let text = ctl.files.text(&plain)?.unwrap_or_default();
        let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
        let good = lines.iter().filter(|l| serde_json::from_str::<serde_json::Value>(l).is_ok_and(|j| j.is_object()));
        let bad = lines.len() - good.count();
        // A machine that lost its power leaves half a line. A file full of them is something else.
        if bad * 2 > lines.len() {
            return Err(Trouble::new(format!("{bad} of {} lines of the journal cannot be read.", lines.len())));
        }
        let halves = if bad > 0 { format!(", {bad} of them broken off") } else { String::new() };
        ctl.line(format!("  The journal of what was closed opens too: {} lines{halves}.", lines.len()));
    }
    Ok(())
}

fn checked(ctl: &Ctl, image: &str, folder: &Path) -> Result<Findings> {
    let findings = doctor(ctl, image, folder)?;
    if findings.problems.is_empty() {
        return Ok(findings);
    }
    Err(Trouble::new(format!("Something is wrong in the copy:\n    {}", findings.problems.join("\n    "))))
}

/// Brings the newest copy from the second place and compares it with its checksums: only what arrives here can help on the
/// day when this machine is gone.
fn far(ctl: &Ctl, state: &State, place: &offsite::Place, scratch: &Path) -> Result<()> {
    let empty = || Trouble::new("The second place is empty.").next("blancectl backup");
    let stamp = place.newest(ctl)?.ok_or_else(empty)?;
    let there = place.list(ctl, &keep::folder(&stamp))?;
    for name in super::parts(&stamp).into_iter().filter(|name| there.iter().any(|far| far.name == *name)) {
        place.fetch(ctl, &name, &scratch.join(&name))?;
    }
    whole(ctl, scratch, &stamp).map_err(|error| error.during("In the second place").next("blancectl backup"))?;
    ctl.line("  The newest copy in the second place arrives here whole.");
    audit::compare_far(ctl, state, place, scratch)?;
    ctl.files.remove(scratch)
}

fn fresh(ctl: &Ctl, scratch: &Path, name: &str) -> Result<PathBuf> {
    let folder = scratch.join(name);
    ctl.files.folder(&folder, SERVER_FOLDER)?;
    Ok(folder)
}

fn age(findings: &Findings) -> String {
    findings.newest_ledger_at.map(|at| format!(", up to {}", shown(at))).unwrap_or_default()
}

/// Fetches the newest state from the bucket, with the Litestream that also writes it.
fn replica(ctl: &Ctl, settings: &Settings, folder: &Path) -> Result<()> {
    let mut read = settings.env.reader();
    let env: BTreeMap<String, String> =
        ["LITESTREAM_ACCESS_KEY_ID", "LITESTREAM_SECRET_ACCESS_KEY", "R2_ENDPOINT", "R2_BUCKET"]
            .into_iter()
            .filter_map(|name| Some((name.to_owned(), read.maybe::<Secret<String>>(name)?.expose().clone())))
            .collect();
    let config = "/etc/blance/litestream.yml";
    let output = ctl.docker.once(&Once {
        image: format!("litestream/litestream:{}", settings.host.pins.litestream),
        user: format!("{CORE_UID}:{CORE_UID}"),
        network: Some(ctl.layout.network("backup_egress")),
        mounts: vec![
            (folder.to_path_buf(), "/out".to_owned(), false),
            (ctl.layout.compose().join("litestream.yml"), config.to_owned(), true),
        ],
        env,
        args: ["restore", "-config", config, "-o", "/out/blance.db", "/data/blance.db"].map(str::to_owned).to_vec(),
        limit: Duration::from_mins(15),
        ..Once::default()
    })?;
    if output.ok() {
        Ok(())
    } else {
        Err(Trouble::new(format!("Litestream could not restore from the bucket: {}", output.tail()))
            .next("blancectl logs litestream"))
    }
}

/// Compares the newest entry of the ledger with the live server.
fn behind(ctl: &Ctl, state: &State, findings: &Findings) -> Result<()> {
    let live = crate::verify::facts(ctl, state).ok().and_then(|facts| facts.newest_ledger_at);
    let (Some(live), Some(copy)) = (live, findings.newest_ledger_at) else { return Ok(()) };
    let behind = live.since(copy);
    if behind > BEHIND {
        return Err(
            Trouble::new(format!("The continuous copy is {} behind.", long(behind))).next("blancectl logs litestream")
        );
    }
    Ok(())
}
