//! The copy that runs all the time: Litestream brings every change of the database to a bucket.
//!
//! Litestream makes whatever database it finds here the newest state of the bucket. On a new machine that is an empty one,
//! and the copy of the lost machine would lie under it. So it starts only when the bucket is empty, or when a note on this
//! machine says that the copy in it belongs to the database of this machine.
//!
//! It also remembers which pieces are in the bucket already and sends only what is new. With another bucket that would give
//! a copy with holes, so its memory goes when the bucket changes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::{Ms, Secret};

use crate::ctl::{Ctl, Settings};
use crate::docker::{Container, Once};
use crate::files::Own;
use crate::layout::CORE_UID;
use crate::time::shown;
use crate::trouble::{Result, Trouble};

/// What a person types in the place of a file.
pub const NAME: &str = "continuous";
const CONFIG: &str = "/etc/blance/litestream.yml";
const DATABASE: &str = "/data/blance.db";

/// The buckets that hold a copy of this machine's database, one on each line.
pub fn note(ctl: &Ctl) -> PathBuf {
    ctl.layout.path("litestream/buckets")
}

/// What Litestream remembers about the database file.
fn memory(ctl: &Ctl) -> PathBuf {
    ctl.layout.path("litestream/blance.db")
}

/// Names the bucket that this memory is about.
fn target(ctl: &Ctl) -> PathBuf {
    ctl.layout.path("litestream/bucket")
}

/// Litestream begins a whole new copy without its memory. It must not run meanwhile.
pub fn forget(ctl: &Ctl) -> Result<()> {
    ctl.files.remove(&memory(ctl))
}

fn bucket(settings: &Settings) -> String {
    let mut read = settings.env.reader();
    let mut value = |name| read.maybe::<String>(name).unwrap_or_default();
    format!("{}/{}", value("R2_ENDPOINT").trim_end_matches('/'), value("R2_BUCKET"))
}

fn is_ours(ctl: &Ctl, settings: &Settings) -> Result<bool> {
    let bucket = bucket(settings);
    Ok(ctl.files.text(&note(ctl))?.unwrap_or_default().lines().any(|line| line == bucket))
}

fn is_elsewhere(ctl: &Ctl, settings: &Settings) -> Result<bool> {
    Ok(ctl.files.text(&target(ctl))?.is_some_and(|known| known != bucket(settings)))
}

/// From now on the copy in the bucket of `.env` is the one of this machine's database. Asked just before Litestream starts.
pub fn claim(ctl: &Ctl, settings: &Settings) -> Result<()> {
    if !settings.host.replica {
        return Ok(());
    }
    if is_elsewhere(ctl, settings)? {
        // The container goes too: Compose would leave it as it is, with the bucket of before.
        take_away(ctl)?;
        forget(ctl)?;
    }
    ctl.files.write(&target(ctl), bucket(settings).as_bytes(), Own::PLAIN)?;
    if is_ours(ctl, settings)? {
        return Ok(());
    }
    let text = format!("{}{}\n", ctl.files.text(&note(ctl))?.unwrap_or_default(), bucket(settings));
    ctl.files.write(&note(ctl), text.as_bytes(), Own::PLAIN)
}

/// An older version of this program wrote no note. Where Litestream has run, the copy is ours.
pub fn adopt(ctl: &Ctl, settings: &Settings) -> Result<()> {
    if !ctl.files.exists(&note(ctl)) && ctl.files.exists(&memory(ctl)) { claim(ctl, settings) } else { Ok(()) }
}

/// Why Litestream does not start, with the ways on. `None`: nothing speaks against it.
pub fn waits(ctl: &Ctl, settings: &Settings) -> Result<Option<Trouble>> {
    if !settings.host.replica {
        return Ok(None);
    }
    adopt(ctl, settings)?;
    if is_ours(ctl, settings)? {
        return Ok(None);
    }
    Ok(match newest(ctl, settings) {
        Ok(None) => None,
        Ok(Some(at)) => Some(
            Trouble::new(format!(
                "The continuous copy waits, and this database is not in it: the bucket holds the copy of another database, up to {}, and that one is not overwritten.",
                shown(at)
            ))
            .next(format!(
                "Bring it back: blancectl restore {NAME} --operator <your operator name>. Or begin a new copy in its place: blancectl restart litestream --new-copy"
            )),
        ),
        Err(error) => Some(
            Trouble::new(format!("The continuous copy waits: it is not known whose copy the bucket holds. {}", error.what))
                .next("blancectl env check, then blancectl up"),
        ),
    })
}

