//! Newer versions: whether there is one, and how the command line replaces itself.
//!
//! The list of a release, `stable.json`, is signed with a key that is built into the program. Its signature is checked over
//! the raw bytes before anything in it is read, and every file is checked against it. So it does not matter who holds the
//! server with the downloads. Nothing is installed without the customer's wish.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use blance_common::{Clock, Ms};
use bytes::Bytes;
use data_encoding::HEXLOWER;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use url::Url;

use crate::files::{Temporary, read_at_most, sync_folder, write_private};
use crate::http::{Base, Call, Caller, decode, header, read_all, trouble};
use crate::places::Places;
use crate::text::short_line;
use crate::{Error, Http, Program};

/// What `minisign -G` wrote. It is compiled in, so that no build can forget it: a program without this key could never
/// update itself. The website reads the same file.
const KEY_FILE: &str = include_str!("../../../deploy/dist/client.pub");

const LARGEST_LIST: usize = 1024 * 1024;
const LARGEST_SIGNATURE: usize = 4 * 1024;
const LARGEST_ARCHIVE: u64 = 200 * 1024 * 1024;
const LARGEST_PROGRAM: u64 = 400 * 1024 * 1024;
/// Hosts that a download may be sent on to.
const MOST_REDIRECTS: usize = 4;
/// How often the programs look for a new version by themselves.
const PAUSE: Duration = Duration::from_secs(24 * 60 * 60);

/// Why an update did not happen. The installed program is unchanged.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Client(#[from] Error),
    #[error("The signature of the release is not right. Nothing was installed.")]
    WrongSignature,
    #[error("{0} does not fit its checksum. Nothing was installed.")]
    WrongChecksum(String),
    #[error("The release cannot be read: {0}. Nothing was installed.")]
    WrongRelease(&'static str),
    #[error("Version {offered} is not newer than {own}. Nothing was installed.")]
    NotNewer { offered: String, own: String },
    #[error("There is no file for this system in version {0}.")]
    NoFile(String),
    #[error("This copy was built without a key for updates.")]
    NoKey,
    #[error("The program cannot be replaced: {0}.")]
    Files(String),
}

/// A release whose signature was right.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub version: String,
    /// The folder with the files.
    base: String,
    files: Vec<ReleaseFile>,
}

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ReleaseFile {
    pub name: String,
    program: String,
    system: String,
    processor: String,
    kind: String,
    sha256: String,
    pub size: u64,
}

/// The public key of our releases. `None` until somebody has made one: then the file holds only its comment.
pub fn release_key() -> Option<&'static str> {
    key_in(KEY_FILE)
}

fn key_in(file: &str) -> Option<&str> {
    let line = file.lines().map(str::trim).rfind(|line| !line.is_empty() && !line.starts_with("untrusted comment"))?;
    PublicKey::from_base64(line).ok().map(|_| line)
}

impl Release {
    /// Loads and checks the list of the newest release. `folder` comes from [`crate::Site::downloads`].
    ///
    /// # Errors
    /// It cannot be loaded, is not signed with our key, or is not newer than this program.
    pub async fn newest(http: &Http, folder: &Url, key: &str) -> Result<Self, UpdateError> {
        let list = load(http, &beside(folder, "stable.json")?, LARGEST_LIST as u64).await?;
        let signature = load(http, &beside(folder, "stable.json.minisig")?, LARGEST_SIGNATURE as u64).await?;
        let release = Self::check(&list, &signature, key)?;
        // An old release is signed too. Whoever holds the server must not be able to bring it back.
        let own = Version::parse(http.version()).map_err(|_| UpdateError::WrongRelease("our own version is odd"))?;
        let offered = Version::parse(&release.version).map_err(|_| UpdateError::WrongRelease("its version is odd"))?;
        if offered <= own {
            return Err(UpdateError::NotNewer { offered: offered.to_string(), own: own.to_string() });
        }
        let base = Url::parse(&release.base).map_err(|_| UpdateError::WrongRelease("its address is odd"))?;
        if base.scheme() != "https" && !is_near(folder) {
            return Err(UpdateError::WrongRelease("its address is not https"));
        }
        Ok(release)
    }

