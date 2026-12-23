use serde::{Deserialize, Serialize};

/// What a token may do. There is no scope that shows a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Scope {
    #[serde(rename = "account:read")]
    AccountRead,
    #[serde(rename = "keys:read")]
    KeysRead,
    #[serde(rename = "keys:write")]
    KeysWrite,
}

impl Scope {
    pub const ALL: [Self; 3] = [Self::AccountRead, Self::KeysRead, Self::KeysWrite];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AccountRead => "account:read",
            Self::KeysRead => "keys:read",
            Self::KeysWrite => "keys:write",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }

    /// Reads a list separated by spaces. `None`: it names a scope that does not exist.
    pub fn parse_list(text: &str) -> Option<Vec<Self>> {
        let mut scopes = text.split_ascii_whitespace().map(Self::parse).collect::<Option<Vec<_>>>()?;
        scopes.sort_unstable();
        scopes.dedup();
        Some(scopes)
    }
}

/// `POST /oauth/device/code`. The code is always typed by hand, so there is no address that contains it.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    /// Seconds.
    pub expires_in: u32,
    /// Seconds between two questions.
    pub interval: u32,
}

impl std::fmt::Debug for DeviceStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceStart").field("verification_uri", &self.verification_uri).finish_non_exhaustive()
    }
}

/// `POST /oauth/token`. One token per device, without a refresh token. `api_key` is the device's own key and comes
/// only in this answer.
#[derive(Clone, Serialize, Deserialize)]
pub struct TokenAnswer {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: u64,
    pub scope: String,
    pub api_key: String,
    pub api_base: String,
}

impl std::fmt::Debug for TokenAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenAnswer")
            .field("scope", &self.scope)
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

/// The error names of RFC 6749 and RFC 8628.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthCode {
    InvalidRequest,
    InvalidClient,
    InvalidGrant,
    UnsupportedGrantType,
    InvalidScope,
    AuthorizationPending,
    SlowDown,
    AccessDenied,
    ExpiredToken,
}

/// `{"error":"invalid_grant","error_description":"…"}`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthError {
    pub error: OAuthCode,
    pub error_description: String,
}
