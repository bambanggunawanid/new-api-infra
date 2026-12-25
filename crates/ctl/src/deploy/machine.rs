//! The steps of a deploy as a pure function: no Docker, no files, no clock.
//!
//! ```text
//!   verify → pull → check → backup → free → start → smoke → switch → jobs → watch → (stop the old one) → done
//!      └──────┴───────┴───────┴───────┘        └──────┴── clear        └───────┴──────┴── back → back-jobs → (stop the new one)
//!                nothing has changed        the live server was never touched      the old server is still running
//! ```
//!
//! The caller saves the state that comes back before it performs the action that comes with it. After a crash it sends
//! [`Event::Resumed`]. Every action can be repeated.

use std::time::Duration;

use blance_common::Ms;
use serde::{Deserialize, Serialize};

use super::observe::Before;
use crate::layout::Slot;
use crate::release::Release;
use crate::state::{Draining, Outcome, State};
use crate::trouble::Trouble;

/// How often the way back is tried before a person or the next `watch` has to look at it.
const TRIES: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A new release.
    Deploy,
    /// The same release again, so that it reads changed settings.
    Same,
    /// An earlier release.
    Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Verify,
    Pull,
    Check,
    Backup,
    Free,
    Start,
    Smoke,
    Switch,
    Jobs,
    Watch,
    /// The new server is taken away. No customer ever reached it.
    Clear,
    /// Customers go back to the old server.
    Back,
    BackJobs,
}

impl Step {
    /// For messages: "The deploy stopped while it was …".
    pub const fn doing(self) -> &'static str {
        match self {
            Self::Verify => "checking the release",
            Self::Pull => "fetching the release",
            Self::Check => "testing the settings and the configuration",
            Self::Backup => "making a backup",
            Self::Free => "waiting for the other slot to be free",
            Self::Start => "starting the new server",
            Self::Smoke => "testing the new server",
            Self::Switch => "sending customers to the new server",
            Self::Jobs => "moving the background jobs",
            Self::Watch => "watching the new server",
            Self::Clear => "removing the new server",
            Self::Back => "sending customers back to the old server",
            Self::BackJobs => "moving the background jobs back",
        }
    }
}

/// A deploy that is under way.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub kind: Kind,
    pub step: Step,
    pub to: Slot,
    /// `None` on the first deploy: there is nothing to go back to.
    pub from: Option<Slot>,
    pub release: Release,
    /// nginx, cloudflared and Litestream may be made again too.
    pub infra: bool,
    /// The copy of before may hold a fault that the person knows.
    #[serde(default)]
    pub accept_faults: bool,
    pub watch_seconds: u64,
    pub started: Ms,
    /// When this step began.
    pub since: Ms,
    /// Why it goes back.
    pub why: Option<String>,
    pub tries: u32,
    /// How the old server did before the switch. Counted once: a busy log soon has no line left from that time.
    #[serde(default)]
    pub before: Option<Before>,
}

/// What a person or the agent asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub kind: Kind,
    pub release: Release,
    pub infra: bool,
    pub accept_faults: bool,
    pub watch_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Asked(Order),
    /// The signature is good and this is what it signs.
    Checked(Release),
    /// The action of this step worked.
    Did,
    /// It did not. For `Watch`: the new server is not good enough.
    Failed(String),
    /// The program starts again and finds an unfinished deploy.
    Resumed,
}

/// The one thing to do next. Its result comes back as an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Settings, free disk, signature.
    Verify,
    /// Image and kit.
    Pull,
    /// The new program accepts the settings, nginx its files, and nothing else would be restarted.
    Check,
    Backup,
    /// Waits until the slot has finished its last requests, then takes its container away.
    Free(Slot),
    Start(Slot),
    Smoke(Slot),
    /// Points both nginx at the slot. On failure what was in force before is in force again.
    Route(Slot),
    /// Gives the background jobs to the slot, and starts the bot of the same release.
    Jobs(Slot),
    /// Looks at the slot until this moment.
    Watch {
        slot: Slot,
        until: Ms,
    },
    /// Removes the container of a slot that no customer reached.
    Remove(Slot),
}

/// What to save, then what to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Next {
    pub state: State,
    pub action: Option<Action>,
    /// A slot that has lost its customers: it stops as soon as nobody can reach it any more. Repeating it is harmless.
    pub stop: Option<Slot>,
}

