use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::{Env, Secret};

use crate::docker::{Cli, Compose, Docker, Once};
use crate::files::{Disk, Files};
use crate::http::{Client, Http};
use crate::layout::{CORE_UID, Layout, Slot};
use crate::process::{Output, Runner, System};
use crate::release::Release;
use crate::say::{Say, Terminal};
use crate::settings::Host;
use crate::state::{Pins, State};
use crate::time::{RealTime, Time};
use crate::trouble::{Result, Trouble};

/// Everything a command works with. Tests replace the parts.
pub struct Ctl {
    pub layout: Layout,
    pub docker: Box<dyn Docker>,
    pub files: Box<dyn Files>,
    pub http: Box<dyn Http>,
    pub time: Box<dyn Time>,
    pub run: Box<dyn Runner>,
    pub say: Box<dyn Say>,
    /// Where `docker login` keeps its passwords.
    pub docker_config: PathBuf,
}

/// The settings, read and checked.
pub struct Settings {
    pub env: Env,
    pub host: Host,
}

impl Ctl {
    /// Works on this machine.
    pub fn real(layout: Layout) -> Result<Self> {
        Ok(Self {
            docker: Box::new(Cli { run: System, project: layout.project.clone() }),
            files: Box::new(Disk::default()),
            http: Box::new(Client::new()?),
            time: Box::new(RealTime),
            run: Box::new(System),
            say: Box::new(Terminal),
            docker_config: PathBuf::from("/root/.docker/config.json"),
            layout,
        })
    }

    pub fn line(&self, text: impl AsRef<str>) {
        self.say.line(text.as_ref());
    }

    pub fn state(&self) -> Result<State> {
        State::load(&*self.files, &self.layout)
    }

    pub fn save(&self, state: &State) -> Result<()> {
        state.save(&*self.files, &self.layout)
    }

    pub fn settings(&self) -> Result<Settings> {
        let (env, host) = crate::settings::load(&*self.files, &self.layout)?;
        Ok(Settings { env, host })
    }

    /// The settings, or those of the last deploy that worked when somebody left a mistake in the file. For work that must go
    /// on meanwhile: starting what stopped, copies, looking after the machine.
    pub fn settings_or_good(&self) -> Result<Settings> {
        let error = match self.settings() {
            Ok(settings) => return Ok(settings),
            Err(error) => error,
        };
        let (env, host) = crate::settings::good(&*self.files, &self.layout).ok_or_else(|| error.clone())?;
        self.line(format!("  Warning: {}", error.what));
        self.line("  Until that is repaired, the settings of the last good deploy are used.");
        Ok(Settings { env, host })
    }

    /// The Compose file of a release. The copy in `compose/` is only what nginx and people read.
    pub fn kit(&self, release: &Release) -> PathBuf {
        self.layout.release(&release.digest).join("kit")
    }

