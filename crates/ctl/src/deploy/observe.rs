use std::time::Duration;

use blance_common::Ms;

use super::smoke;
use crate::accesslog::{Rate, count};
use crate::ctl::Ctl;
use crate::layout::Slot;
use crate::state::State;
use crate::trouble::{Result, Trouble};

const EVERY: Duration = Duration::from_secs(5);
/// Checks in a row that may fail before it counts.
const PATIENCE: u32 = 3;
/// The pages are asked for at every so many looks: each question starts a program in the container.
const PAGES: u32 = 4;

/// Looks at the new server until the time is over. `Err` as soon as it is not good enough.
pub fn watch(ctl: &Ctl, state: &State, slot: Slot, until: Ms) -> Result<()> {
    let from = state.run.as_ref().map_or_else(|| ctl.time.now(), |run| run.since);
    let before = before(ctl, state, from);
    let old = state.run.as_ref().and_then(|run| run.from);
    let (mut unwell, mut looks) = (0, 0);
    ctl.line(format!("  until {}; blancectl rollback turns it round", crate::time::shown(until)));
    loop {
        // One look at least, and the first one after a pause: nginx needs a moment to hand over.
        ctl.time.wait(EVERY);
        if ctl.files.exists(&ctl.layout.path("go-back")) {
            return Err(Trouble::new("An operator asked to go back."));
        }
        looks += 1;
        // A server can live and still fail everybody, and at night nobody comes whose errors could be counted.
        let asks = unwell > 0 || looks % PAGES == 0;
        match look(ctl, slot, asks) {
            Ok(()) => unwell = 0,
            Err(Look::Restarted(count)) => {
                return Err(Trouble::new(format!("The new server crashed and started again ({count} times).")));
            }
            Err(Look::Unwell(why)) => {
                unwell += 1;
                if unwell >= PATIENCE {
                    return Err(Trouble::new(format!("The new server is not well: {}.", why.trim_end_matches('.'))));
                }
            }
        }
        let address = ctl.layout.app_address(slot);
        let now = ctl.time.now();
        // A log that cannot be read says nothing about the server.
        let rate = count(&*ctl.files, &ctl.layout, from, now, Some(&address)).unwrap_or_default();
        if rate.is_bad() && rate.is_worse_than(before) {
            let Rate { requests, errors, .. } = rate;
            return Err(Trouble::new(format!("{errors} of {requests} requests ended in an error of the new server.")));
        }
        if rate.is_closed() && rate.is_more_closed_than(before) {
            let Rate { requests, busy, .. } = rate;
            return Err(Trouble::new(format!("The new server turned {busy} of {requests} requests away.")));
        }
        if now >= until && unwell == 0 {
            // What was good before the first customer must still be good after them.
            return smoke::test(ctl, slot, old);
        }
    }
}

/// How the old server did in the ten minutes before the switch. The slot may have had another release in that time, perhaps
/// one that was sent back because it failed everybody: its errors would excuse those of the new server.
fn before(ctl: &Ctl, state: &State, from: Ms) -> Rate {
    let Some(old) = state.run.as_ref().and_then(|run| run.from) else { return Rate::default() };
    let start = from.minus(Duration::from_mins(10)).max(state.since.slot(old).unwrap_or_default());
    count(&*ctl.files, &ctl.layout, start, from, Some(&ctl.layout.app_address(old))).unwrap_or_default()
}

enum Look {
    Restarted(u64),
    Unwell(String),
}

fn look(ctl: &Ctl, slot: Slot, asks: bool) -> std::result::Result<(), Look> {
    let container = ctl.docker.container(slot.service()).map_err(|error| Look::Unwell(error.what))?;
    let Some(container) = container else { return Err(Look::Unwell("its container is gone".to_owned())) };
    if container.restarts > 0 {
        return Err(Look::Restarted(container.restarts));
    }
    if !container.healthy() {
        return Err(Look::Unwell(format!("{} {}", container.status, container.health)));
    }
    if asks { smoke::pages(ctl, slot).map_err(|error| Look::Unwell(error.what)) } else { Ok(()) }
}
