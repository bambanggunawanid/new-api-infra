//! The small commands of every day: start, stop, look, and the folders they need.

use std::time::Duration;

use blance_common::Secret;
use serde_json::Value;

use crate::backup::{self, continuous};
use crate::ctl::{Ctl, Settings};
use crate::deploy::{check, drive, kit, route};
use crate::docker::Compose;
use crate::files::{Own, size};
use crate::guard;
use crate::layout::{CORE_UID, NGINX_UID, Slot};
use crate::lock::Lock;
use crate::process::Call;
use crate::release::registry::login_user;
use crate::settings::names::To;
use crate::state::State;
use crate::time::{long, shown};
use crate::trouble::{Result, Trouble};
use crate::verify::doors;

const OTHERS: [&str; 5] = ["edge-proxy", "ops-proxy", "cloudflared", "litestream", "bot"];

/// The folders below `/opt/blance`, with their owners.
pub fn folders(ctl: &Ctl) -> Result<()> {
    let server = Own::new(CORE_UID, CORE_UID, 0o750);
    let nginx = Own::new(NGINX_UID, NGINX_UID, 0o750);
    let files = &*ctl.files;
    files.folder(&ctl.layout.root, Own::FOLDER)?;
    for (name, own) in [
        ("compose", Own::FOLDER),
        ("releases", Own::FOLDER),
        ("logs", Own::FOLDER),
        ("backup", Own::PRIVATE_FOLDER),
        ("secrets", Own::PRIVATE_FOLDER),
        ("data", server),
        ("journal", server),
        ("litestream", server),
        ("logs/edge", nginx),
        ("logs/ops", nginx),
    ] {
        files.folder(&ctl.layout.path(name), own)?;
    }
    let begun = ctl.layout.path(".begun");
    if files.exists(&begun) { Ok(()) } else { files.write(&begun, b"", Own::PLAIN) }
}

/// `blancectl init`: is everything there for the first deploy? Safe to repeat.
pub fn init(ctl: &Ctl) -> Result<()> {
    ctl.line("Checking this machine. Nothing is started.");
    let _lock = Lock::take(ctl, "init")?;
    let version = ctl.run.must(&Call::new("docker").args(["compose", "version", "--short"]))?.text();
    ctl.line(format!("  Docker Compose {version}"));
    folders(ctl)?;
    ctl.line(format!("  Folders below {}", ctl.layout.root.display()));
    let settings = ctl.settings()?;
    for (path, own) in guard::loose(ctl) {
        ctl.files.own(&path, own)?;
        ctl.line(format!("  {} was open to others. Now it is not.", path.display()));
    }
    ctl.line("  .env is complete");
    check::disk(ctl)?;
    for image in kit::fetch_others(ctl, &settings.host)? {
        ctl.line(format!("  {image}"));
    }
    units(ctl)?;
    match guard::firewall(ctl) {
        Ok(()) => ctl.line("  The firewall rules are in place"),
        Err(error) => ctl.line(format!("  Warning: {error}")),
    }
    let registry = settings.host.image.split('/').next().unwrap_or_default();
    let config = ctl.files.text(&ctl.docker_config)?.unwrap_or_default();
    match login_user(&config, registry) {
        Some(user) => ctl.line(format!("  Signed in to {registry} as {user}")),
        None => ctl.line(format!("  Not signed in to {registry}: fine while the image is public")),
    }
    for warning in crate::settings::check(&settings.env).warnings {
        ctl.line(format!("  Warning: {warning}"));
    }
    ctl.line(match ctl.state()?.live {
        Some(_) => "All is there. Next: blancectl status",
        None => "All is there. Next: blancectl deploy sha256:… (the image workflow prints the digest)",
    });
    Ok(())
}

/// Installs the systemd units that differ, and switches the timers on.
fn units(ctl: &Ctl) -> Result<()> {
    let mut changed = false;
    for unit in ctl.files.list(&ctl.layout.path("systemd"))?.iter().filter(|e| !e.meta.folder) {
        let bytes = ctl.files.read(&unit.path)?.unwrap_or_default();
        let target = ctl.layout.units.join(&unit.name);
        if ctl.files.read(&target)?.as_ref() != Some(&bytes) {
            ctl.files.write(&target, &bytes, Own::PLAIN)?;
            ctl.line(format!("  installed {}", unit.name));
            changed = true;
        }
    }
    if changed {
        ctl.run.must(&Call::new("systemctl").arg("daemon-reload"))?;
        let timers = ["enable", "--now", "blance-backup.timer", "blance-watch.timer", "blance-drill.timer"];
        ctl.run.must(&Call::new("systemctl").args(timers))?;
    }
    Ok(())
}

