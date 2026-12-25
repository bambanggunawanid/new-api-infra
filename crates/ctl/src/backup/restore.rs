//! Putting an older database in the place of the live one.
//!
//! Until the new file has passed every check nothing changes. After that, what was there is kept in a folder beside it,
//! and an interruption at any point ends either with the old database or with the new one, never between them.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::{Ms, Secret};
use serde::{Deserialize, Serialize};

use super::{SERVER_FOLDER, audit, continuous, doctor_with, keep, offsite, seal};
use crate::ctl::{Ctl, Settings};
use crate::deploy::{drive, route};
use crate::files::{Own, size};
use crate::layout::{CORE_UID, Slot};
use crate::lock::Lock;
use crate::settings::names::To;
use crate::state::State;
use crate::time::{shown, stamp};
use crate::trouble::{At as _, Result, Trouble};

/// As the server makes it.
const JOURNAL: Own = Own::new(CORE_UID, CORE_UID, 0o640);
const NAMES: [&str; 3] = ["blance.db", "blance.db-wal", "blance.db-shm"];

/// A change of the database that has begun. Kept in `state.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swap {
    pub phase: Phase,
    /// Where the files of before are.
    pub aside: PathBuf,
    /// The files that were there before. `None` while the servers may still run: a server that stops in order takes two of
    /// them away. Nothing has been moved then.
    pub before: Option<Vec<String>>,
    pub operator: String,
    pub started: Ms,
    /// Somebody had switched maintenance on: it stays on.
    pub maintenance: bool,
    /// Which buckets held a copy of the database of before.
    #[serde(default)]
    pub buckets: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The server stops, files move, and the server's own clean-up runs in the new database.
    Swapping,
    /// All of that is done.
    Starting,
}

/// What a person asked for.
pub struct Wish {
    /// A file, a name in the second place, or [`continuous::NAME`].
    pub file: String,
    /// The state of this moment, as `2026-12-23T14:05`. Only the continuous copy has it.
    pub at: Option<String>,
    pub operator: String,
    /// A file with the private key, for example on a USB stick. `None`: it is typed in.
    pub key_file: Option<PathBuf>,
    pub yes: bool,
    /// Goes on although something is wrong in the copy.
    pub accept_faults: bool,
}

