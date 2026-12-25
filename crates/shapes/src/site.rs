use serde::{Deserialize, Serialize};

/// `GET /.well-known/blance.json`: how a client finds everything from the site's address alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteInfo {
    /// Where `/v1/…` is. A client accepts it only when the site covers it (35-security.md 12).
    pub api_base: String,
    pub site: String,
    pub name: String,
    pub oauth: OAuthPaths,
    pub clients: ClientVersions,
    /// `None` when there is no bot.
    #[serde(default)]
    pub telegram_bot: Option<String>,
    /// The folder with `stable.json` and its signature, for `blance update`. `None`: there are no downloads yet.
    #[serde(default)]
    pub downloads: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthPaths {
    pub authorize: String,
    pub token: String,
    pub device_code: String,
    pub revoke: String,
}

impl Default for OAuthPaths {
    fn default() -> Self {
        Self {
            authorize: "/authorize".to_owned(),
            token: "/oauth/token".to_owned(),
            device_code: "/oauth/device/code".to_owned(),
            revoke: "/oauth/revoke".to_owned(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientVersions {
    pub cli: Option<Versions>,
    pub desktop: Option<Versions>,
}

/// An older client than `minimum` says that it must be updated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    pub latest: String,
    pub minimum: String,
}
