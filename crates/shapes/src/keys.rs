use blance_common::{Id, Key as KeyRef, Ms};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

/// How often a cap starts again. Periods begin at 00:00 in Jakarta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapPeriod {
    /// Never: the cap counts everything the key ever spends.
    #[default]
    Total,
    Day,
    Week,
    Month,
}

impl CapPeriod {
    pub const ALL: [Self; 4] = [Self::Total, Self::Day, Self::Week, Self::Month];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Total => "total",
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_str() == text)
    }
}

/// The state of a key as people see it. The first one that applies counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    /// Stopped by us.
    Blocked,
    /// Paused by the customer.
    Paused,
    Expired,
    /// Less than Rp 1 of its cap is left, or a request was refused for the cap and none was accepted since.
    AtCap,
    /// 80 % or more of the cap is spent.
    NearCap,
    /// Has never been used.
    Unused,
    Working,
}

/// Who made the key and what for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyKind {
    #[default]
    Normal,
    /// The page "Try".
    Playground,
    /// A signed-in command line or desktop app.
    Device,
    Telegram,
}

impl KeyKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Playground => "playground",
            Self::Device => "device",
            Self::Telegram => "telegram",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Normal, Self::Playground, Self::Device, Self::Telegram].into_iter().find(|k| k.as_str() == text)
    }
}

/// An API key without its secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub id: Id<KeyRef>,
    pub name: String,
    pub kind: KeyKind,
    /// Which pattern and colour the key has everywhere: a number for the tile engine.
    pub tile: u32,
    /// The first characters, `sk-blc-7Kq2`.
    pub prefix: String,
    pub last4: String,
    pub state: KeyState,
    pub cap_idr_micro: Micros,
    pub cap_period: CapPeriod,
    /// In the current period.
    pub spent_idr_micro: Micros,
    /// Held by running requests.
    pub held_idr_micro: Micros,
    /// Cap less spent and held, never below zero.
    pub left_idr_micro: Micros,
    pub period_started_at: Ms,
    /// `None` for the period `total`.
    pub period_ends_at: Option<Ms>,
    /// `None`: every model.
    pub models: Option<Vec<String>>,
    /// `None`: every address.
    pub addresses: Option<Vec<String>>,
    pub expires_at: Option<Ms>,
    pub last_used_at: Option<Ms>,
    pub created_at: Ms,
    /// The device or the personal token that made it. `None`: made on the website.
    #[serde(default)]
    pub made_by: Option<MadeBy>,
    /// Send it back with a change, so that two people cannot overwrite each other.
    pub version: i64,
}

/// What made a key, when that was not a person on the website.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MadeBy {
    /// `dev_…` or `tok_…`
    pub id: String,
    /// `None`: it ended more than 90 days ago, and its name is deleted.
    pub name: Option<String>,
}

/// `POST /api/v1/keys`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewKey {
    pub name: String,
    /// Missing: 400 `cap_required`.
    #[serde(default)]
    pub cap_idr_micro: Option<Micros>,
    #[serde(default)]
    pub cap_period: CapPeriod,
    #[serde(default)]
    pub models: Option<Vec<String>>,
    #[serde(default)]
    pub addresses: Option<Vec<String>>,
    #[serde(default)]
    pub expires_at: Option<Ms>,
}

/// The answer to a new key: the only time the account API shows a secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct KeyCreated {
    pub key: Key,
    pub secret: String,
}

impl std::fmt::Debug for KeyCreated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyCreated").field("key", &self.key).field("secret", &"[secret]").finish()
    }
}

/// `PATCH /api/v1/keys/{id}`: only what is present changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyChange {
    pub version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap_idr_micro: Option<Micros>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap_period: Option<CapPeriod>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switch: Option<KeySwitch>,
    /// `Some(None)` removes the limit.
    #[serde(skip_serializing_if = "Option::is_none", with = "present")]
    pub models: Option<Option<Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none", with = "present")]
    pub addresses: Option<Option<Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none", with = "present")]
    pub expires_at: Option<Option<Ms>>,
    /// With a pause: also stop the requests that are running now.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stop_running: bool,
}

/// What a customer can do to a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeySwitch {
    Paused,
    Working,
}

/// Tells "the field is not there" from "the field is null".
mod present {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[expect(clippy::option_option, reason = "absent, null and a value are three different wishes")]
    pub(super) fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        d: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }

    #[expect(clippy::option_option, clippy::ref_option, reason = "the shape serde asks for")]
    pub(super) fn serialize<S: Serializer, T: Serialize>(value: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        value.as_ref().and_then(Option::as_ref).serialize(s)
    }
}