/// The live slot, or what to do when there is none.
fn live(state: &State) -> Result<Slot> {
    state.live.ok_or_else(|| Trouble::new("Nothing was deployed here yet.").next("blancectl deploy sha256:…"))
}

fn live_compose(ctl: &Ctl, state: &State, settings: &Settings) -> Result<Compose> {
    live(state)?;
    let release = state.live_release().ok_or_else(|| Trouble::new("It is not known which release is live."))?;
    Ok(ctl.compose(settings, state, release, &settings.host.pins))
}

/// `blancectl up`: ends what was interrupted, then starts whatever does not run. What runs is left alone.
pub fn up(ctl: &Ctl) -> Result<()> {
    let _lock = Lock::take(ctl, "up")?;
    let state = drive::settle(ctl)?;
    let slot = live(&state)?;
    ctl.line("Starting what does not run. What runs is left alone.");
    folders(ctl)?;
    let settings = ctl.settings_or_good()?;
    let compose = live_compose(ctl, &state, &settings)?;
    // Before the first container starts: nginx must find its files and the right server.
    if !ctl.files.exists(&ctl.layout.upstream("edge")) {
        return Err(Trouble::new("The files of nginx are missing.").next("blancectl deploy --same --infra"));
    }
    continuous::before_server(ctl)?;
    let args = [
        "up",
        "--detach",
        "--no-deps",
        "--pull",
        "never",
        "--no-recreate",
        "--wait",
        "--wait-timeout",
        "120",
        slot.service(),
    ];
    ctl.docker.compose(&compose, &args, Duration::from_mins(4))?;
    route::others_up(ctl, &settings, &state, slot, &settings.host.pins, false)?;
    if settings.host.bot {
        let args = ["up", "--detach", "--no-deps", "--pull", "never", "--no-recreate", "bot"];
        ctl.docker.compose(&compose, &args, Duration::from_mins(2))?;
    }
    // Running is not enough: without Docker's firewall rules nginx cannot reach the server.
    doors::reaches_server(ctl, &settings.host)?;
    ctl.line("Everything runs. Next: blancectl verify");
    continuous::remind(ctl);
    Ok(())
}

/// `blancectl down`
pub fn down(ctl: &Ctl) -> Result<()> {
    let _lock = Lock::take(ctl, "down")?;
    let state = drive::settle(ctl)?;
    ctl.line("Stopping everything. Customers get no answer until blancectl up. Data, copies and logs stay.");
    ctl.line("  Running answers have 30 seconds to finish.");
    let compose = live_compose(ctl, &state, &ctl.settings_or_good()?)?;
    ctl.docker.compose(&compose, &["down", "--timeout", "30"], Duration::from_mins(5))?;
    ctl.line("Stopped. Next: blancectl up");
    Ok(())
}

/// `blancectl restart <service>`, for everything but the server. `new_copy`: Litestream may put this database in the place
/// of the one that is in the bucket.
pub fn restart(ctl: &Ctl, service: &str, new_copy: bool) -> Result<()> {
    if new_copy && service != "litestream" {
        return Err(Trouble::new("--new-copy is only for Litestream.").next("blancectl restart litestream --new-copy"));
    }
    if matches!(service, "core" | "core-blue" | "core-green" | "server") {
        return Err(Trouble::new("The server is not restarted in place: that would cut running answers.")
            .next("blancectl deploy --same starts it again without a failed request"));
    }
    if !OTHERS.contains(&service) {
        return Err(
            Trouble::new(format!("There is no service \"{service}\".")).next(format!("One of: {}", OTHERS.join(", ")))
        );
    }
    let _lock = Lock::take(ctl, &format!("restart {service}"))?;
    let state = drive::settle(ctl)?;
    let settings = ctl.settings_or_good()?;
    if service == "litestream" {
        if let Some(why) = continuous::waits(ctl, &settings)?.filter(|_| !new_copy) {
            return Err(why);
        }
        continuous::claim(ctl, &settings)?;
    }
    let compose = live_compose(ctl, &state, &settings)?;
    ctl.line(format!("Restarting {service}."));
    if matches!(service, "edge-proxy" | "cloudflared") {
        ctl.line("  Customers get no answer for about 10 seconds, and answers that run longer are cut.");
    }
    let mut args = vec!["up", "--detach", "--no-deps", "--pull", "never", "--force-recreate", "--timeout", "10"];
    if service != "bot" {
        args.extend(["--wait", "--wait-timeout", "120"]);
    }
    args.push(service);
    let Err(error) = ctl.docker.compose(&compose, &args, Duration::from_mins(4)) else {
        let to = match service {
            "cloudflared" => Some(To::Tunnel),
            "litestream" => Some(To::Litestream),
            _ => None,
        };
        if let Some(to) = to {
            crate::settings::accept_for(&*ctl.files, &ctl.layout, &settings.env, to)?;
        }
        ctl.line("Done.");
        return Ok(());
    };
    // A new token of the tunnel, for example, that is not a right one.
    let Some((env, host)) = crate::settings::good(&*ctl.files, &ctl.layout) else { return Err(error) };
    ctl.line(format!("  failed: {}", error.what));
    ctl.line("  Starting it with the settings of the last good deploy.");
    let compose = live_compose(ctl, &state, &Settings { env, host })?;
    ctl.docker.compose(&compose, &args, Duration::from_mins(4))?;
    Err(Trouble::new(format!("{service} does not run with the settings of now. It runs with those of before."))
        .next(format!("blancectl logs {service} and blancectl env check, then repair /opt/blance/.env")))
}

