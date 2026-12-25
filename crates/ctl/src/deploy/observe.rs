use std::time::Duration;

use blance_common::Ms;
use serde::{Deserialize, Serialize};

use super::smoke;
use crate::accesslog::{Bad, Rates, Why, counts};
use crate::ctl::Ctl;
use crate::layout::Slot;
use crate::state::State;
use crate::trouble::{Result, Trouble};

const EVERY: Duration = Duration::from_secs(5);
/// Checks in a row that may fail before it counts.
const PATIENCE: u32 = 3;
/// The pages are asked for at every so many looks: each question starts a program in the container.
const PAGES: u32 = 4;
/// Whoever is turned away has the answer at once, and a good one takes its time. So in the first moments only the bad ones
/// stand in the log, also those that were always bad. Customers are judged when at least so much time has passed.
const FIRST: Duration = Duration::from_mins(1);
/// At the end the newest requests are judged alone too: a server that begins well and is full after some minutes stays full.
const LAST: Duration = Duration::from_secs(100);

/// The old server, just before customers were sent to the new one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Before {
    pub rates: Rates,
    /// An operator had stopped all model requests.
    pub stopped: bool,
}

/// Looks at the new server until the time is over. `Err` as soon as it is not good enough.
pub fn watch(ctl: &Ctl, state: &State, slot: Slot, until: Ms) -> Result<()> {
    let run = state.run.as_ref();
    let old = run.and_then(|run| run.from);
    let before = run.and_then(|run| run.before.clone()).unwrap_or_else(|| before(ctl, state, slot));
    // Everybody since the switch counts, also those who came while the background jobs moved. All of it is measured in
    // time that has passed: the clock may be set meanwhile.
    let (begin, begun) = (ctl.time.now(), ctl.time.steady());
    let customers_for = begin.since(opened(ctl, state, slot));
    let most = Duration::from_secs(run.map_or(0, |run| run.watch_seconds));
    let left = until.since(begin).min(most);
    let (mut unwell, mut looks, mut blind) = (0, 0, false);
    // Whoever is turned away because of a stop by an operator says nothing about this server. `stop`: until when there was
    // one, in time that has passed.
    let (mut stopped, mut stop) = (before.stopped, None);
    // The model makers do not answer, and the old server could not help its customers either.
    let mut outside = false;
    ctl.line(format!("  until {}; blancectl rollback turns it round", crate::time::shown(until)));
    loop {
        // One look at least, and the first one after a pause: nginx needs a moment to hand over.
        ctl.time.wait(EVERY);
        asked_back(ctl)?;
        looks += 1;
        let passed = ctl.time.steady().saturating_sub(begun);
        let over = passed >= left;
        // A server can live and still fail everybody, and at night nobody comes whose errors could be counted. What was
        // good before the first customer must still be good at the end.
        let asks = unwell > 0 || looks % PAGES == 0 || over;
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
        if stopped {
            stopped = is_stopped(ctl, slot);
            // Lifted since the last look, and the server hears of it a moment later.
            stop = Some(if stopped { passed } else { passed + EVERY });
        }
        let now = ctl.time.now();
        let whole = customers_for + passed;
        let count = |time: Duration| {
            counts(&*ctl.files, &ctl.layout, now.minus(time), now, Some(&ctl.layout.app_address(slot)))
        };
        let judge = |stop: Option<Duration>, outside: bool| -> Result<Option<Bad>> {
            let (all, not_its_own) = (count(whole)?, outside || stop.is_some());
            let mut bad = all.errors(&before.rates, not_its_own);
            if over || whole >= FIRST {
                bad = bad.or_else(|| all.losses(&before.rates, not_its_own));
            }
            let since = match stop {
                Some(until) => passed.saturating_sub(until),
                None if over => LAST.min(whole),
                None => Duration::ZERO,
            };
            if bad.is_none() && !outside && since >= FIRST {
                bad = count(since)?.losses(&before.rates, false);
            }
            Ok(bad)
        };
        let bad = loop {
            match judge(stop, outside) {
                Ok(Some(bad)) if matches!(bad.why, Why::Busy | Why::Silent) && !outside => {
                    if bad.why == Why::Busy && !stopped && is_stopped(ctl, slot) {
                        // Whoever stops everything, perhaps for this repair, must not lose the repair by it.
                        (stopped, stop) = (true, Some(passed));
                    } else if old.is_some_and(|old| smoke::is_turned_away(ctl, old)) {
                        ctl.line(format!(
                            "  Warning: {} The old one cannot help them either, so this goes on.",
                            bad.text
                        ));
                        outside = true;
                    } else {
                        break Some(bad);
                    }
                }
                Ok(bad) => break bad,
                Err(error) => {
                    // It says nothing about the server, but somebody should know that half of the watch is missing.
                    if !blind {
                        ctl.line(format!("  Warning: the errors of customers cannot be counted: {}", error.what));
                    }
                    blind = true;
                    break None;
                }
            }
        };
        if let Some(bad) = bad {
            return Err(Trouble::new(bad.text));
        }
        if over && unwell == 0 {
            smoke::real_answer(ctl, slot, old)?;
            // That can take a minute, and whoever types `blancectl rollback` meanwhile means this release.
            return asked_back(ctl);
        }
    }
}

/// Whether an operator has stopped all model requests, also after a restore. The table begins with what is stopped.
fn is_stopped(ctl: &Ctl, slot: Slot) -> bool {
    let output = ctl.server(slot, &["switch", "list"], Duration::from_secs(20));
    output.is_ok_and(|output| {
        output.ok() && output.text().lines().any(|line| line.split_whitespace().next() == Some("all"))
    })
}

fn asked_back(ctl: &Ctl) -> Result<()> {
    if ctl.files.exists(&ctl.layout.path("go-back")) {
        return Err(Trouble::new("An operator asked to go back."));
    }
    Ok(())
}

/// Since when customers reach the release in this slot. Notes of an older blancectl do not say it; then it is not longer
/// than its container is there.
fn opened(ctl: &Ctl, state: &State, slot: Slot) -> Ms {
    let started = || ctl.docker.container(slot.service()).ok().flatten().and_then(|container| container.started);
    state.since.slot(slot).or_else(started).unwrap_or_default()
}

/// How the old server did in the ten minutes before customers were sent to `new`. Its slot may have had another release in
/// that time, perhaps one that was sent back because it failed everybody: its errors would excuse those of the new server.
pub fn before(ctl: &Ctl, state: &State, new: Slot) -> Before {
    let Some(old) = state.run.as_ref().and_then(|run| run.from) else { return Before::default() };
    let switch = state.since.slot(new).unwrap_or_else(|| ctl.time.now());
    let start = switch.minus(Duration::from_mins(10)).max(opened(ctl, state, old));
    let address = ctl.layout.app_address(old);
    let rates = counts(&*ctl.files, &ctl.layout, start, switch, Some(&address)).unwrap_or_default().short();
    Before { rates, stopped: is_stopped(ctl, old) }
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