/// One step. `Err` means that the question itself was refused and nothing changes.
pub fn next(state: &State, event: Event, now: Ms) -> Result<Next, Trouble> {
    let mut state = state.clone();
    match (state.run.take(), event) {
        (None, Event::Asked(order)) => begin(state, order, now),
        (Some(run), Event::Asked(_)) => Err(unfinished(&run)),
        (None, _) => Ok(idle(state)),
        (Some(run), Event::Resumed) => Ok(resume(state, run, now)),
        (Some(run), Event::Failed(why)) => Ok(failed(state, run, why, now)),
        (Some(run), Event::Checked(release)) => Ok(checked(state, run, release, now)),
        (Some(run), Event::Did) => Ok(did(state, run, now)),
    }
}

fn unfinished(run: &Run) -> Trouble {
    Trouble::new(format!("A deploy of {} has not ended: it was {}.", run.release.short(), run.step.doing()))
        .next("blancectl up")
}

const fn idle(state: State) -> Next {
    Next { state, action: None, stop: None }
}

fn begin(state: State, order: Order, now: Ms) -> Result<Next, Trouble> {
    let live = state.live_release().map(|r| r.digest.as_str());
    if order.kind != Kind::Same && live == Some(order.release.digest.as_str()) {
        return Err(Trouble::new(format!("{} is already live.", order.release.short()))
            .next("blancectl deploy --same, when it should read changed settings"));
    }
    let run = Run {
        kind: order.kind,
        step: Step::Verify,
        to: state.live.map_or(Slot::Blue, Slot::other),
        from: state.live,
        release: order.release,
        infra: order.infra,
        accept_faults: order.accept_faults,
        // Without a release before it there is nothing to go back to, and nobody is served yet. After a fire these minutes count.
        watch_seconds: if state.live.is_none() { order.watch_seconds.min(FIRST_WATCH) } else { order.watch_seconds },
        started: now,
        since: now,
        why: None,
        tries: 0,
        before: None,
    };
    Ok(go(state, run, Step::Verify, now))
}

/// How long the very first release of a machine is watched, in seconds: time for the smoke test, which is repeated then.
const FIRST_WATCH: u64 = 20;

/// Enters a step and asks for its action.
fn go(mut state: State, mut run: Run, step: Step, now: Ms) -> Next {
    let again = run.step == step;
    run.step = step;
    run.since = now;
    let old = run.from.unwrap_or(run.to);
    let action = match step {
        Step::Verify => Action::Verify,
        Step::Pull => Action::Pull,
        Step::Check => Action::Check,
        Step::Backup => Action::Backup,
        Step::Free => Action::Free(run.to),
        Step::Start => {
            state.set_slot(run.to, Some(run.release.clone()));
            state.draining = None;
            Action::Start(run.to)
        }
        Step::Smoke => Action::Smoke(run.to),
        Step::Switch => {
            // A switch that was interrupted may have worked, and customers have been there since the first try.
            if !again {
                state.open(run.to, now);
            }
            Action::Route(run.to)
        }
        Step::Jobs => Action::Jobs(run.to),
        Step::Watch => Action::Watch { slot: run.to, until: now.plus(Duration::from_secs(run.watch_seconds)) },
        Step::Clear => Action::Remove(run.to),
        Step::Back => Action::Route(old),
        Step::BackJobs => Action::Jobs(old),
    };
    state.run = Some(run);
    Next { state, action: Some(action), stop: None }
}

fn checked(state: State, run: Run, release: Release, now: Ms) -> Next {
    if release.digest != run.release.digest {
        return failed(state, run, "The signed release file is about another image.".to_owned(), now);
    }
    if release.sequence < state.highest && state.known(&release.digest).is_none() {
        let why = format!(
            "Release {} is older than release {}, which was already live here, and it is not one of the last {}.",
            release.sequence,
            state.highest,
            state.releases.len()
        );
        return failed(state, run, why, now);
    }
    go(state, Run { release, ..run }, Step::Pull, now)
}

