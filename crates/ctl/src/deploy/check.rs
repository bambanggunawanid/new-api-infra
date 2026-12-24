//! What is checked before anything is started.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use super::{kit, route};
use crate::ctl::{Ctl, Settings};
use crate::docker::{Compose, Once};
use crate::files::{Own, size};
use crate::layout::{CORE_UID, NGINX_UID, Slot};
use crate::release::registry::Registry;
use crate::release::{FILE, Release, SIGNATURE, open};
use crate::settings::names::To;
use crate::state::State;
use crate::trouble::{Result, Trouble};

/// Containers that a deploy leaves alone unless `--infra` is given.
const OTHERS: [&str; 4] = ["edge-proxy", "ops-proxy", "cloudflared", "litestream"];

/// Room that must stay free: 15 % of the disk, and never less than 2 GB.
pub fn disk(ctl: &Ctl) -> Result<()> {
    let space = ctl.files.space(&ctl.layout.root)?;
    if space.free_percent() < ctl.layout.room || space.free < 2_000_000_000 {
        return Err(Trouble::new(format!("The disk has only {} free ({} %).", size(space.free), space.free_percent()))
            .next("docker image prune --all, or remove old files below /opt/blance/backup; then try again"));
    }
    Ok(())
}

/// Settings, disk, and the signature of the release.
pub fn release(ctl: &Ctl, state: &State) -> Result<Release> {
    let asked = &state.run.as_ref().ok_or_else(|| Trouble::new("There is no deploy."))?.release;
    let settings = ctl.settings()?;
    disk(ctl)?;
    let folder = ctl.layout.release(&asked.digest);
    let key = &settings.host.release_key;
    // Known here: no network is needed, so a registry that is down cannot stop the way back.
    if let (Some(file), Some(signature)) =
        (ctl.files.read(&folder.join(FILE))?, ctl.files.text(&folder.join(SIGNATURE))?)
    {
        return open(&file, &signature, key);
    }
    let config = ctl.files.text(&ctl.docker_config)?;
    let signed = Registry::new(&*ctl.http, &settings.host.image, config.as_deref(), key)?.find(&asked.digest)?;
    ctl.files.folder(&folder, Own::FOLDER)?;
    ctl.files.write(&folder.join(SIGNATURE), signed.signature.as_bytes(), Own::PLAIN)?;
    ctl.files.write(&folder.join(FILE), &signed.file, Own::PLAIN)?;
    Ok(signed.release)
}

/// The new program accepts settings and database, Compose and nginx accept their files, nothing else would restart.
pub fn before_start(ctl: &Ctl, state: &State) -> Result<()> {
    let run = state.run.as_ref().ok_or_else(|| Trouble::new("There is no deploy."))?;
    let settings = ctl.settings()?;
    let image = ctl.image(&settings, &run.release);
    server_accepts(ctl, &settings, &image)?;
    let compose = ctl.compose(&settings, state, &run.release, &settings.host.pins);
    ctl.docker.compose(&compose, &["config", "--quiet"], Duration::from_mins(1))?;
    // First, because a new nginx is fetched only when it may start.
    if !run.infra && run.from.is_some() {
        nothing_else_restarts(ctl, &compose)?;
    }
    nginx_accepts(ctl, &settings, &ctl.kit(&run.release).join("compose"), run.to)
}

/// Asks a release what it thinks of the settings and of the database. Nothing is changed.
pub fn server_accepts(ctl: &Ctl, settings: &Settings, image: &str) -> Result<()> {
    let path = ctl.layout.path("secrets/core.env.next");
    ctl.files.folder(&ctl.layout.path("secrets"), Own::PRIVATE_FOLDER)?;
    let text = crate::settings::split(&settings.env, To::Core);
    ctl.files.write(&path, text.as_bytes(), Own::new(0, CORE_UID, 0o440))?;
    let result = ask_server(ctl, image, &path);
    ctl.files.remove(&path)?;
    result
}

fn ask_server(ctl: &Ctl, image: &str, core_env: &Path) -> Result<()> {
    let output = ctl.aside(image, &ctl.layout.data(), core_env, &["check-config"])?;
    if !output.ok() {
        return Err(Trouble::new(format!("The server does not accept the settings:\n    {}", output.tail()))
            .next("sudoedit /opt/blance/.env, then blancectl env check"));
    }
    if ctl.files.exists(&ctl.layout.database()) {
        let output = ctl.aside(image, &ctl.layout.data(), core_env, &["migrate", "--dry-run"])?;
        if !output.ok() {
            return Err(Trouble::new(format!("This version cannot work with the database:\n    {}", output.tail())));
        }
        if !output.text().is_empty() {
            ctl.line(format!("  {}", output.text().replace('\n', "\n  ")));
        }
    }
    Ok(())
}

/// Tests both nginx configurations in a container of its own, before the live one sees them.
fn nginx_accepts(ctl: &Ctl, settings: &Settings, compose: &Path, slot: Slot) -> Result<()> {
    let trial = ctl.layout.path("trial");
    ctl.files.remove(&trial)?;
    for door in ["edge", "ops"] {
        let folder = trial.join(door);
        kit::put(&*ctl.files, &folder, &kit::tree(&*ctl.files, &compose.join(door))?)?;
        ctl.files.folder(&folder.join("live"), Own::FOLDER)?;
        let upstream = route::upstream(&ctl.layout, door, slot);
        ctl.files.write(&folder.join("live/upstream.conf"), upstream.as_bytes(), Own::PLAIN)?;
        let output = ctl.docker.once(&Once {
            image: format!("nginx:{}", settings.host.pins.nginx),
            user: format!("{NGINX_UID}:{NGINX_UID}"),
            mounts: vec![(folder, "/etc/nginx/blance".to_owned(), true)],
            env: BTreeMap::new(),
            entrypoint: Some("nginx".to_owned()),
            args: ["-t", "-q", "-c", "/etc/nginx/blance/nginx.conf"].map(str::to_owned).to_vec(),
            limit: Duration::from_mins(1),
            ..Once::default()
        })?;
        if !output.ok() {
            return Err(Trouble::new(format!(
                "nginx does not accept the {door} configuration:\n    {}",
                output.tail()
            )));
        }
    }
    ctl.files.remove(&trial)
}

/// PAR-333: a deploy that would restart nginx or the tunnel cuts running answers, so it must be asked for.
fn nothing_else_restarts(ctl: &Ctl, compose: &Compose) -> Result<()> {
    let changed = changed(ctl, compose)?;
    if changed.is_empty() {
        return Ok(());
    }
    Err(Trouble::new(format!(
        "This release or the settings also change {}. Starting them again costs customers about 10 seconds and cuts longer answers.",
        changed.join(", ")
    ))
    .next("At a quiet hour: the same command with --infra"))
}

/// Services whose container was made from another configuration than the file would make now.
pub fn changed(ctl: &Ctl, compose: &Compose) -> Result<Vec<String>> {
    let text = ctl.docker.compose(compose, &["config", "--hash", "*"], Duration::from_mins(1))?.text();
    let wanted: BTreeMap<&str, &str> = text.lines().filter_map(|line| line.trim().split_once(' ')).collect();
    let here = ctl.docker.containers()?;
    Ok(here
        .iter()
        .filter(|c| OTHERS.contains(&c.service.as_str()))
        .filter(|c| wanted.get(c.service.as_str()).is_some_and(|hash| hash.trim() != c.config_hash))
        .map(|c| c.service.clone())
        .collect())
}