/// `blancectl ps`
pub fn ps(ctl: &Ctl) -> Result<()> {
    let now = ctl.time.now();
    let containers = ctl.docker.containers()?;
    if containers.is_empty() {
        ctl.line("No container is here.");
    }
    for c in containers {
        let health = if c.health.is_empty() { String::new() } else { format!(", {}", c.health) };
        let since = c.started.map(|at| format!("since {} ({})", shown(at), long(now.since(at)))).unwrap_or_default();
        let restarts = if c.restarts > 0 { format!(", started again {} times", c.restarts) } else { String::new() };
        ctl.line(format!("  {:<12} {}{health}{restarts}  {since}", c.service, c.status));
    }
    Ok(())
}

/// `blancectl logs [service]`
pub fn logs(ctl: &Ctl, service: Option<&str>, follow: bool, lines: u32) -> Result<i32> {
    let core = live(&ctl.state()?)?.service();
    let lines = lines.to_string();
    // Without the Compose file, because that needs settings, and logs are read when something is wrong with them.
    let project = ["compose", "--project-name", &ctl.layout.project, "--env-file", "/dev/null"];
    let mut call = Call::new("docker").args(project).args(["logs", "--tail", &lines]);
    if follow {
        call = call.arg("--follow");
    }
    ctl.run.attach(&call.args(service.map(|s| if matches!(s, "core" | "server") { core } else { s })))
}

/// `blancectl status`: the whole machine on one screen.
pub fn status(ctl: &Ctl) -> Result<()> {
    let state = ctl.state()?;
    let now = ctl.time.now();
    match (state.live, state.live_release()) {
        (Some(slot), Some(release)) => {
            ctl.line(format!("Live: {}, version {}, slot {}", release.short(), or_dash(&release.version), slot.name()));
        }
        _ => ctl.line("Live: nothing was deployed yet"),
    }
    if let Some(run) = &state.run {
        let by = if Lock::is_taken(&ctl.layout) { "" } else { ", interrupted: blancectl up ends it" };
        ctl.line(format!(
            "Deploy of {}: {} since {}{by}",
            run.release.short(),
            run.step.doing(),
            long(now.since(run.since))
        ));
    }
    if state.restore.is_some() {
        ctl.line("A restore has not ended: blancectl up ends it");
    }
    if let Some(draining) = &state.draining {
        ctl.line(format!(
            "The server {} finishes its last answers, since {}",
            draining.slot.name(),
            long(now.since(draining.since))
        ));
    }
    if let Some(last) = &state.last {
        ctl.line(format!("Last deploy, {}: {}", shown(last.at), last.text));
    }
    if ctl.files.exists(&ctl.layout.maintenance("edge")) {
        ctl.line("MAINTENANCE IS ON: customers get no answer. blancectl maintenance off");
    }
    ctl.line("Containers:");
    ps(ctl)?;
    match backup::newest(ctl)? {
        Some(copy) => ctl.line(format!(
            "Newest copy: {} ago, {}, {}",
            long(now.since(copy.meta.modified)),
            size(copy.meta.size),
            copy.path.display()
        )),
        None => ctl.line("Newest copy: none. blancectl backup"),
    }
    let space = ctl.files.space(&ctl.layout.root)?;
    ctl.line(format!("Disk: {} of {} free", size(space.free), size(space.total)));
    if ctl.files.exists("/var/run/reboot-required".as_ref()) {
        ctl.line("A security update waits for a restart. At a quiet hour: sudo reboot");
    }
    Ok(())
}