/// The bucket in `.env` is another one than the one to which the copy goes.
pub fn elsewhere(ctl: &Ctl, settings: &Settings) -> Result<Option<Trouble>> {
    Ok((settings.host.replica && is_elsewhere(ctl, settings)?).then(|| {
        Trouble::new("The continuous copy still goes to the bucket of before, and not to the one in .env.")
            .next("blancectl up")
    }))
}

fn take_away(ctl: &Ctl) -> Result<()> {
    if let Some(container) = ctl.docker.container("litestream")? {
        ctl.docker.stop(&container.name, Duration::from_secs(30))?;
        ctl.docker.remove(&container.name)?;
    }
    Ok(())
}

/// Asked before each start of Litestream. One that runs for the bucket of before is taken away when it may not go on.
pub fn may_run(ctl: &Ctl, settings: &Settings) -> Result<bool> {
    if !settings.host.replica {
        return Ok(false);
    }
    if waits(ctl, settings)?.is_none() {
        // Written first: after an interruption the bucket is not empty any more, and nobody could tell whose copy it is.
        claim(ctl, settings)?;
        return Ok(true);
    }
    take_away(ctl)?;
    Ok(false)
}

/// The last words of a command that starts things. What it started runs, whatever this finds.
pub fn remind(ctl: &Ctl) {
    let look = |settings: &Settings| {
        let runs = ctl.docker.container("litestream")?.is_some_and(|container| container.running());
        Ok(waits(ctl, settings)?.or(elsewhere(ctl, settings)?).or_else(|| {
            (settings.host.replica && !runs)
                .then(|| Trouble::new("The continuous copy does not run.").next("blancectl up"))
        }))
    };
    if let Some(why) = ctl.settings().and_then(|settings| look(&settings)).unwrap_or_else(Some) {
        ctl.line(format!("ATTENTION: {why}"));
    }
}

/// Asked before a server starts. Where the database is gone it makes an empty one, and that is another one than the one in
/// the bucket.
pub fn before_server(ctl: &Ctl) -> Result<()> {
    if ctl.files.exists(&ctl.layout.database()) || !(ctl.files.exists(&note(ctl)) || ctl.files.exists(&memory(ctl))) {
        return Ok(());
    }
    if let Some(container) = ctl.docker.container("litestream")?.filter(Container::running) {
        ctl.docker.stop(&container.name, Duration::from_secs(30))?;
    }
    forget(ctl)?;
    ctl.files.remove(&target(ctl))?;
    ctl.files.remove(&note(ctl))
}

/// Why a container for one task did not do it.
fn failed(what: &str, output: &crate::process::Output) -> Trouble {
    let said = output.tail();
    if said.contains("network") && said.contains("not found") {
        return Trouble::new("Everything is stopped, so the bucket cannot be asked.")
            .next("blancectl up, then the same again");
    }
    Trouble::new(format!("{what}: {said}")).next("blancectl logs litestream")
}

/// The time of the newest state in the bucket. `None`: the bucket is empty.
pub fn newest(ctl: &Ctl, settings: &Settings) -> Result<Option<Ms>> {
    let args = ["ltx", "-config", CONFIG, "-level", "all", DATABASE].map(str::to_owned).to_vec();
    let output = litestream(ctl, settings, None, args, Duration::from_mins(2))?;
    if !output.ok() {
        return Err(failed("The bucket of the continuous copy cannot be read", &output));
    }
    newest_in(&output.text())
}

/// Reads the table `level min_txid max_txid size created`. Litestream joins pieces later, and a joined one bears the time
/// of the joining: the first piece that reaches the highest number has the time of the state.
fn newest_in(table: &str) -> Result<Option<Ms>> {
    let mut found: Option<(&str, Ms)> = None;
    for line in table.lines().skip(1).filter(|line| !line.trim().is_empty()) {
        let columns: Vec<&str> = line.split_whitespace().collect();
        let piece = match columns.as_slice() {
            [_, _, last, _, created] => Ms::parse(created).map(|at| (*last, at)),
            _ => None,
        };
        let (last, at) =
            piece.ok_or_else(|| Trouble::new(format!("Litestream's list of the bucket has a line \"{line}\".")))?;
        found = match found {
            Some((high, first)) if high > last || (high == last && first <= at) => Some((high, first)),
            _ => Some((last, at)),
        };
    }
    Ok(found.map(|(_, at)| at))
}