    /// Checks the signature over the raw bytes, then reads them.
    fn check(list: &[u8], signature: &[u8], key: &str) -> Result<Self, UpdateError> {
        let wrong = |_| UpdateError::WrongSignature;
        let key = PublicKey::from_base64(key.trim()).map_err(wrong)?;
        let signature = std::str::from_utf8(signature).map_err(|_| UpdateError::WrongSignature)?;
        let signature = Signature::decode(signature).map_err(wrong)?;
        key.verify(list, &signature, false).map_err(wrong)?;
        let release: Self =
            decode(list, &Base::files(&Url::parse("https://release").map_err(|_| UpdateError::WrongSignature)?))
                .map_err(|_| UpdateError::WrongRelease("a field is missing"))?;
        let plain = |name: &str| {
            !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        if release.files.iter().all(|f| plain(&f.name)) {
            Ok(release)
        } else {
            Err(UpdateError::WrongRelease("a name is odd"))
        }
    }

    /// The archive of a program for a system: `linux`, `macos` or `windows`, and `x86_64` or `aarch64`.
    ///
    /// # Errors
    /// [`UpdateError::NoFile`]
    pub fn archive(&self, program: Program, system: &str, processor: &str) -> Result<&ReleaseFile, UpdateError> {
        // One file for both kinds of Mac.
        let processor = if system == "macos" { "universal" } else { processor };
        let kind = if system == "windows" { "zip" } else { "tar.gz" };
        let fits = |f: &&ReleaseFile| {
            f.program == program.short() && f.system == system && f.processor == processor && f.kind == kind
        };
        self.files.iter().find(fits).ok_or_else(|| UpdateError::NoFile(self.version.clone()))
    }

    /// Loads an archive, checks it, and takes the program out of it.
    ///
    /// # Errors
    /// It cannot be loaded, has another checksum, or does not hold the program.
    pub async fn load(&self, http: &Http, file: &ReleaseFile, program: Program) -> Result<Vec<u8>, UpdateError> {
        if file.size > LARGEST_ARCHIVE {
            return Err(UpdateError::WrongRelease("a file is too large"));
        }
        let folder = Url::parse(&self.base).map_err(|_| UpdateError::WrongRelease("its address is odd"))?;
        let archive = load(http, &beside(&folder, &file.name)?, file.size).await?;
        if archive.len() as u64 != file.size || HEXLOWER.encode(&Sha256::digest(&archive)) != file.sha256 {
            return Err(UpdateError::WrongChecksum(file.name.clone()));
        }
        unpack(&archive, &file.kind, program).ok_or(UpdateError::WrongRelease("the program is not in the archive"))
    }
}

/// A file in a folder that may be written with or without a slash at its end.
fn beside(folder: &Url, name: &str) -> Result<Url, UpdateError> {
    let mut url = folder.clone();
    url.path_segments_mut().map_err(|()| UpdateError::WrongRelease("its address is odd"))?.pop_if_empty().push(name);
    Ok(url)
}

fn is_near(url: &Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Loads a file. Here redirects are followed, because some places for downloads send on to another host: no sign-in goes
/// along, and the signature decides, not the place.
async fn load(http: &Http, url: &Url, most: u64) -> Result<Bytes, Error> {
    let until = Instant::now() + http.limits().download;
    let near = is_near(url);
    let mut url = url.clone();
    for _ in 0..MOST_REDIRECTS {
        let base = Base::files(&url);
        let caller = Caller::new(http, base.clone(), None);
        let path = url.query().map_or_else(|| url.path().to_owned(), |query| format!("{}?{query}", url.path()));
        let response = tokio::time::timeout_at(until, caller.request(&Call::get(path)).send())
            .await
            .map_err(|_| Error::Timeout(base.host().to_owned()))?
            .map_err(|error| trouble(&error, &base))?;
        let next = header(response.headers(), "location")
            .filter(|_| response.status().is_redirection())
            .and_then(|to| url.join(to).ok())
            .filter(|to| to.scheme() == "https" || (near && is_near(to)));
        if let Some(next) = next {
            url = next;
            continue;
        }
        let response = caller.good(response, until).await?;
        return read_all(response, &base, usize::try_from(most).unwrap_or(usize::MAX), until).await;
    }
    Err(Error::Unexpected { host: Base::files(&url).host().to_owned(), what: "it sends on again and again" })
}

/// The one file that we want out of an archive. Its other contents and their paths are never used.
fn unpack(archive: &[u8], kind: &str, program: Program) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if kind == "zip" {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive)).ok()?;
        let file = zip.by_name(&format!("{}.exe", program.binary())).ok()?;
        file.take(LARGEST_PROGRAM + 1).read_to_end(&mut out).ok()?;
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive).take(LARGEST_PROGRAM * 2));
        let wanted = Path::new(program.binary());
        let file = tar.entries().ok()?.filter_map(Result::ok).find(|entry| {
            entry.header().entry_type().is_file()
                && entry.path().is_ok_and(|path| path.strip_prefix(".").unwrap_or(&path) == wanted)
        })?;
        file.take(LARGEST_PROGRAM + 1).read_to_end(&mut out).ok()?;
    }
    (!out.is_empty() && out.len() as u64 <= LARGEST_PROGRAM).then_some(out)
}