fn or_dash(text: &str) -> &str {
    if text.is_empty() { "-" } else { text }
}

/// `blancectl pins`: what runs, and where `rollback` can go.
pub fn pins(ctl: &Ctl) -> Result<()> {
    let state = ctl.state()?;
    let live = state.live_release().map(|r| r.digest.clone()).unwrap_or_default();
    ctl.line("Our releases, newest use first:");
    for release in &state.releases {
        let mark = if release.digest == live { "live" } else { "    " };
        ctl.line(format!("  {mark}  {:>5}  {:<8} {}", release.sequence, or_dash(&release.version), release.digest));
    }
    if state.releases.is_empty() {
        ctl.line("  none");
    }
    if let Some(previous) = state.previous() {
        ctl.line(format!("  blancectl rollback goes to {}", previous.short()));
    }
    ctl.line("Other images that run:");
    for c in ctl.docker.containers()?.iter().filter(|c| !c.service.starts_with("core-")) {
        ctl.line(format!("  {:<12} {}", c.service, c.image));
    }
    ctl.line("To change one: the *_PIN lines in /opt/blance/.env, then blancectl deploy --infra");
    Ok(())
}

/// `blancectl maintenance on|off`
pub fn maintenance(ctl: &Ctl, on: bool) -> Result<()> {
    backup::restore::maintenance(ctl, on)?;
    ctl.line(if on {
        "Maintenance is on: website and API say so with status 503. Running answers go on. Next: blancectl maintenance off"
    } else {
        "Maintenance is off: customers are served again."
    });
    Ok(())
}

/// `blancectl ops-url`
pub fn ops_url(ctl: &Ctl) -> Result<()> {
    let call = Call::new("tailscale").args(["status", "--json"]).within(Duration::from_secs(20));
    let json: Value = serde_json::from_slice(&ctl.run.must(&call)?.out).unwrap_or_default();
    let name = json.pointer("/Self/DNSName").and_then(Value::as_str).unwrap_or_default().trim_end_matches('.');
    if name.is_empty() {
        return Err(Trouble::new("This machine is in no tailnet.").next("sudo tailscale up"));
    }
    ctl.line(format!("https://{name}:8443/"));
    let call = Call::new("tailscale").args(["serve", "status"]).within(Duration::from_secs(20));
    if !ctl.run.run(&call).is_ok_and(|output| output.text().contains(":8443")) {
        ctl.line(format!(
            "  It is not served yet. Next: sudo tailscale serve --bg --https=8443 http://127.0.0.1:{}",
            ctl.layout.ops_port
        ));
    }
    Ok(())
}

/// `blancectl env check`. `Ok(false)` when something is wrong.
pub fn env_check(ctl: &Ctl) -> Result<bool> {
    let env = crate::settings::read(&*ctl.files, &ctl.layout)?;
    let mut report = crate::settings::check(&env);
    if let (Some(host), Some(release)) = (report.host.take(), ctl.state()?.live_release()) {
        // The server knows more about its own settings than this tool.
        let settings = Settings { env, host };
        if let Err(error) = check::server_accepts(ctl, &settings, &ctl.image(&settings, release)) {
            ctl.line(format!("  wrong    {}", error.what));
            ctl.line("Repair what is wrong: sudoedit /opt/blance/.env");
            return Ok(false);
        }
    }
    for problem in &report.problems {
        ctl.line(format!("  wrong    {problem}"));
    }
    for warning in &report.warnings {
        ctl.line(format!("  warning  {warning}"));
    }
    let readable = ctl.files.meta(&ctl.layout.env())?.is_some_and(|m| m.own.mode & 0o077 != 0);
    if readable {
        ctl.line("  wrong    other users can read this file: sudo chmod 400 /opt/blance/.env");
    }
    let good = report.problems.is_empty() && !readable;
    ctl.line(if good {
        "The settings are complete. They come into force with: blancectl deploy --same"
    } else {
        "Repair what is wrong: sudoedit /opt/blance/.env"
    });
    Ok(good)
}

