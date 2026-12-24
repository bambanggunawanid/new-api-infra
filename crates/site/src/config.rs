use std::fmt;

use blance_common::{Env, Origin, Problem};
use url::Url;

/// The public key of our releases: the last line of the file that `minisign -G` wrote. Until somebody has made one the
/// file holds only its comment, and nothing is offered for download.
const RELEASE_KEY: &str = include_str!("../../../deploy/dist/client.pub");

/// Settings of the public pages.
#[derive(Clone)]
pub struct Config {
    pub site: Origin,
    pub api: Origin,
    /// The folder with `stable.json` and its signature. `None`: nothing to download yet.
    pub downloads: Option<Url>,
    /// The key that must have signed the list of downloads.
    pub release_key: Option<String>,
    /// Whether pages with a mark for the owner are shown. Never on a real address, so that no draft is published.
    pub shows_drafts: bool,
    /// `BOT_CHAT`: whether the Telegram bot answers questions with a model. The docs say what holds.
    pub bot_chat: bool,
}

impl Config {
    pub fn new(site: Origin, api: Origin) -> Self {
        let shows_drafts = site.is_this_machine();
        Self { site, api, downloads: None, release_key: key_in(RELEASE_KEY), shows_drafts, bot_chat: false }
    }

    /// `SITE_URL`, `API_URL`, `DOWNLOADS_URL` and `BOT_CHAT`.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let (site, api) = (read.need::<Origin>("SITE_URL"), read.need::<Origin>("API_URL"));
        let downloads = read.maybe::<String>("DOWNLOADS_URL").filter(|text| !text.trim().is_empty());
        let folder = downloads.as_deref().and_then(folder);
        if downloads.is_some() && folder.is_none() {
            read.problem("DOWNLOADS_URL", "write a full address that begins with https://, or nothing");
        }
        let bot_chat = read.or("BOT_CHAT", false);
        read.build(|| Some(Self { downloads: folder, bot_chat, ..Self::new(site?, api?) }))
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let downloads = self.downloads.as_ref().map(Url::as_str);
        write!(f, "Config {{ site: {}, api: {}, downloads: {downloads:?} }}", self.site, self.api)
    }
}

/// A folder of files. Plain http is good only on this machine, which is what tests use.
fn folder(text: &str) -> Option<Url> {
    let url = Url::parse(text.trim()).ok()?;
    let near = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
    let good = url.scheme() == "https" || (url.scheme() == "http" && near);
    (good && url.host().is_some() && url.query().is_none() && url.fragment().is_none()).then_some(url)
}

fn key_in(file: &str) -> Option<String> {
    let line = file.lines().map(str::trim).rfind(|line| !line.is_empty() && !line.starts_with("untrusted comment"))?;
    minisign_verify::PublicKey::from_base64(line).ok().map(|_| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_folder_for_downloads_is_reported() {
        let pairs = |downloads: &str| {
            Env::from_pairs([
                ("SITE_URL", "https://example.com"),
                ("API_URL", "https://api.example.com"),
                ("DOWNLOADS_URL", downloads),
            ])
        };
        let config = Config::from_env(&pairs("https://dl.example.com/x")).unwrap();
        assert_eq!(config.downloads.unwrap().as_str(), "https://dl.example.com/x");
        assert!(!config.shows_drafts);
        assert!(Config::from_env(&pairs("")).unwrap().downloads.is_none());
        for wrong in ["dl.example.com", "http://dl.example.com", "https://dl.example.com/?a=1"] {
            assert_eq!(Config::from_env(&pairs(wrong)).unwrap_err()[0].name, "DOWNLOADS_URL", "{wrong}");
        }
        assert_eq!(Config::from_env(&Env::from_pairs([("A", "b")])).unwrap_err().len(), 2);
    }

    #[test]
    fn a_key_file_without_a_key_has_none() {
        assert_eq!(key_in("untrusted comment: Not made yet."), None);
        let key = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        assert_eq!(key_in(&format!("untrusted comment: minisign\n{key}\n")).as_deref(), Some(key));
    }
}