/// Puts the new program in the place of the old one, in one step. A running copy goes on undisturbed.
///
/// # Errors
/// [`UpdateError::Files`]
pub fn replace_program(program: &[u8], at: &Path) -> Result<(), UpdateError> {
    let trouble = |error: std::io::Error| UpdateError::Files(crate::one_line(&error.to_string()));
    let at = std::fs::canonicalize(at).map_err(trouble)?;
    let temporary = Temporary::beside(&at);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
    let mut file = options.open(&temporary.0).map_err(trouble)?;
    std::io::Write::write_all(&mut file, program).and_then(|()| file.sync_all()).map_err(trouble)?;
    drop(file);
    // Windows does not let anybody write over a program that runs.
    #[cfg(windows)]
    if std::env::current_exe().and_then(std::fs::canonicalize).is_ok_and(|own| own == at) {
        return self_replace::self_replace(&temporary.0).map_err(trouble);
    }
    std::fs::rename(&temporary.0, &at).map_err(trouble)?;
    std::mem::forget(temporary);
    if let Some(folder) = at.parent() {
        sync_folder(folder);
    }
    Ok(())
}

/// Who installed the command line, and so who has to update it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstalledBy {
    /// Our script. `blance update` may replace it.
    Script,
    Homebrew,
    Scoop,
    Winget,
    /// apt, dnf and the like.
    System,
    Unknown,
}

/// The mark that `install.sh` and `install.ps1` leave beside the program.
const MARK: &str = ".blance-from-script";

impl InstalledBy {
    /// Judges by the place of the program.
    pub fn of(program: &Path) -> Self {
        let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_owned());
        if real.with_file_name(MARK).is_file() {
            return Self::Script;
        }
        let path = real.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        if path.contains("/cellar/") || path.contains("/homebrew/") || path.contains("/linuxbrew/") {
            Self::Homebrew
        } else if path.contains("/scoop/") {
            Self::Scoop
        } else if path.contains("/winget/") {
            Self::Winget
        } else if path.starts_with("/usr/bin/") {
            Self::System
        } else {
            Self::Unknown
        }
    }

    /// The command that updates it. `None`: `blance update` does it itself.
    pub const fn command(self) -> Option<&'static str> {
        match self {
            Self::Script => None,
            Self::Homebrew => Some("brew upgrade blance"),
            Self::Scoop => Some("scoop update blance"),
            Self::Winget => Some("winget upgrade blance"),
            Self::System => Some("your system's package manager"),
            Self::Unknown => Some("the page Apps on the website"),
        }
    }
}

/// Remembers when a program last looked for a new version by itself: once a day at most, also when several run.
pub struct LastLook(PathBuf);

impl LastLook {
    pub fn new(places: &Places, program: Program) -> Self {
        Self(places.state.join(format!("{}-last-look", program.short())))
    }