/// Brings the state of a moment, or the newest one, into `folder/blance.db`.
pub fn fetch(ctl: &Ctl, settings: &Settings, folder: &Path, at: Option<Ms>) -> Result<()> {
    let mut args = ["restore", "-config", CONFIG, "-o", "/out/blance.db"].map(str::to_owned).to_vec();
    if let Some(at) = at {
        args.extend(["-timestamp".to_owned(), at.rfc3339()]);
    }
    args.push(DATABASE.to_owned());
    let output = litestream(ctl, settings, Some(folder), args, Duration::from_mins(15))?;
    match at {
        _ if output.ok() => Ok(()),
        Some(at) if output.tail().contains("no matching backup files") => {
            Err(Trouble::new(format!("The continuous copy has nothing from {} or before.", shown(at)))
                .next("Name a later moment. It keeps the last 7 days"))
        }
        _ => Err(failed("Litestream could not restore from the bucket", &output)),
    }
}

/// `2026-12-23T14:05`, the time in Jakarta as this program shows it.
pub fn moment(ctl: &Ctl, text: &str) -> Result<Ms> {
    let typed = text.trim().trim_end_matches(" WIB").replace(' ', "T");
    let at = Ms::parse(&format!("{typed}:00+07:00")).filter(|at| *at <= ctl.time.now());
    at.ok_or_else(|| {
        Trouble::new(format!("\"{text}\" is no moment in the past.")).next("Write it so: --at 2026-12-23T14:05")
    })
}

/// Runs the Litestream that also writes the copy, in a container of its own.
fn litestream(
    ctl: &Ctl,
    settings: &Settings,
    out: Option<&Path>,
    args: Vec<String>,
    limit: Duration,
) -> Result<crate::process::Output> {
    let image = format!("litestream/litestream:{}", settings.host.pins.litestream);
    if !ctl.docker.has_image(&image)? {
        ctl.docker.pull(&image)?;
    }
    let mut read = settings.env.reader();
    let env = ["LITESTREAM_ACCESS_KEY_ID", "LITESTREAM_SECRET_ACCESS_KEY", "R2_ENDPOINT", "R2_BUCKET"]
        .into_iter()
        .filter_map(|name| Some((name.to_owned(), read.maybe::<Secret<String>>(name)?.expose().clone())))
        .collect();
    let mut mounts = vec![(ctl.layout.compose().join("litestream.yml"), CONFIG.to_owned(), true)];
    mounts.extend(out.map(|folder| (folder.to_path_buf(), "/out".to_owned(), false)));
    ctl.docker.once(&Once {
        image,
        user: format!("{CORE_UID}:{CORE_UID}"),
        // The way out that the server uses: Litestream's own network is not there before Litestream runs.
        network: Some(ctl.layout.network("core_egress")),
        mounts,
        env,
        args,
        limit,
        ..Once::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As version 0.5.21 prints it.
    #[test]
    fn the_newest_state_has_the_time_of_its_first_piece() {
        let table = "level  min_txid          max_txid          size  created\n\
                     0      0000000000000009  0000000000000009  191   2026-12-25T07:40:39Z\n\
                     1      0000000000000004  0000000000000007  293   2026-12-25T07:40:30Z\n\
                     1      0000000000000008  0000000000000009  570   2026-12-25T07:40:43Z\n\
                     2      0000000000000004  0000000000000009  293   2026-12-25T07:45:00Z\n\
                     9      0000000000000001  0000000000000001  569   2026-12-25T07:59:29Z";
        assert_eq!(newest_in(table).unwrap(), Ms::parse("2026-12-25T07:40:39Z"));
        assert_eq!(newest_in("level  min_txid  max_txid  size  created").unwrap(), None);
        assert!(newest_in("level\nsomething else").is_err());
    }
}