fn did(mut state: State, run: Run, now: Ms) -> Next {
    let step = match run.step {
        // The release came in without its signed file: that is no success.
        Step::Verify => return failed(state, run, "The release was not checked.".to_owned(), now),
        Step::Pull => Step::Check,
        // Going back must work while the live server is broken, and it changes no data.
        Step::Check if run.from.is_some() && run.kind != Kind::Rollback => Step::Backup,
        Step::Check | Step::Backup => Step::Free,
        Step::Free => Step::Start,
        Step::Start => Step::Smoke,
        Step::Smoke => Step::Switch,
        Step::Switch => {
            state.live = Some(run.to);
            Step::Jobs
        }
        Step::Jobs => Step::Watch,
        Step::Watch => return done(state, run, now),
        Step::Clear => {
            state.set_slot(run.to, None);
            return over(state, run, now);
        }
        Step::Back => {
            state.live = run.from;
            Step::BackJobs
        }
        Step::BackJobs => return returned(state, run, now),
    };
    go(state, run, step, now)
}

fn failed(state: State, run: Run, why: String, now: Ms) -> Next {
    let step = run.step;
    let mut run = Run { why: run.why.or(Some(why)), ..run };
    match step {
        Step::Verify | Step::Pull | Step::Check | Step::Backup | Step::Free => over(state, run, now),
        Step::Start | Step::Smoke => go(state, run, Step::Clear, now),
        Step::Switch if run.from.is_none() => go(state, run, Step::Clear, now),
        Step::Switch | Step::Jobs | Step::Watch if run.from.is_some() => go(state, run, Step::Back, now),
        // First deploy: a server with a problem is better than none. The jobs move by themselves when nobody has them.
        Step::Jobs => go(state, run, Step::Watch, now),
        Step::Switch | Step::Watch => done(state, run, now),
        // The container stays. It gets no customers, and `watch` removes it.
        Step::Clear => {
            let state = State { draining: Some(Draining { slot: run.to, since: now, told: None }), ..state };
            over(state, run, now)
        }
        Step::Back => {
            run.tries += 1;
            if run.tries < TRIES {
                go(state, run, Step::Back, now)
            } else {
                // Both servers run and one of them has the customers. Nothing is stopped until it is known which.
                idle(State { run: Some(run), ..state })
            }
        }
        // The new server gives the jobs away when it stops, so this error solves itself.
        Step::BackJobs => returned(state, run, now),
    }
}

fn resume(state: State, run: Run, now: Ms) -> Next {
    let step = run.step;
    let since = run.since;
    match step {
        // Somebody may have stopped it on purpose. What was not live yet does not become live by itself.
        Step::Verify | Step::Pull | Step::Check | Step::Backup | Step::Free | Step::Start | Step::Smoke => {
            failed(state, run, format!("It was interrupted while {}.", step.doing()), now)
        }
        // The five minutes count from the switch, not from the restart of this program.
        Step::Watch => {
            let mut next = go(state, run, step, since);
            if let Some(run) = &mut next.state.run {
                run.tries = 0;
            }
            next
        }
        _ => go(state, Run { tries: 0, ..run }, step, now),
    }
}

/// The new server stays. The old one finishes its requests and stops.
fn done(mut state: State, run: Run, now: Ms) -> Next {
    state.remember(run.release.clone());
    state.refused = state.refused.filter(|digest| *digest != run.release.digest);
    state.draining = run.from.map(|slot| Draining { slot, since: now, told: None });
    let text = run.why.map_or_else(
        || format!("{} is live.", run.release.short()),
        |why| format!("{} is live, with a warning: {why}", run.release.short()),
    );
    state.last = Some(Outcome { ok: true, digest: run.release.digest, text, at: now });
    Next { state, action: None, stop: run.from }
}

/// The old server is live again. The new one finishes its requests and stops.
fn returned(mut state: State, run: Run, now: Ms) -> Next {
    state.draining = Some(Draining { slot: run.to, since: now, told: None });
    let stop = Some(run.to);
    Next { stop, ..over(state, run, now) }
}

/// The deploy ends without a new version.
fn over(mut state: State, run: Run, now: Ms) -> Next {
    let why = run.why.unwrap_or_default();
    let text = match (run.from.and_then(|slot| state.slot(slot)), run.step) {
        (Some(old), Step::Back | Step::BackJobs) => format!("{why}\nCustomers are back on {}.", old.short()),
        (Some(old), _) => format!("{why}\n{} stayed live the whole time.", old.short()),
        (None, _) => why,
    };
    // One that never came so far, because the registry was down for example, says nothing about itself.
    if run.kind == Kind::Deploy && matches!(run.step, Step::Clear | Step::Back | Step::BackJobs) {
        state.refused = Some(run.release.digest.clone());
    }
    state.last = Some(Outcome { ok: false, digest: run.release.digest, text, at: now });
    idle(state)
}
