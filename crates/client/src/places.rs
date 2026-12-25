//! Where our files are. The command line and the desktop app share the conversations, so both ask here.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// The folder below the system's place for settings and data.
const NAME: &str = "blance";
/// The app id, which names the folders on macOS. It never changes, or people would lose their conversations.
const APP_ID: &str = "com.blanceai.desktop";

/// The environment of the program, taken once. Tests give their own, so a developer's sign-in is never used.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Vars(BTreeMap<String, String>);

/// Only the names: values can be keys.
impl std::fmt::Debug for Vars {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Vars {
    /// What the system gave to this program. Names and values that are not text are left out.
    pub fn of_this_program() -> Self {
        Self(std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect())
    }

    pub fn from_pairs<K: Into<String>, V: Into<String>>(pairs: impl IntoIterator<Item = (K, V)>) -> Self {
        Self(pairs.into_iter().map(|(k, v)| (k.into(), v.into())).collect())
    }

    /// A variable that is set and not empty.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(|value| value.trim()).filter(|value| !value.is_empty())
    }

    /// The path in a variable. The XDG rules say that a relative one must be ignored.
    fn path(&self, name: &str) -> Option<PathBuf> {
        self.get(name).map(PathBuf::from).filter(|path| path.is_absolute())
    }

    /// The home folder.
    pub fn home(&self) -> Option<PathBuf> {
        self.path("HOME").or_else(|| self.path("USERPROFILE"))
    }
}

/// The kind of system, which decides about the places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Linux,
    Mac,
    Windows,
}

impl System {
    pub const fn this() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

/// The folders of our programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    /// `config.toml`, `credentials.json`, what `blance setup` remembers.
    pub config: PathBuf,
    /// Conversations and their files.
    pub data: PathBuf,
    /// Small notes that may be lost, such as the day of the last look for updates.
    pub state: PathBuf,
}

impl Places {
    /// The places for this environment. `None`: there is no home folder.
    pub fn find(vars: &Vars, system: System) -> Option<Self> {
        let home = vars.home()?;
        let (config, data, state) = match system {
            System::Linux => {
                let place = |name: &str, usual: &str| vars.path(name).unwrap_or_else(|| home.join(usual)).join(NAME);
                (
                    place("XDG_CONFIG_HOME", ".config"),
                    place("XDG_DATA_HOME", ".local/share"),
                    place("XDG_STATE_HOME", ".local/state"),
                )
            }
            System::Mac => {
                let own = home.join("Library/Application Support").join(APP_ID);
                (own.clone(), own.clone(), own)
            }
            // Not below AppData: a Store app would get a hidden copy of it, which is deleted together with the app.
            System::Windows => {
                let own = home.join(".blance");
                (own.clone(), own.clone(), own)
            }
        };
        let config = vars.path("BLANCE_CONFIG_DIR").unwrap_or(config);
        Some(Self { home, config, data, state })
    }

    /// For a server without a home folder: nothing can be read there and nothing can be written.
    pub fn nowhere() -> Self {
        let place = PathBuf::from("/dev/null").join(NAME);
        Self { home: place.clone(), config: place.clone(), data: place.clone(), state: place }
    }

    /// `~/…` for sentences.
    pub fn short(&self, path: &std::path::Path) -> String {
        crate::files::short_path(path, Some(&self.home))
    }
}

/// The name of this computer, as proposed at sign-in. The customer sees it before it is sent and can change it.
pub fn device_name(vars: &Vars) -> String {
    #[cfg(unix)]
    let name = rustix::system::uname().nodename().to_string_lossy().into_owned();
    #[cfg(not(unix))]
    let name = String::new();
    let name = if name.is_empty() { vars.get("COMPUTERNAME").unwrap_or_default().to_owned() } else { name };
    // `budi-laptop.local` is `budi-laptop`.
    let name = crate::text::short_line(name.split('.').next().unwrap_or_default(), 60);
    if name.is_empty() { "this computer".to_owned() } else { name }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn find(system: System, pairs: &[(&str, &str)]) -> Option<Places> {
        Places::find(&Vars::from_pairs(pairs.iter().copied()), system)
    }

    #[test]
    fn linux_follows_the_xdg_rules() {
        let usual = find(System::Linux, &[("HOME", "/home/budi")]).unwrap();
        assert_eq!(usual.config, Path::new("/home/budi/.config/blance"));
        assert_eq!(usual.data, Path::new("/home/budi/.local/share/blance"));
        assert_eq!(usual.state, Path::new("/home/budi/.local/state/blance"));
        let own = [("HOME", "/home/budi"), ("XDG_DATA_HOME", "/data"), ("XDG_CONFIG_HOME", "relative")];
        let own = find(System::Linux, &own).unwrap();
        assert_eq!((own.data.as_path(), own.config.as_path()), (Path::new("/data/blance"), usual.config.as_path()));
        assert_eq!(find(System::Linux, &[("HOME", " ")]), None);
    }

    #[test]
    fn mac_and_windows_have_one_folder_and_windows_not_below_appdata() {
        let mac = find(System::Mac, &[("HOME", "/Users/budi")]).unwrap();
        assert_eq!(mac.data, Path::new("/Users/budi/Library/Application Support/com.blanceai.desktop"));
        let windows = find(System::Windows, &[("USERPROFILE", "/c/Users/Budi"), ("APPDATA", "/c/x")]).unwrap();
        assert_eq!(windows.data, Path::new("/c/Users/Budi/.blance"));
        assert_eq!((windows.config, windows.state), (windows.data.clone(), windows.data));
    }

    #[test]
    fn the_settings_folder_can_be_moved_alone() {
        let places = find(System::Linux, &[("HOME", "/h"), ("BLANCE_CONFIG_DIR", "/x/y")]).unwrap();
        assert_eq!(
            (places.config.as_path(), places.data.as_path()),
            (Path::new("/x/y"), Path::new("/h/.local/share/blance"))
        );
        assert_eq!(places.short(Path::new("/h/a")), "~/a");
    }

    #[test]
    fn a_computer_has_a_name() {
        let name = device_name(&Vars::default());
        assert!(!name.is_empty() && !name.contains('.') && name == crate::one_line(&name));
    }
}