/// `blancectl restore <file>`
pub fn restore(ctl: &Ctl, wish: &Wish) -> Result<()> {
    let _lock = Lock::take(ctl, "restore")?;
    let state = drive::settle(ctl)?;
    let settings = ctl.settings()?;
    let (Some(slot), Some(release)) = (state.live, state.live_release().cloned()) else {
        return Err(Trouble::new("A restore needs a running server.")
            .next("blancectl deploy <digest> first: it starts with an empty database, then restore"));
    };
    let question = "Which operator may sign in afterwards? All others are switched off:";
    let operator = match wish.operator.trim() {
        "" if !wish.yes => ctl.say.ask(question).unwrap_or_default(),
        name => name.to_owned(),
    };
    if operator.is_empty() || operator.starts_with('-') {
        return Err(Trouble::new("No operator was named, and all of them would be switched off. Nothing was changed.")
            .next("Add --operator <your operator name>"));
    }
    let running = wish.file == continuous::NAME;
    if running && !settings.host.replica {
        return Err(Trouble::new("There is no continuous copy: its four lines in .env are empty.")
            .next("blancectl restore shows all copies"));
    }
    let at = wish.at.as_deref().map(|text| continuous::moment(ctl, text)).transpose()?;
    if at.is_some() && !running {
        return Err(Trouble::new("Only the continuous copy knows every moment.")
            .next(format!("blancectl restore {} --at 2026-12-23T14:05", continuous::NAME)));
    }
    let staged = ctl.layout.path("data/restore");
    ctl.files.remove(&staged)?;
    ctl.files.folder(&staged, SERVER_FOLDER)?;
    let image = ctl.image(&settings, &release);
    // On a new machine the first deploy may have been made with a mistyped master key. The database of now belongs to that
    // one, the copy to the key that stands in `.env` meanwhile: no deploy accepts it before the copy is in place.
    let other_keys = crate::settings::has_other_master_keys(&*ctl.files, &ctl.layout, &settings.env)?;
    let core_env = if other_keys {
        let text = crate::settings::split(&settings.env, To::Core);
        let path = staged.join("core.env");
        ctl.files.write(&path, text.as_bytes(), Own::new(0, CORE_UID, 0o440))?;
        path
    } else {
        ctl.layout.core_env()
    };
    let prepared = if running {
        prepare_running(ctl, &settings, wish, at, &staged)
    } else {
        prepare(ctl, &settings, wish, &staged)
    };
    let checked = prepared.and_then(|()| {
        let findings = doctor_with(ctl, &image, &staged, &core_env)?;
        if !findings.problems.is_empty() {
            let found = Trouble::new(format!("This copy has a fault:\n    {}", findings.problems.join("\n    ")));
            if !wish.accept_faults {
                return Err(found.next("Take an older copy, or go on with --accept-faults"));
            }
            ctl.line(format!("  Warning: {}", found.what));
        }
        rehearse(ctl, &image, &staged, &core_env, &operator)?;
        Ok(findings)
    });
    let findings = match checked {
        Ok(findings) => findings,
        Err(error) => {
            ctl.files.remove(&staged)?;
            return Err(error.during("Nothing was changed"));
        }
    };
    ctl.line(if findings.problems.is_empty() {
        "The copy opens, it is whole, all sums agree, and the master key fits."
    } else {
        "The copy opens, and the master key fits."
    });
    if other_keys {
        ctl.line("  .env names another master key than the running server has. It comes into force with the copy.");
    }
    if let Some(at) = findings.newest_ledger_at {
        ctl.line(format!("  Its newest entry in the ledger is from {}. Later payments are not in it.", shown(at)));
    }
    ctl.line("What happens now:");
    ctl.line("  1. Customers see the maintenance page for about a minute. Running answers are cut.");
    ctl.line("  2. The database of now is moved to a folder beside it. Nothing is deleted.");
    ctl.line(format!(
        "  3. Everybody is signed out. Every operator except \"{operator}\" is switched off. Selling and answers stay stopped."
    ));
    if !wish.yes && ctl.say.ask("Type restore to go on:").as_deref() != Some("restore") {
        ctl.files.remove(&staged)?;
        return Err(Trouble::new("Nothing was changed."));
    }
    swap(ctl, state, &settings, slot, &staged, &operator)?;
    // The log of the copy is shorter than the one before, and from now on it is the right one.
    if let Err(error) = audit::begin_again(ctl, findings.audit_head.as_deref()) {
        ctl.line(format!("  {error}"));
    }
    ctl.line("Restored. Next, in this order:");
    ctl.line("  1. Sign in to the operator console and look at Today.");
    ctl.line("  2. blancectl server payments reconcile --since <the day of the copy>");
    ctl.line("  3. Lift the stop for all model requests on the page Stops. Until then nobody is served.");
    ctl.line("  4. blancectl verify");
    Ok(())
}

/// Brings a state of the continuous copy into `staged/blance.db`. It is not sealed, so no key is needed.
fn prepare_running(ctl: &Ctl, settings: &Settings, wish: &Wish, at: Option<Ms>, staged: &Path) -> Result<()> {
    ctl.line(match at {
        Some(at) => format!("Fetching the state of {} from the continuous copy.", shown(at)),
        None => "Fetching the newest state of the continuous copy.".to_owned(),
    });
    let newest = continuous::newest(ctl, settings)?;
    if let (None, Some(newest)) = (at, newest) {
        ctl.line(format!("  Its newest state is from {}.", shown(newest)));
        if ctl.time.now().since(newest) > Duration::from_hours(24) {
            ctl.line("  That is long ago. A nightly copy may be newer: blancectl restore shows both. A key that was deleted since would work again; with --key-file the nightly journals are used.");
        }
    }
    continuous::fetch(ctl, settings, staged, at)?;
    // The newest state knows itself what was closed. An older one learns it from the journal of this machine, and a new
    // machine has only the sealed ones.
    let (Some(at), Some(path)) = (at.or(newest), &wish.key_file) else {
        if at.is_some() && !ctl.files.exists(&journal(ctl)) {
            ctl.line("  There is no journal: a key that was deleted after this moment would work again. With --key-file the nightly journals are used.");
        }
        return ctl.files.write(&staged.join("closed.jsonl"), b"", JOURNAL);
    };
    let place = settings.host.offsite.as_deref().map(offsite::Place::parse);
    let key = key_in(ctl, path)?;
    bring_journals(ctl, place.as_ref(), &ctl.layout.backups(), &stamp(at), &key, staged)
}

