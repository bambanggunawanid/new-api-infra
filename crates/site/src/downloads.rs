//! The programs for customers: the signed list of the newest release, and the two scripts that install the command line.
//!
//! The list lies in a public folder. It counts only when it is signed with our key, and what the scripts take from it is
//! checked letter by letter, because they run in the shell of a customer (35-security.md 12).

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use blance_accounts::outgoing;
use blance_common::{Job, Ms, Schedule};
use blance_store::{Conn, Store, StoreError, Tx, settings};
use futures_util::StreamExt as _;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::Config;
use crate::site::Site;

const INSTALL_SH: &str = include_str!("../../../deploy/dist/install.sh");
const INSTALL_PS1: &str = include_str!("../../../deploy/dist/install.ps1");

const MOST_LIST: usize = 1024 * 1024;
const MOST_SIGNATURE: usize = 4 * 1024;
const MOST_TIME: Duration = Duration::from_secs(20);
const MOST_FILES: usize = 100;

/// Where the newest version that this service has offered is kept, also over a restart.
const NEWEST: &str = "site.newest_release";

/// Why there is no new list. The one that is known stays.
#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("the list cannot be loaded: {0}")]
    Load(String),
    #[error("the signature does not fit the list")]
    Signature,
    #[error("the list is wrong: {0}")]
    List(&'static str),
    #[error("version {offered} is older than {known}")]
    Older { offered: Version, known: Version },
    #[error("the newest version that was offered is not known: {0}")]
    Store(#[from] StoreError),
}

/// A release whose signature and letters are right.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub version: String,
    /// When it was made.
    pub at: Option<Ms>,
    /// The folder with its files.
    pub base: String,
    pub files: Vec<ReleaseFile>,
}

/// One file of a release.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ReleaseFile {
    pub name: String,
    /// `cli` or `desktop`
    pub program: String,
    /// `linux`, `macos`, `windows`
    pub system: String,
    /// `x86_64`, `aarch64`, `universal`
    pub processor: String,
    /// `tar.gz`, `zip`, `deb`, `rpm`, `AppImage`, `dmg`, `exe`
    pub kind: String,
    pub sha256: String,
    pub size: u64,
    /// Whether the maker of the system knows who made the file.
    #[serde(default)]
    pub signed: bool,
}

impl Release {
    /// Checks the signature over the raw bytes, then reads them, then checks every word.
    ///
    /// # Errors
    /// [`ReleaseError::Signature`] or [`ReleaseError::List`]
    pub fn read(list: &[u8], signature: &str, key: &str) -> Result<Self, ReleaseError> {
        let wrong = |_| ReleaseError::Signature;
        let key = PublicKey::from_base64(key).map_err(wrong)?;
        key.verify(list, &Signature::decode(signature).map_err(wrong)?, false).map_err(wrong)?;
        let release: Self = serde_json::from_slice(list).map_err(|_| ReleaseError::List("a field is missing"))?;
        release.check()?;
        Ok(release)
    }

    /// Nothing in a release may end a word in a shell, a page or an address.
    fn check(&self) -> Result<(), ReleaseError> {
        let plain = |text: &str, more: &[u8]| {
            !text.is_empty()
                && text.len() <= 200
                && text.bytes().all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
        };
        if !plain(&self.version, b".-+") || Version::parse(&self.version).is_err() {
            return Err(ReleaseError::List("the version is odd"));
        }
        let base = Url::parse(&self.base).ok().filter(|url| url.scheme() == "https" || is_near(url));
        if base.is_none() || !plain(&self.base, b":/.-_") {
            return Err(ReleaseError::List("the address is odd"));
        }
        if self.files.len() > MOST_FILES {
            return Err(ReleaseError::List("there are too many files"));
        }
        for file in &self.files {
            let is_sum = file.sha256.len() == 64 && file.sha256.bytes().all(|b| b.is_ascii_hexdigit());
            let words = [&file.program, &file.system, &file.processor, &file.kind];
            if !plain(&file.name, b".-_")
                || file.name.starts_with('.')
                || !words.iter().all(|w| plain(w, b"._"))
                || !is_sum
            {
                return Err(ReleaseError::List("a file is odd"));
            }
        }
        Ok(())
    }

