//! Which server gets the customers.

use std::time::Duration;

use super::kit;
use super::machine::Step;
use crate::backup::continuous;
use crate::ctl::{Ctl, Settings};
use crate::files::Own;
use crate::layout::{Layout, Slot};
use crate::state::{Pins, State};
use crate::trouble::{Result, Trouble};

const NGINX_FILE: &str = "/etc/nginx/blance/nginx.conf";

/// The one line that names the live server, for `edge` or `ops`.
pub fn upstream(layout: &Layout, door: &str, slot: Slot) -> String {
    // max_fails=0: with one server there is nothing to change over to, and nginx would refuse everybody for 10 seconds.
    if door == "edge" {
        format!("upstream core {{ server {}:8080 max_fails=0; keepalive 64; }}\n", layout.app_address(slot))
    } else {
        format!("upstream core_ops {{ server {}:9090 max_fails=0; keepalive 8; }}\n", layout.ops_address(slot))
    }
}

/// Whether customers return to the server of before. Then everything of before counts, the settings too.
pub fn is_going_back(state: &State) -> bool {
    state.run.as_ref().is_some_and(|run| matches!(run.step, Step::Back | Step::BackJobs))
}

/// What Compose got when everything worked: with a wrong token of the tunnel, the way back would fail like the way there.
pub fn settings_of_before(ctl: &Ctl) -> Result<Settings> {
    match crate::settings::good(&*ctl.files, &ctl.layout) {
        Some((env, host)) => Ok(Settings { env, host }),
        None => ctl.settings(),
    }
}

/// The slot that the file names. This is what nginx does, whatever `state.json` says.
pub fn current(ctl: &Ctl) -> Result<Option<Slot>> {
    let text = ctl.files.text(&ctl.layout.upstream("edge"))?.unwrap_or_default();
    Ok([Slot::Blue, Slot::Green].into_iter().find(|slot| text.contains(&format!("{}:", ctl.layout.app_address(*slot)))))
}

/// Sends customers to `slot`, with the nginx files of its release. When anything fails, what was in force before is in
/// force again, and customers have noticed nothing.
pub fn to(ctl: &Ctl, state: &mut State, slot: Slot) -> Result<()> {
    let release = state.slot(slot).cloned().ok_or_else(|| Trouble::new("It is not known what runs in this slot."))?;
    let infra = state.run.as_ref().is_some_and(|run| run.infra);
    let files = &*ctl.files;
    let root = ctl.layout.compose();
    let before = (kit::tree(files, &root)?, live(ctl)?);
    let new = (
        kit::tree(files, &ctl.kit(&release).join("compose"))?,
        [Some(upstream(&ctl.layout, "edge", slot)), Some(upstream(&ctl.layout, "ops", slot))],
    );
    if new.0.is_empty() {
        return Err(Trouble::new(format!("The files of {} are not on this machine.", release.short())));
    }
    let result = put(ctl, &new).and_then(|()| in_force(ctl, state, slot, infra));
    let Err(error) = result else { return Ok(()) };
    // Back to the files of before. nginx still runs with them, unless one of the two had already read the new ones.
    let undone = put(ctl, &before).and_then(|()| if before.1[0].is_none() { Ok(()) } else { undo(ctl, state, infra) });
    match undone {
        Ok(()) => Err(error),
        Err(second) => Err(Trouble::new(format!("{error}\n  Undoing it failed too: {second}"))),
    }
}

type Files = (kit::Tree, [Option<String>; 2]);

fn live(ctl: &Ctl) -> Result<[Option<String>; 2]> {
    Ok([ctl.files.text(&ctl.layout.upstream("edge"))?, ctl.files.text(&ctl.layout.upstream("ops"))?])
}

fn put(ctl: &Ctl, (tree, live): &Files) -> Result<()> {
    kit::put(&*ctl.files, &ctl.layout.compose(), tree)?;
    for (door, text) in ["edge", "ops"].into_iter().zip(live) {
        let path = ctl.layout.upstream(door);
        match text {
            Some(text) => {
                if let Some(folder) = path.parent() {
                    ctl.files.folder(folder, Own::FOLDER)?;
                }
                ctl.files.write(&path, text.as_bytes(), Own::PLAIN)?;
            }
            None => ctl.files.remove(&path)?,
        }
    }
    Ok(())
}