fn key_in(ctl: &Ctl, path: &Path) -> Result<Secret<String>> {
    let text = ctl.files.text(path)?;
    text.map(Secret::new).ok_or_else(|| Trouble::new(format!("{} does not exist.", path.display())))
}

/// Brings the copy into `staged/blance.db`, readable for the server only.
fn prepare(ctl: &Ctl, settings: &Settings, wish: &Wish, staged: &Path) -> Result<()> {
    let given = PathBuf::from(&wish.file);
    let place = settings.host.offsite.as_deref().map(offsite::Place::parse);
    let stamp = given.file_name().and_then(|name| keep::stamp_of(name.to_str()?)).map(str::to_owned);
    let (file, fetched) = if ctl.files.exists(&given) {
        (given, false)
    } else if let (Some(place), Some(stamp)) = (&place, keep::stamp_of(&wish.file)) {
        ctl.line("Fetching the copy from the second place.");
        let file = staged.join(&wish.file);
        place.fetch(ctl, &wish.file, &file)?;
        // An older copy has no checksums there. The seal shows damage as well, only later.
        let _ = place.fetch(ctl, &keep::sums_name(stamp), &staged.join(keep::sums_name(stamp)));
        (file, true)
    } else {
        return Err(Trouble::new(format!("{} does not exist.", wish.file)).next("blancectl restore shows all copies"));
    };
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if let Some(sums) = ctl.files.text(&file.with_file_name(format!("{name}.sha256")))?
        && sums.lines().find_map(|line| line.strip_suffix(&format!("  {name}"))) != Some(&seal::checksum(&file)?)
    {
        return Err(Trouble::new(format!("{} is damaged: its checksum differs.", file.display()))
            .next("Take another copy; blancectl restore shows them"));
    }
    let key = match &wish.key_file {
        Some(path) => key_in(ctl, path)?,
        None => ctl
            .say
            .ask("Type the private backup key from the paper (AGE-SECRET-KEY-1…). It is not stored:")
            .map(Secret::new)
            .ok_or_else(|| Trouble::new("No key was given.").next("--key-file <file>, or run this in a terminal"))?,
    };
    let database = staged.join("blance.db");
    seal::unseal(&file, &database, &key)?;
    bring_journals(ctl, place.as_ref(), &file, stamp.as_deref().unwrap_or_default(), &key, staged)?;
    if fetched {
        ctl.files.remove(&file)?;
    }
    ctl.files.own(&database, Own::new(CORE_UID, CORE_UID, 0o600))
}

/// Opens every sealed journal from this copy on into `staged/closed.jsonl`. The journal says what was deleted, blocked and
/// switched off since the copy was made. A new machine may have one of its own already, and its newest sealed one can be
/// that of the new machine: so all of them count.
fn bring_journals(
    ctl: &Ctl,
    place: Option<&offsite::Place>,
    copy: &Path,
    from: &str,
    key: &Secret<String>,
    staged: &Path,
) -> Result<()> {
    let is_ours = |name: &str| keep::journal_stamp_of(name).is_some_and(|stamp| stamp >= from);
    let mut here = ctl.files.list(copy.parent().unwrap_or(copy))?;
    for day in ctl.files.list(&ctl.layout.backups())?.iter().filter(|e| e.meta.folder) {
        here.extend(ctl.files.list(&day.path)?);
    }
    let mut found: BTreeMap<String, Option<PathBuf>> =
        here.into_iter().filter(|e| is_ours(&e.name)).map(|e| (e.name, Some(e.path))).collect();
    if let Some(place) = place {
        let first = from.get(..8).map_or_else(String::new, |_| keep::folder(from));
        for day in place.days(ctl)?.iter().filter(|day| **day >= first) {
            for far in place.list(ctl, day)?.into_iter().filter(|f| is_ours(&f.name)) {
                found.entry(far.name).or_insert(None);
            }
        }
    }
    let mut lines = String::new();
    let part = staged.join("journal");
    for (name, path) in &found {
        let opened = match path {
            Some(path) => seal::unseal(path, &part, key),
            None => {
                let sealed = staged.join(name);
                let place = place.ok_or_else(|| Trouble::new("There is no second place."))?;
                let opened = place.fetch(ctl, name, &sealed).and_then(|()| seal::unseal(&sealed, &part, key));
                ctl.files.remove(&sealed)?;
                opened
            }
        };
        match opened {
            Ok(()) => lines = join(&lines, &ctl.files.text(&part)?.unwrap_or_default()),
            Err(error) => {
                ctl.line(format!("  ATTENTION: {name} cannot be opened: {}", error.what));
                ctl.line(
                    "  What was closed in that time may be open again. Look through the keys before you lift the stop.",
                );
            }
        }
        ctl.files.remove(&part)?;
    }
    if found.is_empty() && !ctl.files.exists(&journal(ctl)) {
        ctl.line(
            "  There is no journal: a key that was deleted after this copy would work again. Look through the keys.",
        );
    }
    ctl.files.write(&staged.join("closed.jsonl"), lines.as_bytes(), JOURNAL)
}