    /// Whether a day has passed. If so, the present time is written down, so that a second program does not look too.
    pub fn is_due(&self, clock: &dyn Clock) -> bool {
        let now = clock.now();
        let last = read_at_most(&self.0, 100).ok().flatten();
        let last = last.and_then(|raw| Ms::parse(std::str::from_utf8(&raw).ok()?.trim()));
        // A time in the future comes from a clock that was wrong.
        if last.is_some_and(|last| last <= now && now.since(last) < PAUSE) {
            return false;
        }
        write_private(&self.0, now.rfc3339().as_bytes()).is_ok()
    }
}

/// The line that says that there is a newer version.
pub fn notice(latest: &str, own: &str, by: InstalledBy) -> String {
    let latest = short_line(latest, 40);
    let how = by.command().unwrap_or("blance update");
    format!("Version {latest} is out, you have {own}. Update with: {how}")
}

#[cfg(test)]
mod tests {
    use blance_common::TestClock;

    use super::*;

    #[test]
    fn the_key_is_the_last_line_of_the_file() {
        let key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        // Git writes other line ends on Windows, where the programs for Windows are built.
        for end in ["\n", "\r\n"] {
            assert_eq!(key_in(&format!("untrusted comment: minisign public key{end}{key}{end}")), Some(key));
        }
        assert_eq!(key_in("untrusted comment: Not made yet.\n"), None);
        assert_eq!(key_in(""), None);
    }

    /// The file must not hold something that looks like a key and is none: then every update would end with `NoKey`.
    #[test]
    fn a_key_in_our_file_can_be_read() {
        let lines = KEY_FILE.lines().filter(|line| !line.trim().is_empty()).count();
        assert_eq!(release_key().is_some(), lines > 1);
    }

    #[test]
    fn a_program_looks_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let places = Places { home: path.clone(), config: path.clone(), data: path.clone(), state: path.join("state") };
        let (clock, look) = (TestClock::default(), LastLook::new(&places, Program::Cli));
        assert!(look.is_due(&clock));
        assert!(!look.is_due(&clock));
        assert!(LastLook::new(&places, Program::Desktop).is_due(&clock));
        clock.advance(Duration::from_secs(24 * 60 * 60));
        assert!(look.is_due(&clock));
        clock.set(Ms::new(1_700_000_000_000));
        assert!(look.is_due(&clock), "a time in the future does not count");
        std::fs::write(path.join("state/cli-last-look"), "nonsense").unwrap();
        assert!(look.is_due(&clock));
    }

    #[test]
    fn who_installed_it_is_told_by_the_place() {
        for (path, by) in [
            ("/opt/homebrew/Cellar/blance/1.0.0/bin/blance", InstalledBy::Homebrew),
            ("/home/budi/scoop/apps/blance/blance.exe", InstalledBy::Scoop),
            ("/usr/bin/blance", InstalledBy::System),
            ("/srv/blance", InstalledBy::Unknown),
        ] {
            assert_eq!(InstalledBy::of(Path::new(path)), by, "{path}");
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".blance-from-script"), "1.0.0").unwrap();
        assert_eq!(InstalledBy::of(&dir.path().join("blance")), InstalledBy::Script);
        assert_eq!(
            notice("1.2.0\u{1b}[2J", "1.0.0", InstalledBy::Script),
            "Version 1.2.0 is out, you have 1.0.0. Update with: blance update"
        );
    }

    #[test]
    fn files_lie_beside_the_list() {
        let at = |folder: &str| beside(&Url::parse(folder).unwrap(), "a.json").unwrap().to_string();
        assert_eq!(at("https://dl.example.com"), "https://dl.example.com/a.json");
        assert_eq!(at("https://dl.example.com/x/"), "https://dl.example.com/x/a.json");
        assert_eq!(at("https://dl.example.com/x"), "https://dl.example.com/x/a.json");
        assert_eq!(at("https://dl.example.com/x?y=1#z"), "https://dl.example.com/x/a.json?y=1#z");
    }
}
