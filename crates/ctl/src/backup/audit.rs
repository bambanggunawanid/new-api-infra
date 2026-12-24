//! The end of the audit log, kept outside of the database: whoever cuts lines off and hides it inside the database is seen
//! by comparing the two.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::keep;
use super::offsite::Place;
use crate::ctl::Ctl;
use crate::state::State;
use crate::time::{shown, stamp};
use crate::trouble::{Result, Trouble};

/// Its place in `notes.json`.
const NOTE: &str = "audit";
/// A drill comes once a week.
const DAYS: usize = 9;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    head: String,
    /// The stamp from which copies belong to the log of now. After a restore the log is a shorter one, and that is right.
    since: String,
}

fn kept(ctl: &Ctl) -> Option<(Kept, String)> {
    let note = crate::notes::load(&*ctl.files, &ctl.layout).remove(NOTE)?;
    let kept: Kept = serde_json::from_value(note.facts).ok()?;
    let at = note.ok_at.map(shown).unwrap_or_default();
    (!kept.head.is_empty()).then_some((kept, at))
}

/// Notes the end of a log that was found good.
pub fn note(ctl: &Ctl, head: Option<&str>) -> Result<()> {
    let since = kept(ctl).map_or_else(|| stamp(ctl.time.now()), |(kept, _)| kept.since);
    write(ctl, head, since)
}

/// Another database is in place, and its log is the right one from now on.
pub fn begin_again(ctl: &Ctl, head: Option<&str>) -> Result<()> {
    write(ctl, head, stamp(ctl.time.now()))
}

fn write(ctl: &Ctl, head: Option<&str>, since: String) -> Result<()> {
    let kept = Kept { head: head.unwrap_or_default().to_owned(), since };
    let facts = serde_json::to_value(kept).map_err(|error| Trouble::new(error.to_string()))?;
    crate::notes::write(&*ctl.files, &ctl.layout, NOTE, ctl.time.now(), None, &facts)
}

/// Whether the live log still holds the line that was its end when the last good copy was made.
pub fn compare(ctl: &Ctl, state: &State) -> Result<()> {
    match kept(ctl) {
        Some((kept, at)) => holds(ctl, state, &kept.head, &at),
        None => Ok(()),
    }
}

/// The same with what stands beside the copies in the second place, which nobody can change from this machine. One copy of
/// each day since the last drill is enough: a log that was cut lacks all lines from there on.
pub fn compare_far(ctl: &Ctl, state: &State, place: &Place, scratch: &Path) -> Result<()> {
    // Without a note this machine has made no copy with a log yet: what lies there comes from another one.
    let Some((Kept { since, .. }, _)) = kept(ctl) else { return Ok(()) };
    for day in place.days(ctl)?.iter().take(DAYS) {
        let mut names: Vec<String> = place.list(ctl, day)?.into_iter().map(|far| far.name).collect();
        names.sort_by(|a, b| b.cmp(a));
        for name in names.iter().filter(|name| keep::slip_stamp_of(name).is_some_and(|stamp| stamp >= since.as_str())) {
            let path = scratch.join(name);
            place.fetch(ctl, name, &path)?;
            let slip = super::read_slip(ctl, &path).unwrap_or_default();
            // One with a fault may name the end of the log that was already cut.
            if let (Some(head), true) = (&slip.audit_head, slip.problems.is_empty()) {
                holds(ctl, state, head, &format!("{name} in the second place"))?;
                break;
            }
        }
    }
    Ok(())
}

fn holds(ctl: &Ctl, state: &State, head: &str, noted: &str) -> Result<()> {
    let live = state.live.ok_or_else(|| Trouble::new("Nothing runs here yet."))?;
    let output = ctl.server(live, &["audit", "verify", "--head", head], Duration::from_mins(2))?;
    if output.ok() {
        return Ok(());
    }
    Err(Trouble::new(format!("The audit log does not fit what was noted ({noted}): {}", output.tail())).next(
        "Somebody may have changed the database: runbook, data got out. If you put another database there yourself, remove \
         \"audit\" from /opt/blance/notes.json",
    ))
}