fn journal(ctl: &Ctl) -> PathBuf {
    ctl.layout.journal().join("closed.jsonl")
}

/// The lines of both journals, each one once, in the order of their time.
fn join(one: &str, other: &str) -> String {
    let at = |line: &str| {
        let json: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
        json.get("at").and_then(|at| at.as_str()).unwrap_or_default().to_owned()
    };
    let mut seen = HashSet::new();
    let mut lines: Vec<&str> =
        one.lines().chain(other.lines()).filter(|line| !line.trim().is_empty() && seen.insert(*line)).collect();
    lines.sort_by_cached_key(|line| at(line));
    lines.into_iter().map(|line| format!("{line}\n")).collect()
}

/// The clean-up of the server on a copy of the copy, while customers are still served: a wrong name, or a database that this
/// server cannot bring up to date, shows here and costs nobody anything.
fn rehearse(ctl: &Ctl, image: &str, staged: &Path, core_env: &Path, operator: &str) -> Result<()> {
    let (database, folder) = (staged.join("blance.db"), staged.join("rehearsal"));
    let needed = ctl.files.meta(&database)?.map_or(0, |m| m.size);
    let free = ctl.files.space(staged)?.free;
    if free < needed.saturating_mul(2) {
        return Err(Trouble::new(format!("A restore needs {} and only {} are free.", size(needed * 2), size(free)))
            .next("docker image prune --all, or remove old files below /opt/blance/backup"));
    }
    ctl.files.folder(&folder, SERVER_FOLDER)?;
    ctl.files.folder(&folder.join("journal"), SERVER_FOLDER)?;
    let (target, lines) = (folder.join("blance.db"), folder.join("journal/closed.jsonl"));
    std::fs::copy(&database, &target).at(&target)?;
    ctl.files.own(&target, Own::new(CORE_UID, CORE_UID, 0o600))?;
    std::fs::copy(staged.join("closed.jsonl"), &lines).at(&lines)?;
    ctl.files.own(&lines, JOURNAL)?;
    let args = ["after-restore", operator];
    let output = ctl.aside_with(image, &folder, &folder.join("journal"), core_env, &args)?;
    ctl.files.remove(&folder)?;
    if output.ok() { Ok(()) } else { Err(Trouble::new(output.tail())) }
}

fn swap(ctl: &Ctl, mut state: State, settings: &Settings, slot: Slot, staged: &Path, operator: &str) -> Result<()> {
    let now = ctl.time.now();
    let data = ctl.layout.data();
    continuous::adopt(ctl, settings)?;
    let mut swap = Swap {
        phase: Phase::Swapping,
        aside: data.join(format!("before-{}", stamp(now))),
        before: None,
        operator: operator.to_owned(),
        started: now,
        maintenance: ctl.files.exists(&ctl.layout.maintenance("edge")),
        buckets: ctl.files.text(&continuous::note(ctl))?,
    };
    state.restore = Some(swap.clone());
    ctl.save(&state)?;
    let result = exchange(ctl, &mut state, settings, &mut swap, staged);
    if let Err(error) = result {
        ctl.line(format!("{error}"));
        ctl.line("Putting the database of before back.");
        undo(ctl, state, slot, &swap)?;
        return Err(error.during("The restore did not succeed, and the database of before is back"));
    }
    state.restore = Some(Swap { phase: Phase::Starting, ..swap.clone() });
    ctl.save(&state)?;
    ctl.files.remove(staged)?;
    if let Err(error) = begin(ctl, &state, slot, &swap) {
        ctl.line("The server does not start with the restored database. Putting the one of before back.");
        undo(ctl, state, slot, &swap)?;
        return Err(error.during("The restore did not succeed, and the database of before is back"));
    }
    finish(ctl, state)?;
    ctl.line(format!(
        "The database of before is in {}. Delete that folder when you do not need it any more.",
        swap.aside.display()
    ));
    Ok(())
}