/// `blancectl env new-backup-key`: shows a pair once and stores nothing.
pub fn new_backup_key(ctl: &Ctl) {
    let (private, public) = backup::key::new_pair();
    ctl.line("Write this private key on paper, and keep the paper away from this machine. It is shown only now:");
    ctl.line(format!("\n  {}\n", private.expose()));
    ctl.line("Put this public key into /opt/blance/.env:");
    ctl.line(format!("\n  BACKUP_AGE_RECIPIENT={public}\n"));
    ctl.line(
        "Then: blancectl env confirm-backup-key, blancectl backup, and clear this screen with: clear && history -c",
    );
}

/// `blancectl env confirm-backup-key`: the owner types the key from the paper; only its public half is remembered.
pub fn confirm_backup_key(ctl: &Ctl) -> Result<()> {
    let settings = ctl.settings()?;
    let typed = ctl
        .say
        .ask("Type the private backup key from the paper (AGE-SECRET-KEY-1…). It is not stored:")
        .map(Secret::new)
        .ok_or_else(|| Trouble::new("Nothing was typed.").next("Run this in a terminal"))?;
    let key = backup::key::Private::parse(&typed)?;
    if key.public != settings.host.backup_key {
        return Err(Trouble::new(
            "This key does not belong to BACKUP_AGE_RECIPIENT in .env. Copies made now could not be opened with it.",
        )
        .next("Look at the paper again, or make a new pair: blancectl env new-backup-key"));
    }
    let _lock = Lock::take(ctl, "confirm the backup key")?;
    let mut state = ctl.state()?;
    state.paper_backup_key = Some(key.public);
    ctl.save(&state)?;
    ctl.line("Right. The paper opens the copies that are made now.");
    Ok(())
}

/// `blancectl env confirm-master-key`: the server compares the paper copy itself.
pub fn confirm_master_key(ctl: &Ctl) -> Result<i32> {
    let code = server(ctl, &["keys".to_owned(), "confirm-copy".to_owned()])?;
    if code == 0 {
        // The mark of bootstrap: it need not show the key again.
        ctl.files.remove(&ctl.layout.path("secrets/master-key-not-on-paper"))?;
    }
    Ok(code)
}

/// `blancectl server <args>`: a command of the live server, with this terminal.
pub fn server(ctl: &Ctl, args: &[String]) -> Result<i32> {
    let slot = live(&ctl.state()?)?;
    let container = ctl
        .docker
        .container(slot.service())?
        .filter(crate::docker::Container::running)
        .ok_or_else(|| Trouble::new("The server does not run.").next("blancectl up"))?;
    // Without a terminal Docker refuses "-t".
    let terminal = if ctl.say.watched() { "-it" } else { "-i" };
    let call =
        Call::new("docker").args(["exec", terminal, &container.name, "/blance-server"]).args(args.iter().cloned());
    ctl.run.attach(&call)
}

/// The targets of the old Makefile, and what took their place.
const OLD: &[(&str, &str)] = &[
    ("backup-before-deploy", "Every deploy makes a copy by itself. A copy now: blancectl backup"),
    ("pin-tag", "Nothing to do: a release is one digest, and blancectl deploy remembers it. See: blancectl pins"),
    (
        "prepin",
        "Write the new version with its digest into the *_PIN line of /opt/blance/.env, then: blancectl deploy --infra",
    ),
    (
        "upgrade",
        "Our program: blancectl deploy sha256:… Others: change the *_PIN line in .env, then blancectl deploy --infra",
    ),
    ("rollback-config", "Files and program are one release now: blancectl rollback"),
    ("reload-edge", "Nothing to do: a deploy lets nginx read its files again. By hand: blancectl restart edge-proxy"),
    (
        "rotate-session-secret",
        "blancectl server keys rotate; for the master key: blancectl server keys rewrap. Runbook, rotations",
    ),
    ("billing-logs", "blancectl logs core"),
    ("billing-test", "Payments are part of the server: cargo nextest run -p blance-pay"),
    ("lint", "deploy/check.sh in the repository"),
];

/// `blancectl run-as-help <old name>`
pub fn old_name(ctl: &Ctl, name: &str) -> Result<()> {
    match OLD.iter().find(|(old, _)| *old == name) {
        Some((_, new)) => {
            ctl.line(format!("\"{name}\" does not exist any more. {new}"));
            Ok(())
        }
        None => Err(Trouble::new(format!("\"{name}\" was never a command.")).next("blancectl help")),
    }
}