    /// Compose with the file of `release`, and the values it asks for.
    pub fn compose(&self, settings: &Settings, state: &State, release: &Release, pins: &Pins) -> Compose {
        let digest = |slot| state.slot(slot).map_or(release.digest.as_str(), |r| r.digest.as_str()).to_owned();
        let mut env: BTreeMap<String, String> = [
            ("BLANCE_DIR", self.layout.root.display().to_string()),
            ("TZ", "Asia/Jakarta".to_owned()),
            ("CORE_IMAGE", settings.host.image.clone()),
            ("CORE_BLUE_DIGEST", digest(Slot::Blue)),
            ("CORE_GREEN_DIGEST", digest(Slot::Green)),
            ("BOT_DIGEST", release.digest.clone()),
            ("NGINX_PIN", pins.nginx.clone()),
            ("CLOUDFLARED_PIN", pins.cloudflared.clone()),
            ("LITESTREAM_PIN", pins.litestream.clone()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        let mut read = settings.env.reader();
        for name in
            ["TUNNEL_TOKEN", "LITESTREAM_ACCESS_KEY_ID", "LITESTREAM_SECRET_ACCESS_KEY", "R2_ENDPOINT", "R2_BUCKET"]
        {
            if let Some(value) = read.maybe::<Secret<String>>(name) {
                env.insert(name.to_owned(), value.expose().clone());
            }
        }
        let mut profiles = Vec::new();
        if settings.host.replica {
            profiles.push("replica".to_owned());
        }
        if settings.host.bot {
            profiles.push("telegram".to_owned());
        }
        Compose {
            project: self.layout.project.clone(),
            folder: self.layout.compose(),
            file: self.kit(release).join("compose/compose.yml"),
            env,
            profiles,
        }
    }

    pub fn image(&self, settings: &Settings, release: &Release) -> String {
        format!("{}@{}", settings.host.image, release.digest)
    }

    /// Runs a command of the server inside the running container of a slot.
    pub fn server(&self, slot: Slot, args: &[&str], limit: Duration) -> Result<Output> {
        self.server_with(slot, args, &BTreeMap::new(), limit)
    }

    pub fn server_with(
        &self,
        slot: Slot,
        args: &[&str],
        env: &BTreeMap<String, String>,
        limit: Duration,
    ) -> Result<Output> {
        let container =
            self.docker.container(slot.service())?.filter(crate::docker::Container::running).ok_or_else(|| {
                Trouble::new(format!("The server {} is not running.", slot.name())).next("blancectl up")
            })?;
        let mut all = vec!["/blance-server"];
        all.extend_from_slice(args);
        self.docker.exec(&container.name, &all, env, limit)
    }

    /// Runs a command of the live release that needs only the database: in its server, or beside it when that one is not
    /// well. The release that repairs it needs its backup too.
    pub fn live(&self, state: &State, args: &[&str], limit: Duration) -> Result<Output> {
        let (Some(slot), Some(release)) = (state.live, state.live_release()) else {
            return Err(Trouble::new("Nothing runs here yet."));
        };
        if self.docker.container(slot.service())?.is_some_and(|container| container.healthy()) {
            return self.server(slot, args, limit);
        }
        let image = self.image(&self.settings_or_good()?, release);
        self.aside(&image, &self.layout.data(), &self.layout.core_env(), args)
    }

    /// Runs a command of the server in a container of its own, without a network. `data` becomes its `/data`.
    pub fn aside(&self, image: &str, data: &Path, core_env: &Path, args: &[&str]) -> Result<Output> {
        self.aside_with(image, data, &self.layout.journal(), core_env, args)
    }

    /// The same with another folder for the journal.
    pub fn aside_with(
        &self,
        image: &str,
        data: &Path,
        journal: &Path,
        core_env: &Path,
        args: &[&str],
    ) -> Result<Output> {
        let user = format!("{CORE_UID}:{CORE_UID}");
        self.docker.once(&Once {
            image: image.to_owned(),
            user,
            mounts: vec![
                (data.to_path_buf(), "/data".to_owned(), false),
                (journal.to_path_buf(), "/journal".to_owned(), false),
                (core_env.to_path_buf(), "/run/secrets/core.env".to_owned(), true),
            ],
            env: BTreeMap::from([("TZ".to_owned(), "Asia/Jakarta".to_owned())]),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            limit: Duration::from_mins(15),
            ..Once::default()
        })
    }

    /// Notes for the operator console: when a backup, a drill, a disk or the copy was last looked at. The server writes
    /// them, because only it opens the database. Not being able to is no reason to stop.
    pub fn record(&self, state: &State, name: &str, error: Option<&str>, facts: &serde_json::Value) {
        if let Err(error) = crate::notes::write(&*self.files, &self.layout, name, self.time.now(), error, facts) {
            self.line(format!("  {error}"));
        }
        let Some(slot) = state.live else { return };
        let facts = facts.to_string();
        let mut args = vec!["record", name, "--data", &facts];
        if let Some(error) = error {
            args.extend(["--error", error]);
        }
        match self.server(slot, &args, Duration::from_secs(20)) {
            Ok(output) if output.ok() => {}
            Ok(output) => self.line(format!("  The console was not told about \"{name}\": {}", output.tail())),
            Err(error) => self.line(format!("  The console was not told about \"{name}\": {error}")),
        }
    }
}