fn exchange(ctl: &Ctl, state: &mut State, settings: &Settings, swap: &mut Swap, staged: &Path) -> Result<()> {
    let files = &*ctl.files;
    maintenance(ctl, true)?;
    for service in ["bot", "litestream", "core-blue", "core-green"] {
        if let Some(container) = ctl.docker.container(service)?.filter(crate::docker::Container::running) {
            ctl.docker.stop(&container.name, Duration::from_secs(30))?;
        }
    }
    let data = ctl.layout.data();
    let before: Vec<String> = NAMES.iter().filter(|n| files.exists(&data.join(n))).map(|n| (*n).to_owned()).collect();
    swap.before = Some(before.clone());
    state.restore = Some(swap.clone());
    ctl.save(state)?;
    files.folder(&swap.aside, SERVER_FOLDER)?;
    for name in &before {
        files.rename(&data.join(name), &swap.aside.join(name))?;
    }
    // The servers have written their last line. Nothing is ever taken out, so the way back needs no step for this.
    let text = |path: PathBuf| files.text(&path).map(Option::unwrap_or_default);
    let (ours, sealed) = (text(journal(ctl))?, text(staged.join("closed.jsonl"))?);
    let all = join(&ours, &sealed);
    let known: HashSet<&str> = ours.lines().collect();
    let new = all.lines().filter(|line| !known.contains(line)).count();
    if new > 0 {
        files.write(&journal(ctl), all.as_bytes(), JOURNAL)?;
        ctl.line(format!("  {new} lines about closed keys and accounts came from the sealed journals."));
    }
    // The servers are down: from here on the settings of `.env` count, when it has other master keys. `undo` gives the old
    // ones back.
    if crate::settings::has_other_master_keys(files, &ctl.layout, &settings.env)? {
        crate::settings::write(files, &ctl.layout, &settings.env)?;
    }
    // Litestream's memory belongs to the old file.
    continuous::forget(ctl)?;
    files.rename(&staged.join("blance.db"), &data.join("blance.db"))?;
    let release = state.live_release().ok_or_else(|| Trouble::new("It is not known which release is live."))?;
    let image = ctl.image(settings, release);
    let output = ctl.aside(&image, &data, &ctl.layout.core_env(), &["after-restore", &swap.operator])?;
    if output.ok() {
        for line in output.text().lines().filter(|line| !line.starts_with("Next:")) {
            ctl.line(format!("  {line}"));
        }
        Ok(())
    } else {
        Err(Trouble::new(format!("The clean-up after the restore failed:\n    {}", output.tail())))
    }
}

/// Every step can be repeated: a file that is not in `aside` any more is already back, or never moved.
fn undo(ctl: &Ctl, mut state: State, slot: Slot, swap: &Swap) -> Result<()> {
    let files = &*ctl.files;
    // An interruption from here on ends in this function again, also when the server had been started with the new one.
    state.restore = Some(Swap { phase: Phase::Swapping, ..swap.clone() });
    ctl.save(&state)?;
    // Litestream may have begun with the new file already. And when nothing has moved yet: whoever was killed may have told
    // them to stop, and Docker does that a moment later, when they seem to run again.
    for service in ["litestream", slot.service()] {
        if let Some(container) = ctl.docker.container(service)?.filter(crate::docker::Container::running) {
            // It may have been switched off already, when only the last step failed.
            maintenance(ctl, true)?;
            ctl.docker.stop(&container.name, Duration::from_secs(30))?;
        }
    }
    if files.exists(&swap.aside.join("blance.db")) {
        continuous::forget(ctl)?;
    }
    match &swap.buckets {
        Some(text) => files.write(&continuous::note(ctl), text.as_bytes(), Own::PLAIN)?,
        None => files.remove(&continuous::note(ctl))?,
    }
    let data = ctl.layout.data();
    for name in swap.before.iter().flat_map(|_| NAMES) {
        let old = swap.aside.join(name);
        if files.exists(&old) {
            files.remove(&data.join(name))?;
            files.rename(&old, &data.join(name))?;
        } else if !swap.before.iter().flatten().any(|n| n == name) {
            files.remove(&data.join(name))?;
        }
    }
    files.remove(&ctl.layout.path("data/restore"))?;
    crate::settings::give_back(files, &ctl.layout)?;
    begin(ctl, &state, slot, swap)?;
    finish(ctl, state)?;
    files.remove(&swap.aside)
}