/// Makes nginx use the files: a reload for those that run, a start for those that do not.
fn in_force(ctl: &Ctl, state: &mut State, slot: Slot, infra: bool) -> Result<()> {
    let missing = missing(ctl)?;
    if !infra && missing.is_empty() {
        return reload(ctl);
    }
    let back = is_going_back(state);
    let settings = if back { settings_of_before(ctl)? } else { ctl.settings()? };
    let pins = if back && !state.pins.nginx.is_empty() { state.pins.clone() } else { settings.host.pins.clone() };
    // The ones that stay read the new files first, so that no request goes to the wrong server in between.
    reload(ctl)?;
    others_up(ctl, &settings, state, slot, &pins, infra)?;
    state.pins = pins;
    ctl.save(state)
}

fn undo(ctl: &Ctl, state: &State, infra: bool) -> Result<()> {
    let old = state.run.as_ref().and_then(|run| run.from);
    if let (true, Some(old), false) = (infra, old, state.pins.nginx.is_empty()) {
        others_up(ctl, &settings_of_before(ctl)?, state, old, &state.pins, true)?;
    }
    reload(ctl)
}

/// Starts nginx, cloudflared and Litestream with the Compose file of the release in `slot`.
pub fn others_up(ctl: &Ctl, settings: &Settings, state: &State, slot: Slot, pins: &Pins, again: bool) -> Result<()> {
    let release = state.slot(slot).ok_or_else(|| Trouble::new("It is not known what runs in this slot."))?;
    let compose = ctl.compose(settings, state, release, pins);
    // nginx waits for idle connections of the tunnel before it ends, longer than any answer. New customers wait with it,
    // so it gets ten seconds and not more.
    let mut args = vec!["up", "--detach", "--no-deps", "--wait", "--wait-timeout", "120", "--timeout", "10"];
    if !again {
        args.push("--no-recreate");
    }
    args.extend(["edge-proxy", "ops-proxy", "cloudflared"]);
    if continuous::may_run(ctl, settings)? {
        args.push("litestream");
    }
    ctl.docker.compose(&compose, &args, Duration::from_mins(10)).map(|_| ())
}

fn missing(ctl: &Ctl) -> Result<Vec<&'static str>> {
    let here = ctl.docker.containers()?;
    let runs = |name: &&str| here.iter().any(|c| c.service == **name && c.running());
    Ok(["edge-proxy", "ops-proxy", "cloudflared"].into_iter().filter(|name| !runs(name)).collect())
}

/// Tests the files in both containers, then lets both read them. A reload keeps every connection and every answer.
pub fn reload(ctl: &Ctl) -> Result<()> {
    let here = ctl.docker.containers()?;
    let running: Vec<_> =
        here.iter().filter(|c| matches!(c.service.as_str(), "edge-proxy" | "ops-proxy") && c.running()).collect();
    for (what, args) in [
        ("does not accept its files", &["nginx", "-t", "-q", "-c", NGINX_FILE][..]),
        ("did not read its files again", &["nginx", "-c", NGINX_FILE, "-s", "reload"][..]),
    ] {
        for container in &running {
            let output =
                ctl.docker.exec(&container.name, args, &std::collections::BTreeMap::new(), Duration::from_secs(30))?;
            if !output.ok() {
                return Err(Trouble::new(format!("{} {what}:\n    {}", container.service, output.tail())));
            }
        }
    }
    Ok(())
}

/// Whether an nginx worker from before the last switch still lives.
///
/// Such a worker finishes the answers it has. When one of them ends, its connection stays open for a while and may bring
/// one more request, and that goes where the worker always sent it: to the old server. So the old server must be there
/// until these workers are gone. `worker_shutdown_timeout` ends them after 16 minutes at the latest.
pub fn old_worker_left(ctl: &Ctl) -> Result<bool> {
    for service in ["edge-proxy", "ops-proxy"] {
        if let Some(container) = ctl.docker.container(service)?.filter(crate::docker::Container::running)
            && ctl.docker.programs(&container.name)?.iter().any(|line| line.contains("worker process is shutting down"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
