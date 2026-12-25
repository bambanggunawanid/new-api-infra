use super::machine::{self, Action, Event, Kind, Order, Run, Step};
use super::{kit, perform};
use crate::ctl::Ctl;
use crate::lock::{Lock, WATCH, busy};
use crate::notice;
use crate::release::Release;
use crate::state::State;
use crate::time::long;
use crate::trouble::{Result, Trouble};

/// How long a new server is watched before the old one stops.
pub const WATCH_SECONDS: u64 = 300;

/// `blancectl deploy`: the whole way from a digest to a live server.
pub fn deploy(ctl: &Ctl, order: Order) -> Result<()> {
    let _lock = Lock::take(ctl, &format!("deploy {}", order.release.short()))?;
    let state = settle(ctl)?;
    ctl.line(match order.kind {
        Kind::Same => format!("Starting {} again with the settings of today.", order.release.short()),
        Kind::Rollback => format!("Going back to {}.", order.release.short()),
        Kind::Deploy => format!("Deploying {}.", order.release.short()),
    });
    if order.infra {
        ctl.line(
            "  nginx, cloudflared and Litestream may start again: about 10 seconds without answers, and longer ones are cut.",
        );
    } else if state.live.is_some() {
        ctl.line("  Customers notice nothing. The old server stays until the new one has proven itself.");
    }
    drive(ctl, state, Event::Asked(order))?;
    crate::backup::continuous::remind(ctl);
    Ok(())
}

/// Ends a deploy or a restore that was interrupted. Every command that changes something begins with this.
pub fn settle(ctl: &Ctl) -> Result<State> {
    let state = crate::backup::restore::settle(ctl, ctl.state()?)?;
    let Some(run) = &state.run else {
        tidy(ctl, &state)?;
        return Ok(state);
    };
    ctl.line(format!("A deploy of {} was interrupted while {}.", run.release.short(), run.step.doing()));
    let result = drive(ctl, state, Event::Resumed);
    let state = ctl.state()?;
    if state.run.is_some() {
        result?;
    }
    Ok(state)
}

/// Runs the steps until the deploy has ended. `Err` when the new version did not stay live.
fn drive(ctl: &Ctl, mut state: State, mut event: Event) -> Result<()> {
    // The reason of a failure that stands on the screen already.
    let mut told = String::new();
    let mut done = None;
    let result = loop {
        let next = machine::next(&state, event, ctl.time.now())?;
        // A release file can be read without a fault and still be refused.
        if let Some(line) = done.take()
            && (next.action.is_some() || next.state.last.as_ref().is_none_or(|last| last.ok))
        {
            ctl.line(line);
        }
        next.state.save(&*ctl.files, &ctl.layout)?;
        let stop = next.stop;
        state = next.state;
        if let Some(slot) = stop {
            // It is written down as waiting. If this fails, `watch` and the next deploy do it again.
            if let Err(error) = perform::let_go(ctl, &mut state) {
                ctl.line(format!("  {error}"));
            }
            if state.draining.is_some_and(|d| d.told.is_none()) {
                ctl.line(format!(
                    "  The server {} stays until nginx has ended its last connections to it, at most 17 minutes.",
                    slot.name()
                ));
            }
        }
        let Some(action) = next.action else { break ended(&state) };
        let start = ctl.time.now();
        let step = state.run.as_ref().map(|run| run.step);
        if let Some(step) = step {
            ctl.line(format!("[{}] {}", name(step), step.doing()));
        }
        event = perform::perform(ctl, &mut state, &action);
        match &event {
            Event::Failed(why) => {
                ctl.line(format!("  failed: {why}"));
                told.clone_from(why);
            }
            _ if !matches!(action, Action::Watch { .. }) => {
                done = Some(format!("  done in {}", long(ctl.time.now().since(start))));
            }
            _ => {}
        }
    };
    if state.run.is_none() {
        tidy(ctl, &state)?;
        kit::prune(ctl, &state);
    }
    if let Some(last) = &state.last {
        let rest = last.text.strip_prefix(told.as_str()).unwrap_or(&last.text).trim_start_matches('\n');
        if !rest.is_empty() {
            ctl.line(rest);
        }
        tell(ctl, if last.ok { "Deploy: " } else { "Deploy did not succeed: " }, &last.text);
    }
    result
}

fn ended(state: &State) -> Result<()> {
    if let Some(run) = &state.run {
        return Err(Trouble::new(format!(
            "Customers could not be sent back to the old server. Both servers run. {}",
            run.why.as_deref().unwrap_or_default()
        ))
        .next(format!("blancectl up tries again; {}", who_says_why(run.why.as_deref().unwrap_or_default()))));
    }
    match &state.last {
        Some(last) if !last.ok => {
            let more =
                if last.text.contains("-cloudflared-1") { who_says_why(&last.text) } else { "then deploy again" };
            Err(Trouble::new("The new version is not live.").next(format!("Repair what is named above, {more}")))
        }
        _ => Ok(()),
    }
}

