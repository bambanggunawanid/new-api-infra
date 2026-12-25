use std::time::Duration;

use super::machine::{Action, Event, Kind};
use super::{check, kit, observe, route, smoke};
use crate::backup;
use crate::ctl::Ctl;
use crate::layout::Slot;
use crate::state::{Draining, State};
use crate::trouble::{Result, Trouble};

/// How long a server may take to finish its last requests: its own limit of 900 seconds and some room.
const FINISH: Duration = Duration::from_secs(960);
/// nginx ends its old workers after 16 minutes, `worker_shutdown_timeout`.
const NGINX_LETS_GO: Duration = Duration::from_mins(17);
/// All of it when customers wait for the way back.
const FINISH_IN_A_HURRY: Duration = Duration::from_secs(30);

/// Does one thing and says how it went. `state` changes only in what an action finds out, such as the images in use.
pub fn perform(ctl: &Ctl, state: &mut State, action: &Action) -> Event {
    let result = match action {
        Action::Verify => match check::release(ctl, state) {
            Ok(release) => return Event::Checked(release),
            Err(error) => Err(error),
        },
        Action::Pull => kit::fetch(ctl, state),
        Action::Check => check::before_start(ctl, state),
        Action::Backup => {
            let accept_faults = state.run.as_ref().is_some_and(|run| run.accept_faults);
            backup::before_deploy(ctl, state, accept_faults)
        }
        Action::Free(slot) => free(ctl, state, *slot),
        Action::Start(slot) => start(ctl, state, *slot),
        Action::Smoke(slot) => {
            if ctl.settings().is_ok_and(|settings| settings.host.verify_key.is_none()) {
                ctl.line("  No real answer is tested: VERIFY_API_KEY and VERIFY_MODEL are empty.");
            }
            smoke::test(ctl, *slot, state.live)
        }
        Action::Route(slot) => switch(ctl, state, *slot),
        Action::Jobs(slot) => jobs(ctl, state, *slot),
        Action::Watch { slot, until } => observe::watch(ctl, state, *slot, *until),
        Action::Remove(slot) => remove(ctl, *slot),
    };
    match result {
        Ok(()) => Event::Did,
        Err(error) => Event::Failed(error.to_string()),
    }
}

fn switch(ctl: &Ctl, state: &mut State, slot: Slot) -> Result<()> {
    if route::is_going_back(state) {
        wake(ctl, state, slot)?;
    } else if state.run.as_ref().is_some_and(|run| run.before.is_none()) {
        let before = observe::before(ctl, state, slot);
        if let Some(run) = &mut state.run {
            run.before = Some(before);
        }
    }
    route::to(ctl, state, slot)
}

/// The old server may have ended or hang since the new one is watched. Then it is started again before customers go back to
/// it, and when that does not work they stay where some of them get an answer.
fn wake(ctl: &Ctl, state: &State, slot: Slot) -> Result<()> {
    let healthy = |slot: Slot| Ok(ctl.docker.container(slot.service())?.is_some_and(|c| c.healthy()));
    if healthy(slot)? {
        return Ok(());
    }
    ctl.line(format!("  The old server {} does not run well and is started again first.", slot.name()));
    // With what it had: the new settings may be the reason for all this.
    crate::settings::give_back(&*ctl.files, &ctl.layout)?;
    let settings = route::settings_of_before(ctl)?;
    let release = state.slot(slot).ok_or_else(|| Trouble::new("It is not known what runs in this slot."))?;
    let compose = ctl.compose(&settings, state, release, &settings.host.pins);
    let args = [
        "up",
        "--detach",
        "--no-deps",
        "--pull",
        "never",
        "--force-recreate",
        "--timeout",
        "10",
        "--wait",
        "--wait-timeout",
        "60",
        slot.service(),
    ];
    match ctl.docker.compose(&compose, &args, Duration::from_mins(2)) {
        Err(error) if healthy(slot.other())? => Err(error.during("The old server does not start")),
        // Neither of them is well: then there is nothing to lose.
        _ => Ok(()),
    }
}

/// Lets a server go that has lost its customers. It is told to finish once nginx cannot send it anything any more; until
/// then nothing happens, and `watch` or the next deploy asks again. Told, it answers what it has, and exits.
pub fn let_go(ctl: &Ctl, state: &mut State) -> Result<()> {
    let Some(draining) = state.draining.filter(|d| d.told.is_none()) else { return Ok(()) };
    let container = ctl.docker.container(draining.slot.service())?.filter(crate::docker::Container::running);
    if let Some(container) = container {
        let waited = ctl.time.now().since(draining.since);
        if waited < NGINX_LETS_GO && route::old_worker_left(ctl)? {
            return Ok(());
        }
        ctl.docker.signal(&container.name, "TERM")?;
        ctl.line(format!("  The server {} finishes its last requests and stops by itself.", draining.slot.name()));
    }
    state.draining = Some(Draining { told: Some(ctl.time.now()), ..draining });
    ctl.save(state)
}

