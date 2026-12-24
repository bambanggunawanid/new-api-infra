//! The files that come inside the image: Compose file, nginx, units, and this tool itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ctl::Ctl;
use crate::files::{Entry, Files, Own};
use crate::release::Release;
use crate::settings::Host;
use crate::state::State;
use crate::trouble::{Result, Trouble};

/// Pulls the image and unpacks `/kit` and `/blancectl` into `releases/<digest>/`.
pub fn fetch(ctl: &Ctl, state: &State) -> Result<()> {
    let run = state.run.as_ref().ok_or_else(|| Trouble::new("There is no deploy."))?;
    let release = &run.release;
    let settings = ctl.settings()?;
    let image = ctl.image(&settings, release);
    if !ctl.docker.has_image(&image)? {
        ctl.docker.pull(&image).map_err(|error| {
            error.next("If the image is private: sudo docker login ghcr.io, with a token that may only read packages")
        })?;
    }
    if run.infra || run.from.is_none() {
        fetch_others(ctl, &settings.host)?;
    }
    unpack(ctl, &image, release)
}

/// Pulls the images of nginx, cloudflared and Litestream that are not here yet, and returns all of their names.
pub fn fetch_others(ctl: &Ctl, host: &Host) -> Result<Vec<String>> {
    let mut wanted = vec![
        ("NGINX_PIN", format!("nginx:{}", host.pins.nginx)),
        ("CLOUDFLARED_PIN", format!("cloudflare/cloudflared:{}", host.pins.cloudflared)),
    ];
    if host.replica {
        wanted.push(("LITESTREAM_PIN", format!("litestream/litestream:{}", host.pins.litestream)));
    }
    for (name, image) in &wanted {
        if !ctl.docker.has_image(image)? {
            ctl.docker.pull(image).map_err(|error| {
                Trouble::new(format!("{image} cannot be fetched: {}", error.what))
                    .next(format!("Compare {name} in /opt/blance/.env with the list of versions at hub.docker.com"))
            })?;
        }
    }
    Ok(wanted.into_iter().map(|(_, image)| image).collect())
}

fn unpack(ctl: &Ctl, image: &str, release: &Release) -> Result<()> {
    let folder = ctl.layout.release(&release.digest);
    let files = &*ctl.files;
    if files.exists(&folder.join("kit/compose/compose.yml")) && files.exists(&folder.join("blancectl")) {
        return Ok(());
    }
    files.folder(&folder, Own::FOLDER)?;
    let tar = folder.join("unpack.tar");
    for (inside, name) in [("/kit", "kit"), ("/blancectl", "blancectl")] {
        let part = folder.join(format!("{name}.part"));
        files.remove(&part)?;
        ctl.docker.copy_out(image, inside, &tar)?;
        files.unpack(&tar, &part)?;
        files.remove(&folder.join(name))?;
        files.rename(&part.join(name), &folder.join(name))?;
        files.remove(&part)?;
    }
    files.remove(&tar)?;
    if files.exists(&folder.join("kit/compose/compose.yml")) {
        Ok(())
    } else {
        Err(Trouble::new("The image has no /kit/compose/compose.yml. It is not one of our releases."))
    }
}

/// All files that nginx and Litestream read, by their place below `compose/`.
pub type Tree = BTreeMap<PathBuf, Vec<u8>>;

/// Reads `compose/` of a kit or of the machine. `live/` belongs to this tool and is left out.
pub fn tree(files: &dyn Files, root: &Path) -> Result<Tree> {
    let mut found = Tree::new();
    let mut open = vec![PathBuf::new()];
    while let Some(folder) = open.pop() {
        for entry in files.list(&root.join(&folder))? {
            let place = folder.join(&entry.name);
            if entry.meta.folder {
                if entry.name != "live" && place.components().count() < 6 {
                    open.push(place);
                }
            } else if !entry.name.starts_with('.')
                && let Some(bytes) = files.read(&entry.path)?
            {
                found.insert(place, bytes);
            }
        }
    }
    Ok(found)
}

/// Makes `compose/` equal to the tree: writes what differs, removes what is not in it.
pub fn put(files: &dyn Files, root: &Path, tree: &Tree) -> Result<()> {
    let now = self::tree(files, root)?;
    for (place, bytes) in tree {
        if now.get(place) == Some(bytes) {
            continue;
        }
        let path = root.join(place);
        if let Some(folder) = path.parent() {
            files.folder(folder, Own::FOLDER)?;
        }
        files.write(&path, bytes, Own::PLAIN)?;
    }
    for place in now.keys().filter(|place| !tree.contains_key(*place)) {
        files.remove(&root.join(place))?;
    }
    Ok(())
}

/// Brings the machine's own copy of everything else in line with the live release: this tool, scripts, units, Makefile,
/// runbook. Settings and what runs are not touched. A folder that cannot be written here is only a remark: the unit of
/// `watch` may write below /opt/blance and nowhere else, and the next command of a person makes up for it.
pub fn install(ctl: &Ctl, release: &Release) -> Result<()> {
    let files = &*ctl.files;
    let folder = ctl.layout.release(&release.digest);
    for (from, to) in plain_files(files, &folder.join("kit"))? {
        let to = ctl.layout.path(to);
        if files.read(&to)? != files.read(&from.path)? {
            if let Some(parent) = to.parent() {
                files.folder(parent, Own::FOLDER)?;
            }
            let bytes = files.read(&from.path)?.unwrap_or_default();
            files.write(&to, &bytes, Own::new(0, 0, if from.meta.own.mode & 0o100 == 0 { 0o644 } else { 0o755 }))?;
        }
    }
    let Some(new) = files.read(&folder.join("blancectl"))? else { return Ok(()) };
    if files.read(&ctl.layout.own_program)?.as_ref() != Some(&new) {
        // The running program keeps its own copy until it ends.
        match files.write(&ctl.layout.own_program, &new, Own::new(0, 0, 0o755)) {
            Ok(()) => ctl.line("  blancectl itself is now the one of this release."),
            Err(error) => ctl.line(format!("  blancectl was not renewed: {error}")),
        }
    }
    Ok(())
}

/// Everything of the kit but `compose/`, which [`super::route`] puts in place together with the switch.
fn plain_files(files: &dyn Files, kit: &Path) -> Result<Vec<(Entry, PathBuf)>> {
    let mut found = Vec::new();
    for entry in files.list(kit)? {
        if !entry.meta.folder {
            found.push((entry.clone(), PathBuf::from(&entry.name)));
        } else if matches!(entry.name.as_str(), "host" | "systemd" | "docs") {
            let inner = files.list(&entry.path)?.into_iter().filter(|e| !e.meta.folder);
            found.extend(inner.map(|e| (e.clone(), Path::new(&entry.name).join(&e.name))));
        }
    }
    Ok(found)
}

/// Removes releases that nobody can go back to. Best effort: a full list of images is no reason to fail a deploy.
pub fn prune(ctl: &Ctl, state: &State) {
    let folder = ctl.layout.path("releases");
    let keep = |hex: &str| {
        let slots = [state.blue.as_ref(), state.green.as_ref()];
        state.releases.iter().chain(slots.into_iter().flatten()).any(|r| r.digest.ends_with(hex))
    };
    for entry in ctl.files.list(&folder).unwrap_or_default() {
        if entry.name.len() == 64 && !keep(&entry.name) {
            if let Ok(settings) = ctl.settings() {
                let _ = ctl.docker.remove_image(&format!("{}@sha256:{}", settings.host.image, entry.name));
            }
            let _ = ctl.files.remove(&entry.path);
        }
    }
}