/// Starts everything again and opens the doors.
fn begin(ctl: &Ctl, state: &State, slot: Slot, swap: &Swap) -> Result<()> {
    let settings = ctl.settings_or_good()?;
    if state.restore.as_ref().is_some_and(|swap| swap.phase == Phase::Starting) {
        // A person chose this database, so its copy may take the place of what a lost machine left in the bucket.
        continuous::claim(ctl, &settings)?;
    }
    let release = state.slot(slot).ok_or_else(|| Trouble::new("It is not known which release is live."))?;
    let compose = ctl.compose(&settings, state, release, &settings.host.pins);
    let mut args =
        vec!["up", "--detach", "--no-deps", "--pull", "never", "--no-recreate", "--wait", "--wait-timeout", "120"];
    args.push(slot.service());
    ctl.docker.compose(&compose, &args, Duration::from_mins(4))?;
    // The database names the server that had the jobs when it was copied. Without this nobody does them for a while.
    match ctl.server(slot, &["take-active"], Duration::from_secs(30)) {
        Ok(output) if output.ok() => {}
        Ok(output) => ctl.line(format!("  The background jobs begin a little later: {}", output.tail())),
        Err(error) => ctl.line(format!("  The background jobs begin a little later: {}", error.what)),
    }
    route::others_up(ctl, &settings, state, slot, &settings.host.pins, false)?;
    if settings.host.bot {
        let args = ["up", "--detach", "--no-deps", "--pull", "never", "--no-recreate", "bot"];
        if let Err(error) = ctl.docker.compose(&compose, &args, Duration::from_mins(2)) {
            ctl.line(format!("  The Telegram bot did not start: {error}"));
        }
    }
    if !swap.maintenance {
        maintenance(ctl, false)?;
    }
    Ok(())
}

/// The restore is over. The settings of before are deleted first: found by a later deploy, they would be taken for its own.
fn finish(ctl: &Ctl, mut state: State) -> Result<()> {
    crate::settings::accept(&*ctl.files, &ctl.layout)?;
    state.restore = None;
    ctl.save(&state)
}

/// Ends a restore that was interrupted: back to the old database, or on with the new one when it was complete.
pub fn settle(ctl: &Ctl, state: State) -> Result<State> {
    let (Some(swap), Some(slot)) = (state.restore.clone(), state.live) else {
        // What one that was killed before its first change had opened to look at.
        ctl.files.remove(&ctl.layout.path("data/restore"))?;
        return Ok(state);
    };
    match swap.phase {
        Phase::Swapping => {
            ctl.line("A restore was interrupted. Putting the database of before back.");
            undo(ctl, state, slot, &swap)?;
        }
        Phase::Starting => {
            ctl.line("A restore was interrupted after the new database was in place. Starting the server with it.");
            ctl.files.remove(&ctl.layout.path("data/restore"))?;
            begin(ctl, &state, slot, &swap)?;
            finish(ctl, state)?;
        }
    }
    ctl.state()
}

/// Makes nginx answer for maintenance, or stops that. In force with the next request; nothing is restarted.
pub fn maintenance(ctl: &Ctl, on: bool) -> Result<()> {
    for door in ["edge", "ops"] {
        let path = ctl.layout.maintenance(door);
        if on {
            if let Some(folder) = path.parent() {
                ctl.files.folder(folder, Own::FOLDER)?;
            }
            ctl.files.write(&path, b"on\n", Own::PLAIN)?;
        } else {
            ctl.files.remove(&path)?;
        }
    }
    Ok(())
}