/// Looks after a server that has lost its customers: tells it to stop, and ends it when it is past its time. Called by
/// `watch`, once a minute.
pub fn end_overdue(ctl: &Ctl, state: &mut State) -> Result<()> {
    let Some(draining) = state.draining else { return Ok(()) };
    if state.live == Some(draining.slot) {
        // Cannot happen by our own hand. Never stop the live server because of a wrong note.
        state.draining = None;
        return ctl.save(state);
    }
    let_go(ctl, state)?;
    let running = ctl.docker.container(draining.slot.service())?.filter(crate::docker::Container::running);
    if let Some(container) = running {
        match state.draining.and_then(|d| d.told) {
            Some(told) if ctl.time.now().since(told) > FINISH => {
                ctl.line(format!("The server {} did not finish in time and is stopped now.", draining.slot.name()));
                ctl.docker.stop(&container.name, Duration::from_secs(10))?;
            }
            _ => return Ok(()),
        }
    }
    state.draining = None;
    ctl.save(state)
}

fn free(ctl: &Ctl, state: &mut State, slot: Slot) -> Result<()> {
    if state.live == Some(slot) {
        return Err(Trouble::new(format!("The slot {} is live and cannot be used.", slot.name())));
    }
    let start = ctl.time.now();
    // A server without a note is what an interrupted start left behind.
    if state.draining.is_none_or(|d| d.slot != slot) {
        state.draining = Some(Draining { slot, since: start, told: None });
        ctl.save(state)?;
    }
    // Customers who wait for the way back come before the last answers of a server that is given up.
    let hurry = state.run.as_ref().is_some_and(|run| run.kind == Kind::Rollback);
    let mut told_us = false;
    while let Some(container) = ctl.docker.container(slot.service())? {
        if !container.running() {
            return ctl.docker.remove(&container.name);
        }
        let_go(ctl, state)?;
        let now = ctl.time.now();
        let late = state.draining.and_then(|d| d.told).is_some_and(|told| now.since(told) > FINISH);
        if late || (hurry && now.since(start) > FINISH_IN_A_HURRY) {
            ctl.docker.stop(&container.name, Duration::from_secs(10))?;
            continue;
        }
        if !told_us {
            ctl.line("  The other server still finishes its last answers. This can take up to 16 minutes.");
            told_us = true;
        }
        ctl.time.wait(Duration::from_secs(2));
    }
    Ok(())
}

fn start(ctl: &Ctl, state: &State, slot: Slot) -> Result<()> {
    let settings = ctl.settings()?;
    let release = state.slot(slot).ok_or_else(|| Trouble::new("It is not known what to start."))?;
    backup::continuous::before_server(ctl)?;
    crate::settings::write(&*ctl.files, &ctl.layout, &settings.env)?;
    let compose = ctl.compose(&settings, state, release, &settings.host.pins);
    let args = [
        "up",
        "--detach",
        "--no-deps",
        "--no-build",
        "--pull",
        "never",
        "--wait",
        "--wait-timeout",
        "90",
        slot.service(),
    ];
    ctl.docker.compose(&compose, &args, Duration::from_mins(3)).map(|_| ()).map_err(|error| {
        // What the server said itself is worth more than what Compose says about it.
        let logs = ctl.docker.compose(
            &compose,
            &["logs", "--no-color", "--no-log-prefix", "--tail", "12", slot.service()],
            Duration::from_secs(20),
        );
        let said = logs.map(|output| output.text()).unwrap_or_default();
        if said.is_empty() {
            error
        } else {
            Trouble::new(format!("The new server did not become ready. It said:\n    {}", said.replace('\n', "\n    ")))
        }
    })
}

fn jobs(ctl: &Ctl, state: &State, slot: Slot) -> Result<()> {
    if route::is_going_back(state) {
        // The bot below reads its file when it starts.
        crate::settings::give_back(&*ctl.files, &ctl.layout)?;
    }
    let output = ctl.server(slot, &["take-active"], Duration::from_secs(30))?;
    if !output.ok() {
        return Err(Trouble::new(format!(
            "The server {} did not take the background jobs: {}",
            slot.name(),
            output.tail()
        )));
    }
    if let Err(error) = bot(ctl, state, slot) {
        // Telegram is not worth going back for. The bot in place talks to both servers.
        ctl.line(format!("  The Telegram bot was not renewed: {error}"));
    }
    Ok(())
}

fn bot(ctl: &Ctl, state: &State, slot: Slot) -> Result<()> {
    let settings = ctl.settings()?;
    let (true, Some(release)) = (settings.host.bot, state.slot(slot)) else { return Ok(()) };
    let compose = ctl.compose(&settings, state, release, &settings.host.pins);
    // Its settings came with a new file, which a running container does not see.
    let args = ["up", "--detach", "--no-deps", "--pull", "never", "--force-recreate", "--timeout", "40", "bot"];
    ctl.docker.compose(&compose, &args, Duration::from_mins(2)).map(|_| ())
}

fn remove(ctl: &Ctl, slot: Slot) -> Result<()> {
    match ctl.docker.container(slot.service())? {
        Some(container) => ctl.docker.remove(&container.name),
        None => Ok(()),
    }
}
