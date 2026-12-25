use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The two places a server can run in. One of them is live, the other is free or finishes its last requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Blue,
    Green,
}

impl Slot {
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Blue => Self::Green,
            Self::Green => Self::Blue,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Green => "green",
        }
    }

    /// The Compose service.
    pub const fn service(self) -> &'static str {
        match self {
            Self::Blue => "core-blue",
            Self::Green => "core-green",
        }
    }
}

/// User and group ids that own what the containers read and write.
pub const CORE_UID: u32 = 10_001;
pub const BOT_UID: u32 = 10_002;
pub const NGINX_UID: u32 = 101;

/// Where everything is: folders on the machine, names and addresses of the containers.
///
/// [`Layout::default`] is the real machine. Tests make their own, so that they never touch it.
#[derive(Clone, Debug)]
pub struct Layout {
    pub root: PathBuf,
    /// Compose project, also the prefix of container names.
    pub project: String,
    /// First two numbers of all container addresses: `172.30`.
    pub net: String,
    /// Where this program is installed.
    pub own_program: PathBuf,
    /// Folder of the systemd units.
    pub units: PathBuf,
    /// The operator door on this machine.
    pub ops_port: u16,
    /// Percent of the disk that must be free before a deploy.
    pub room: u64,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            root: PathBuf::from("/opt/blance"),
            project: "blance".to_owned(),
            net: "172.30".to_owned(),
            own_program: PathBuf::from("/usr/local/sbin/blancectl"),
            units: PathBuf::from("/etc/systemd/system"),
            ops_port: 8082,
            room: 15,
        }
    }
}

impl Layout {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), ..Self::default() }
    }

    pub fn path(&self, below: impl AsRef<Path>) -> PathBuf {
        self.root.join(below)
    }

    pub fn env(&self) -> PathBuf {
        self.path(".env")
    }

    pub fn state(&self) -> PathBuf {
        self.path("state.json")
    }

    pub fn compose(&self) -> PathBuf {
        self.path("compose")
    }

    pub fn core_env(&self) -> PathBuf {
        self.path("secrets/core.env")
    }

    pub fn bot_env(&self) -> PathBuf {
        self.path("secrets/bot.env")
    }

    /// The whole settings file as it was at the last deploy that worked.
    pub fn good_env(&self) -> PathBuf {
        self.path("secrets/env.good")
    }

    pub fn data(&self) -> PathBuf {
        self.path("data")
    }

    pub fn database(&self) -> PathBuf {
        self.path("data/blance.db")
    }

    pub fn journal(&self) -> PathBuf {
        self.path("journal")
    }

    pub fn backups(&self) -> PathBuf {
        self.path("backup")
    }

    /// The folder of one release, named after the 64 characters of its digest.
    pub fn release(&self, digest: &str) -> PathBuf {
        self.path("releases").join(digest.trim_start_matches("sha256:"))
    }

    /// `edge` or `ops`: the file that names the live slot.
    pub fn upstream(&self, door: &str) -> PathBuf {
        self.compose().join(door).join("live/upstream.conf")
    }

    /// While this file exists nginx answers for maintenance.
    pub fn maintenance(&self, door: &str) -> PathBuf {
        self.compose().join(door).join("live/maintenance")
    }

    /// `edge` or `ops`: the folder with the dated access logs.
    pub fn logs(&self, door: &str) -> PathBuf {
        self.path("logs").join(door)
    }

    pub fn app_address(&self, slot: Slot) -> String {
        format!("{}.2.{}", self.net, last(slot))
    }

    pub fn ops_address(&self, slot: Slot) -> String {
        format!("{}.3.{}", self.net, last(slot))
    }

    /// The Compose network with this short name.
    pub fn network(&self, name: &str) -> String {
        format!("{}_{name}", self.project)
    }
}

const fn last(slot: Slot) -> u8 {
    match slot {
        Slot::Blue => 11,
        Slot::Green => 12,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PAR-346
    #[test]
    fn the_real_machine_has_the_agreed_places() {
        let layout = Layout::default();
        assert_eq!(layout.upstream("edge"), Path::new("/opt/blance/compose/edge/live/upstream.conf"));
        assert_eq!(layout.app_address(Slot::Blue), "172.30.2.11");
        assert_eq!(layout.app_address(Slot::Green), "172.30.2.12");
        assert_eq!(layout.ops_address(Slot::Green), "172.30.3.12");
        assert_eq!(layout.release("sha256:ab"), Path::new("/opt/blance/releases/ab"));
        assert_eq!(layout.network("tunnel"), "blance_tunnel");
        assert_eq!(Slot::Blue.other().other(), Slot::Blue);
    }
}
