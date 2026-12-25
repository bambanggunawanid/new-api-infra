use blance_common::Origin;
use blance_shapes::{OAuthPaths, SiteInfo};
use semver::Version;

use crate::http::{Base, Call, Caller};
use crate::{Error, Http};

const PATH: &str = "/.well-known/blance.json";

/// What a site says about itself, checked. Everything starts from its address alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    /// The address the customer gave. Account data, sign-in and pages are here.
    pub origin: Origin,
    /// Where `/v1/…` is.
    pub api: Origin,
    /// The name of the service.
    pub name: String,
    pub(crate) oauth: OAuthPaths,
    /// The folder with releases.
    pub downloads: Option<url::Url>,
    pub telegram_bot: Option<String>,
    /// How this program's version fits.
    pub fit: Fit,
}

/// How the version of this program stands to what the site says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Newest, or the site says nothing about this program.
    Current,
    /// It works, and there is a newer one.
    Newer(String),
    /// The server does not support it any more.
    TooOld { latest: String, minimum: String },
}

impl Site {
    /// Reads `blance.json` of a site.
    ///
    /// # Errors
    /// The site cannot be reached, is not one of ours, or names an address for model requests that is not its own.
    pub async fn find(http: &Http, origin: &Origin) -> Result<Self, Error> {
        let caller = Caller::new(http, Base::door(origin, origin), None);
        let info: SiteInfo = caller.typed(&Call::get(PATH)).await?;
        Self::check(http, origin, info)
    }

    fn check(http: &Http, origin: &Origin, info: SiteInfo) -> Result<Self, Error> {
        let api = trusted_api(origin, &info.api_base)?;
        let oauth = info.oauth;
        let own = [&oauth.authorize, &oauth.token, &oauth.device_code, &oauth.revoke];
        if !own.into_iter().all(|path| is_path(path)) {
            return Err(Error::Unexpected {
                host: origin.authority(),
                what: "an address for signing in is not a path on this site",
            });
        }
        let downloads = info.downloads.and_then(|text| url::Url::parse(&text).ok()).filter(|url| {
            // The signature protects the files; https keeps others from seeing or stopping them.
            url.scheme() == "https" || origin.is_this_machine()
        });
        let versions = http.program().versions(&info.clients);
        let fit = versions.map_or(Fit::Current, |v| fit(http.version(), &v.latest, &v.minimum));
        Ok(Self {
            origin: origin.clone(),
            api,
            name: info.name,
            oauth,
            downloads,
            telegram_bot: info.telegram_bot,
            fit,
        })
    }

    /// The full address of a page of the site.
    pub fn page(&self, path: &str) -> String {
        self.origin.at(path)
    }

    /// Stops a program that the server does not support any more.
    ///
    /// # Errors
    /// [`Error::TooOld`]
    pub fn need_current(&self) -> Result<(), Error> {
        match &self.fit {
            Fit::TooOld { minimum, .. } => Err(Error::TooOld { minimum: minimum.clone() }),
            Fit::Current | Fit::Newer(_) => Ok(()),
        }
    }
}

/// `api_base` counts only with https and only on the site's host or below it (35-security.md 12). A site on this very
/// machine, which only tests have, may name another door of this machine.
pub(crate) fn trusted_api(site: &Origin, text: &str) -> Result<Origin, Error> {
    let foreign = || Error::ForeignApi { site: site.authority(), api: crate::text::short_line(text, 200) };
    let api = Origin::parse(text).map_err(|_| foreign())?;
    let both_here = site.is_this_machine() && api.is_this_machine();
    if both_here || (api.is_https() && site.covers(&api)) { Ok(api) } else { Err(foreign()) }
}

/// A path that cannot lead to another host.
fn is_path(text: &str) -> bool {
    text.starts_with('/')
        && !text.starts_with("//")
        && text.len() <= 200
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
}

fn fit(own: &str, latest: &str, minimum: &str) -> Fit {
    let (Ok(own), Ok(latest), Ok(minimum)) = (Version::parse(own), Version::parse(latest), Version::parse(minimum))
    else {
        return Fit::Current;
    };
    if own < minimum {
        Fit::TooOld { latest: latest.max(minimum.clone()).to_string(), minimum: minimum.to_string() }
    } else if own < latest {
        Fit::Newer(latest.to_string())
    } else {
        Fit::Current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(text: &str) -> Origin {
        Origin::parse(text).unwrap()
    }

    #[test]
    fn only_a_door_of_the_site_itself_is_trusted() {
        let example = site("https://www.example.com");
        for good in ["https://api.example.com", "https://example.com", "https://a.b.example.com:8443"] {
            assert_eq!(trusted_api(&example, good).unwrap().to_string(), good);
        }
        for bad in [
            "https://api.example.com.evil.net",
            "https://evilexample.com",
            "https://evil.net/?.example.com",
            "https://user@api.example.com",
            "http://api.example.com",
            "http://127.0.0.1:9",
            "https://127.0.0.1",
            "https://com",
            "javascript:alert(1)",
            "",
        ] {
            assert!(matches!(trusted_api(&example, bad), Err(Error::ForeignApi { .. })), "{bad}");
        }
        assert!(trusted_api(&site("http://localhost:1"), "http://127.0.0.1:2").is_ok());
        assert!(trusted_api(&site("http://localhost:1"), "https://api.example.com").is_err());
    }

    #[test]
    fn sign_in_paths_stay_on_the_site() {
        assert!(is_path("/oauth/device/code"));
        for bad in ["oauth", "//evil.net/x", "https://evil.net", "/a?b", "/a\\b", "/a#b", "/\u{1b}", "/%2e"] {
            assert!(!is_path(bad), "{bad}");
        }
    }

    #[test]
    fn versions_are_compared_as_versions() {
        assert_eq!(fit("1.10.0", "1.9.0", "1.0.0"), Fit::Current);
        assert_eq!(fit("1.2.0", "1.10.0", "1.0.0"), Fit::Newer("1.10.0".into()));
        assert_eq!(fit("0.9.0", "1.0.0", "1.0.0"), Fit::TooOld { latest: "1.0.0".into(), minimum: "1.0.0".into() });
        assert_eq!(fit("1.0.0", "soon", "1.0.0"), Fit::Current);
        assert_eq!(fit("1.0.0-beta.1", "1.0.0", "0.1.0"), Fit::Newer("1.0.0".into()));
    }
}
