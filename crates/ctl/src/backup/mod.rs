//! Copies of the database: every night, before every deploy, and on demand.

pub mod audit;
pub mod continuous;
#[cfg(test)]
mod continuous_tests;
pub mod drill;
pub mod keep;
pub mod key;
pub mod offsite;
pub mod restore;
pub mod seal;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::Ms;
use serde::{Deserialize, Serialize};

use crate::ctl::{Ctl, Settings};
use crate::files::{Entry, Own, size};
use crate::layout::CORE_UID;
use crate::lock::Lock;
use crate::notice;
use crate::state::State;
use crate::time::{day, long, shown, stamp};
use crate::trouble::{Result, Trouble};

/// A copy made less than this ago is good enough for a deploy.
const FRESH: Duration = Duration::from_mins(15);
/// Folders of the server's user.
pub const SERVER_FOLDER: Own = Own::new(CORE_UID, CORE_UID, 0o700);
/// Files that only root can read.
const PRIVATE: Own = Own::new(0, 0, 0o600);

/// What `blance-server doctor --json` finds in a database.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Findings {
    pub ok: bool,
    /// The file is whole and the master key opens it, whatever else is wrong with what is in it.
    pub whole: bool,
    pub problems: Vec<String>,
    /// Time of the newest entry in the ledger.
    pub newest_ledger_at: Option<Ms>,
    /// The end of the audit log.
    pub audit_head: Option<String>,
}

/// Lies beside each copy, readable without a key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slip {
    pub newest_ledger_at: Option<Ms>,
    pub audit_head: Option<String>,
    /// What was wrong in the database when the copy was made.
    pub problems: Vec<String>,
}

/// A copy, and what was wrong with the database it comes from.
struct Made {
    copy: Entry,
    problems: Vec<String>,
}

/// `blancectl backup`
pub fn now(ctl: &Ctl) -> Result<()> {
    let state = ctl.state()?;
    let settings = ctl.settings_or_good()?;
    ctl.line("Making a copy of the database. Customers notice nothing.");
    let result = make(ctl, &state, &settings, true).map_err(|error| error.during("The backup failed"));
    let facts = |copy: &Entry| {
        serde_json::json!({
            "bytes": copy.meta.size, "file": copy.name, "offsite": settings.host.offsite.is_some()
        })
    };
    let made = match result {
        Ok(made) => made,
        Err(error) => {
            ctl.record(&state, "backup", Some(&error.what), &serde_json::json!({}));
            return Err(error);
        }
    };
    ctl.line(format!("Done: {} ({}).", made.copy.path.display(), size(made.copy.meta.size)));
    if settings.host.offsite.is_none() {
        ctl.line("  Warning: it exists only on this machine. Set BACKUP_RCLONE_REMOTE in .env.");
    }
    if !made.problems.is_empty() {
        let fault = fault(&made.problems);
        ctl.record(&state, "backup", Some(&fault.what), &facts(&made.copy));
        return Err(fault);
    }
    ctl.record(&state, "backup", None, &facts(&made.copy));
    if let Err(error) = notice::heartbeat(&*ctl.http, settings.host.backup_heartbeat.as_ref()) {
        ctl.line(format!("  {error}"));
    }
    Ok(())
}

fn fault(problems: &[String]) -> Trouble {
    Trouble::new(format!("The copy is kept, but something is wrong in the database:\n    {}", problems.join("\n    ")))
        .next("Look at it before anything else: blancectl server doctor")
}

/// The copy that every deploy makes first. `accept_faults`: a person knows what is wrong in the database and goes on.
pub fn before_deploy(ctl: &Ctl, state: &State, accept_faults: bool) -> Result<()> {
    if !ctl.files.exists(&ctl.layout.database()) {
        ctl.line("  There is no database yet.");
        return Ok(());
    }
    if let Some(newest) = newest(ctl)? {
        let age = ctl.time.now().since(newest.meta.modified);
        if age < FRESH && slip(ctl, &newest).is_some_and(|slip| slip.problems.is_empty()) {
            ctl.line(format!("  The copy from {} ago is used.", long(age)));
            return Ok(());
        }
    }
    let made = make(ctl, state, &ctl.settings()?, false)?;
    ctl.line(format!("  {} ({})", made.copy.path.display(), size(made.copy.meta.size)));
    if made.problems.is_empty() {
        return Ok(());
    }
    if accept_faults {
        ctl.line(format!("  Warning: {}", fault(&made.problems).what));
        return Ok(());
    }
    Err(fault(&made.problems).next("If this release repairs it: the same command with --accept-faults"))
}