    /// The files of one program, in the order of the list.
    pub fn of<'a>(&'a self, program: &'a str) -> impl Iterator<Item = &'a ReleaseFile> {
        self.files.iter().filter(move |file| file.program == program)
    }

    /// The address of a file.
    pub fn address(&self, file: &ReleaseFile) -> String {
        format!("{}/{}", self.base.trim_end_matches('/'), file.name)
    }

    /// One line for each file of the command line: checksum, two spaces, name.
    fn sums(&self) -> String {
        let mut out = String::new();
        for file in self.of("cli") {
            let _ = writeln!(out, "{}  {}", file.sha256, file.name);
        }
        out.trim_end().to_owned()
    }
}

/// Which script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Script {
    Shell,
    PowerShell,
}

impl Script {
    /// The script with version, address and checksums of this release in it.
    pub fn filled(self, release: &Release, site: &str) -> String {
        let text = match self {
            Self::Shell => INSTALL_SH,
            Self::PowerShell => INSTALL_PS1,
        };
        let base = release.base.trim_end_matches('/');
        text.replace("@SITE@", site)
            .replace("@VERSION@", &release.version)
            .replace("@BASE@", base)
            .replace("@SUMS@", &release.sums())
    }

    /// What somebody gets who asks while there is nothing to install.
    pub const fn nothing(self) -> &'static str {
        match self {
            Self::Shell => "#!/bin/sh\necho 'There is no download yet. Nothing was installed.' >&2\nexit 1\n",
            Self::PowerShell => "throw 'There is no download yet. Nothing was installed.'\n",
        }
    }
}

/// The newest list that was right.
pub(crate) struct Downloads {
    folder: Option<Url>,
    key: Option<String>,
    http: Option<reqwest::Client>,
    release: ArcSwapOption<Release>,
}

impl Downloads {
    pub fn new(config: &Config) -> Self {
        // Some places for files send on to another host. The signature decides, not the place.
        let http = outgoing::client_for_files(MOST_TIME, config.downloads.as_ref().is_some_and(is_near));
        Self {
            folder: config.downloads.clone(),
            key: config.release_key.clone(),
            http,
            release: ArcSwapOption::empty(),
        }
    }

    /// Where the list lies, once a list from there was right.
    pub fn folder(&self) -> Option<&Url> {
        self.folder.as_ref().filter(|_| self.release.load().is_some())
    }

    pub fn release(&self) -> Option<Arc<Release>> {
        self.release.load_full()
    }

    pub fn job(&self, site: Arc<Site>) -> Job {
        Job::everywhere("downloads", Schedule::Every(Duration::from_secs(600)), move |_| {
            let site = Arc::clone(&site);
            async move { site.downloads.renew(&site.store).await.map_err(|error| error.to_string()) }
        })
    }

    pub async fn renew(&self, store: &Store) -> Result<(), ReleaseError> {
        let (Some(folder), Some(key), Some(http)) = (&self.folder, &self.key, &self.http) else { return Ok(()) };
        let list = load(http, &beside(folder, "stable.json")?, MOST_LIST).await?;
        let signature = load(http, &beside(folder, "stable.json.minisig")?, MOST_SIGNATURE).await?;
        let signature = String::from_utf8(signature).map_err(|_| ReleaseError::Signature)?;
        let release = Release::read(&list, &signature, key)?;
        // An old release is signed too. Whoever holds the folder must not be able to bring it back, also not to a server
        // that has just started.
        let read = |text: &str| Version::parse(text).map_err(|_| ReleaseError::List("the version is odd"));
        let offered = read(&release.version)?;
        let known = store.read(newest).await?;
        if let Some(known) = known.clone().filter(|known| offered < *known) {
            return Err(ReleaseError::Older { offered, known });
        }
        if known.as_ref() != Some(&offered) {
            store.write(move |tx| keep(tx, &offered)).await?;
        }
        self.release.store(Some(Arc::new(release)));
        Ok(())
    }
}