fn who_says_why(why: &str) -> &'static str {
    if why.contains("-cloudflared-1") {
        "blancectl logs cloudflared shows why, most often a wrong TUNNEL_TOKEN in .env"
    } else {
        "blancectl logs edge-proxy shows what nginx says"
    }
}

/// Puts the settings files in order and renews what the live release brought for this machine.
fn tidy(ctl: &Ctl, state: &State) -> Result<()> {
    let files = &*ctl.files;
    if state.last.as_ref().is_none_or(|last| last.ok) {
        crate::settings::accept(files, &ctl.layout)?;
        if let Some(live) = state.live_release() {
            kit::install(ctl, live)?;
        }
    } else {
        crate::settings::give_back(files, &ctl.layout)?;
    }
    files.remove(&ctl.layout.path("go-back"))
}

fn tell(ctl: &Ctl, head: &str, text: &str) {
    if let Ok(settings) = ctl.settings_or_good()
        && let Err(error) = notice::telegram(&*ctl.http, &settings.host.contacts, &format!("{head}{text}"))
    {
        ctl.line(format!("  {error}"));
    }
}

const fn name(step: Step) -> &'static str {
    match step {
        Step::Verify => "1/10",
        Step::Pull => "2/10",
        Step::Check => "3/10",
        Step::Backup => "4/10",
        Step::Free => "5/10",
        Step::Start => "6/10",
        Step::Smoke => "7/10",
        Step::Switch => "8/10",
        Step::Jobs => "9/10",
        Step::Watch => "10/10",
        Step::Clear | Step::Back | Step::BackJobs => "back",
    }
}

/// `blancectl rollback`: while a new server is still watched this only asks the running deploy to turn round.
pub fn rollback(ctl: &Ctl, to: Option<&str>, watch_seconds: u64) -> Result<()> {
    let State { run, live: meant, .. } = ctl.state()?;
    let turns = |run: &Run| run.from.is_some() && to.is_none();
    match (Lock::holder(&ctl.layout), run) {
        (Some(_), Some(run)) if run.step == Step::Watch && turns(&run) => {
            if turn_round(ctl)? {
                return Ok(());
            }
            // It had just ended well. Then this is an ordinary way back.
        }
        // It looks around for a second, or ends a deploy. What is live is known when it is done.
        (Some(holder), _) if holder.is_empty() || holder.starts_with(WATCH) => drop(Lock::take(ctl, "rollback")?),
        (Some(_), Some(run)) => {
            return Err(Trouble::new(format!("A deploy is under way: it is {}.", run.step.doing())).next(
                "Wait a moment. It goes back by itself when a step fails; from \"watching\" on, blancectl rollback works",
            ));
        }
        (Some(holder), None) => return Err(busy(&holder)),
        // The program that watched was killed. Its deploy is ended first, and nobody waits for the rest of the minutes.
        (None, Some(run))
            if matches!(run.step, Step::Switch | Step::Jobs | Step::Watch | Step::Back | Step::BackJobs)
                && turns(&run) =>
        {
            let _lock = Lock::take(ctl, "rollback")?;
            if let Some(run) = ctl.state()?.run {
                if !matches!(run.step, Step::Back | Step::BackJobs) {
                    ask_back(ctl)?;
                }
                if settle(ctl)?.last.is_some_and(|last| !last.ok) {
                    return Ok(());
                }
            }
        }
        (None, _) => {}
    }
    let state = ctl.state()?;
    if to.is_none()
        && state.live != meant
        && let Some(last) = state.last.as_ref().filter(|last| !last.ok)
    {
        // Whoever ended the deploy has sent customers back already. The release before that one is not meant.
        ctl.line(&last.text);
        return Ok(());
    }
    let release = match to {
        Some(digest) => {
            let asked = Release::asked(digest)?;
            state.known(&asked.digest).cloned().ok_or_else(|| {
                Trouble::new(format!("{digest} was not live here lately.")).next("blancectl pins lists the releases")
            })?
        }
        None => state.previous().cloned().ok_or_else(|| {
            Trouble::new("There is no earlier release to go back to.").next("blancectl pins lists the releases")
        })?,
    };
    deploy(ctl, Order { kind: Kind::Rollback, release, infra: false, accept_faults: false, watch_seconds })
}

fn ask_back(ctl: &Ctl) -> Result<()> {
    ctl.files.write(&ctl.layout.path("go-back"), b"asked by an operator\n", crate::files::Own::PLAIN)
}

/// How long the running deploy may take for the way back: the bot alone gets most of a minute to end.
const TURNS: u32 = 180;

/// `false`: the deploy had ended before it saw the question, and its release is live.
fn turn_round(ctl: &Ctl) -> Result<bool> {
    ask_back(ctl)?;
    ctl.line("The running deploy goes back now.");
    for _ in 0..TURNS {
        ctl.time.wait(std::time::Duration::from_secs(1));
        if let State { run: None, last: Some(last), .. } = ctl.state()?
            && !Lock::is_taken(&ctl.layout)
        {
            if !last.ok {
                ctl.line(&last.text);
            }
            return Ok(!last.ok);
        }
    }
    Err(Trouble::new("The running deploy did not go back within three minutes.").next("blancectl status"))
}