/// Snapshot, check, compress, encrypt, second place, old ones away.
fn make(ctl: &Ctl, state: &State, settings: &Settings, away: bool) -> Result<Made> {
    let _lock = Lock::backup(ctl, "backup")?;
    if state.live.is_none() {
        return Err(Trouble::new("Nothing runs here yet.").next("blancectl deploy <digest>"));
    }
    let release = state.live_release().ok_or_else(|| Trouble::new("It is not known which release is live."))?;
    let database = ctl.files.meta(&ctl.layout.database())?.map_or(0, |m| m.size);
    let free = ctl.files.space(&ctl.layout.root)?.free;
    if free < database.saturating_mul(2) {
        return Err(Trouble::new(format!("A copy needs {} and only {} are free.", size(database * 2), size(free)))
            .next("Remove old files below /opt/blance/backup, or docker image prune --all"));
    }
    let now = ctl.time.now();
    let stamp = stamp(now);
    for day in ctl.files.list(&ctl.layout.backups()).unwrap_or_default().iter().filter(|day| day.meta.folder) {
        for half in ctl.files.list(&day.path)?.iter().filter(|file| file.name.ends_with(".part")) {
            ctl.files.remove(&half.path)?;
        }
    }
    // Whatever an interrupted run left there is a readable copy of the database: it goes first.
    let snapshots = ctl.layout.path("data/snapshot");
    ctl.files.remove(&snapshots)?;
    ctl.files.folder(&snapshots, SERVER_FOLDER)?;
    // The server may still write for a command that was killed a moment ago: this one gets a folder of its own.
    let name = format!("{stamp}-{}", std::process::id());
    let folder = snapshots.join(&name);
    ctl.files.folder(&folder, SERVER_FOLDER)?;
    let result = (|| {
        let target = format!("/data/snapshot/{name}/blance.db");
        let output = ctl.live(state, &["backup-into", &target], Duration::from_mins(15))?;
        if !output.ok() {
            return Err(Trouble::new(format!("The server could not write a copy: {}", output.tail())));
        }
        let mut found = doctor(ctl, &ctl.image(settings, release), &folder)?;
        match audit::compare(ctl, state) {
            Ok(()) if found.problems.is_empty() => audit::note(ctl, found.audit_head.as_deref())?,
            Ok(()) => {}
            Err(error) => found.problems.push(error.to_string()),
        }
        let slip = Slip {
            newest_ledger_at: found.newest_ledger_at,
            audit_head: found.audit_head,
            problems: found.problems.clone(),
        };
        let copy = store(ctl, settings, &folder.join("blance.db"), &stamp, now, &slip)?;
        Ok(Made { copy, problems: found.problems })
    })();
    ctl.files.remove(&snapshots)?;
    let made = result?;
    if away && let Some(place) = settings.host.offsite.as_deref().map(offsite::Place::parse) {
        let day = keep::folder(&stamp);
        for name in parts(&stamp) {
            let path = made.copy.path.with_file_name(name);
            if ctl.files.exists(&path) {
                place
                    .send(ctl, &path, &day)
                    .map_err(|error| error.during("The copy is on this machine, but not in the second place"))?;
            }
        }
        let first = day_before(now, settings.host.offsite_keep_days);
        place.prune(ctl, settings.host.offsite_keep_days, &first)?;
    }
    for old in keep::expired(&ctl.files.list(&ctl.layout.backups())?, &day_before(now, settings.host.keep_days)) {
        ctl.files.remove(&old.path)?;
    }
    Ok(made)
}

/// The files of one copy. The checksums are the last one: where they are, the others are too.
fn parts(stamp: &str) -> [String; 4] {
    [keep::name(stamp), keep::journal_name(stamp), keep::slip_name(stamp), keep::sums_name(stamp)]
}

fn store(ctl: &Ctl, settings: &Settings, database: &Path, stamp: &str, now: Ms, slip: &Slip) -> Result<Entry> {
    ctl.files.folder(&ctl.layout.backups(), Own::PRIVATE_FOLDER)?;
    let folder = ctl.layout.backups().join(day(now));
    ctl.files.folder(&folder, Own::PRIVATE_FOLDER)?;
    let copy = sealed(ctl, settings, database, &folder.join(keep::name(stamp)))?;
    let mut parts = vec![copy.clone()];
    // What was deleted, blocked and switched off, so that a restore can do it again.
    let journal = ctl.layout.journal().join("closed.jsonl");
    if ctl.files.exists(&journal) {
        parts.push(sealed(ctl, settings, &journal, &folder.join(keep::journal_name(stamp)))?);
    }
    let text = serde_json::to_vec(slip).map_err(|error| Trouble::new(error.to_string()))?;
    ctl.files.write(&folder.join(keep::slip_name(stamp)), &text, PRIVATE)?;
    parts.push(folder.join(keep::slip_name(stamp)));
    let mut sums = String::new();
    for part in &parts {
        let name = part.file_name().unwrap_or_default().to_string_lossy();
        sums.push_str(&format!("{}  {name}\n", seal::checksum(part)?));
    }
    ctl.files.write(&folder.join(keep::sums_name(stamp)), sums.as_bytes(), PRIVATE)?;
    let meta = ctl.files.meta(&copy)?.ok_or_else(|| Trouble::new("The copy disappeared."))?;
    Ok(Entry { name: keep::name(stamp), path: copy, meta })
}