fn newest(c: &Conn) -> Result<Option<Version>, StoreError> {
    let kept = settings::recall(c, NEWEST)?;
    Ok(kept.as_ref().and_then(serde_json::Value::as_str).and_then(|text| Version::parse(text).ok()))
}

/// Another server may have seen a newer one in the meantime.
fn keep(tx: &Tx, offered: &Version) -> Result<(), StoreError> {
    if newest(tx)?.is_some_and(|known| known >= *offered) {
        return Ok(());
    }
    let kept = settings::remember(tx, NEWEST, &offered.to_string().into());
    kept.map_err(|error| StoreError::Unreadable(error.to_string()))
}

fn is_near(url: &Url) -> bool {
    url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
}

fn beside(folder: &Url, name: &str) -> Result<Url, ReleaseError> {
    let mut url = folder.clone();
    url.path_segments_mut().map_err(|()| ReleaseError::List("the folder is odd"))?.pop_if_empty().push(name);
    Ok(url)
}

/// Reads at most so many bytes.
async fn load(http: &reqwest::Client, url: &Url, most: usize) -> Result<Vec<u8>, ReleaseError> {
    let trouble = |error: reqwest::Error| ReleaseError::Load(error.without_url().to_string());
    let response = http.get(url.clone()).send().await.map_err(trouble)?;
    if !response.status().is_success() {
        return Err(ReleaseError::Load(format!("status {}", response.status().as_u16())));
    }
    let mut out = Vec::new();
    let mut body = response.bytes_stream();
    while let Some(piece) = body.next().await {
        let piece = piece.map_err(trouble)?;
        if out.len() + piece.len() > most {
            return Err(ReleaseError::Load("it is too large".to_owned()));
        }
        out.extend_from_slice(&piece);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release() -> Release {
        let file = |name: &str, program: &str| ReleaseFile {
            name: name.to_owned(),
            program: program.to_owned(),
            system: "linux".to_owned(),
            processor: "x86_64".to_owned(),
            kind: "tar.gz".to_owned(),
            sha256: "0a".repeat(32),
            size: 1,
            signed: true,
        };
        Release {
            version: "1.2.3".to_owned(),
            at: None,
            base: "https://dl.example.com/v1.2.3/".to_owned(),
            files: vec![file("blance-1.2.3-linux-x86_64.tar.gz", "cli"), file("blance-desktop-1.2.3.dmg", "desktop")],
        }
    }

    #[test]
    fn security_12_the_scripts_carry_version_and_checksums() {
        for script in [Script::Shell, Script::PowerShell] {
            let text = script.filled(&release(), "https://example.com");
            assert!(
                !text.contains("@SITE@")
                    && !text.contains("@VERSION@")
                    && !text.contains("@SUMS@")
                    && !text.contains("@BASE@")
            );
            assert!(text.contains(&format!("{}  blance-1.2.3-linux-x86_64.tar.gz", "0a".repeat(32))));
            assert!(text.contains("'https://dl.example.com/v1.2.3'") && !text.contains("blance-desktop"));
        }
    }

    #[test]
    fn security_12_nothing_in_a_release_can_leave_its_quotes() {
        assert!(release().check().is_ok());
        let odd: [fn(&mut Release); 9] = [
            |r| r.version = "1.2.3'; rm -rf /; '".to_owned(),
            |r| r.version = "one".to_owned(),
            |r| r.base = "http://dl.example.com".to_owned(),
            |r| r.base = "https://dl.example.com/$(id)".to_owned(),
            |r| r.files[0].name = "a'b".to_owned(),
            |r| r.files[0].name = ".hidden".to_owned(),
            |r| r.files[0].sha256 = "0a".to_owned(),
            |r| r.files[0].system = "linux\n".to_owned(),
            |r| r.files = vec![r.files[0].clone(); MOST_FILES + 1],
        ];
        for change in odd {
            let mut release = release();
            change(&mut release);
            assert!(matches!(release.check(), Err(ReleaseError::List(_))), "{release:?}");
        }
    }
}