fn sealed(ctl: &Ctl, settings: &Settings, from: &Path, to: &Path) -> Result<PathBuf> {
    let part = to.with_extension("part");
    seal::seal(from, &part, &settings.host.backup_key)?;
    ctl.files.own(&part, PRIVATE)?;
    ctl.files.rename(&part, to)?;
    Ok(to.to_path_buf())
}

/// What stands beside a copy.
pub fn slip(ctl: &Ctl, copy: &Entry) -> Option<Slip> {
    read_slip(ctl, &copy.path.with_file_name(keep::slip_name(keep::stamp_of(&copy.name)?)))
}

fn read_slip(ctl: &Ctl, path: &Path) -> Option<Slip> {
    serde_json::from_slice(&ctl.files.read(path).ok()??).ok()
}

/// Compares every file in this folder that belongs to the copy with its checksum.
fn whole(ctl: &Ctl, folder: &Path, stamp: &str) -> Result<()> {
    let sums = ctl.files.text(&folder.join(keep::sums_name(stamp)))?.unwrap_or_default();
    let sums: HashSet<(&str, &str)> = sums.lines().filter_map(|line| line.split_once("  ")).collect();
    for name in parts(stamp).into_iter().filter(|name| *name != keep::sums_name(stamp)) {
        let path = folder.join(&name);
        let listed = sums.iter().any(|(_, listed)| *listed == name);
        let here = ctl.files.exists(&path);
        if here && sums.contains(&(seal::checksum(&path)?.as_str(), name.as_str())) || !here && !listed {
            continue;
        }
        let why = match (here, listed) {
            (false, _) => "is missing",
            (true, false) => "has no checksum",
            (true, true) => "is damaged: its checksum differs",
        };
        return Err(Trouble::new(format!("{} {why}.", path.display())));
    }
    Ok(())
}

fn day_before(now: Ms, days: u64) -> String {
    day(now.minus(Duration::from_hours(24 * days)))
}

/// Lets the server look at a database that nobody uses: is the file whole, does the master key fit, do all sums agree. `Err`
/// only when it is not worth keeping; other findings are in the answer.
pub fn doctor(ctl: &Ctl, image: &str, folder: &Path) -> Result<Findings> {
    doctor_with(ctl, image, folder, &ctl.layout.core_env())
}

/// The same with other settings than those of the running server.
pub fn doctor_with(ctl: &Ctl, image: &str, folder: &Path, core_env: &Path) -> Result<Findings> {
    let output = ctl.aside(image, folder, core_env, &["doctor", "--json"])?;
    let mut findings: Findings = serde_json::from_slice(&output.out).unwrap_or_default();
    if output.ok() && findings.ok {
        return Ok(Findings { whole: true, problems: Vec::new(), ..findings });
    }
    if findings.problems.is_empty() {
        findings.problems.push(output.tail());
    }
    if findings.whole {
        return Ok(findings);
    }
    Err(Trouble::new(format!("The copy is not good:\n    {}", findings.problems.join("\n    "))))
}

/// All copies on this machine, newest first.
pub fn here(ctl: &Ctl) -> Result<Vec<Entry>> {
    let mut found = Vec::new();
    for day in ctl.files.list(&ctl.layout.backups())? {
        if day.meta.folder {
            found.extend(ctl.files.list(&day.path)?.into_iter().filter(|e| keep::stamp_of(&e.name).is_some()));
        }
    }
    found.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(found)
}

pub fn newest(ctl: &Ctl) -> Result<Option<Entry>> {
    Ok(here(ctl)?.into_iter().next())
}

/// `blancectl restore` without a file: what there is.
pub fn list(ctl: &Ctl) -> Result<()> {
    let copies = here(ctl)?;
    ctl.line("On this machine, newest first:");
    if copies.is_empty() {
        ctl.line("  none");
    }
    for copy in copies.iter().take(20) {
        let fault = slip(ctl, copy).is_some_and(|slip| !slip.problems.is_empty());
        let mark = if fault { "  (something was wrong in the database)" } else { "" };
        ctl.line(format!("  {}  {}  {}{mark}", shown(copy.meta.modified), size(copy.meta.size), copy.path.display()));
    }
    let settings = ctl.settings()?;
    if let Some(place) = settings.host.offsite.as_deref().map(offsite::Place::parse) {
        ctl.line("In the second place, newest first:");
        for day in place.days(ctl)?.into_iter().take(10) {
            for far in place.list(ctl, &day)?.into_iter().filter(|f| keep::stamp_of(&f.name).is_some()) {
                ctl.line(format!("  {}  {}", far.name, size(far.size)));
            }
        }
    }
    if settings.host.replica {
        ctl.line("The continuous copy, and any moment of its last 7 days with --at 2026-12-23T14:05:");
        ctl.line(match continuous::newest(ctl, &settings) {
            Ok(Some(at)) => format!("  {}  {}", shown(at), continuous::NAME),
            Ok(None) => "  none".to_owned(),
            Err(error) => format!("  {}", error.what),
        });
    }
    ctl.line("Next: sudo blancectl restore <file or name> --operator <your operator name>");
    Ok(())
}
