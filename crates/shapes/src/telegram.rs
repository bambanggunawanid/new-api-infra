//! What the bot and the server say to each other on the internal listener.

use blance_common::{Id, Key, Ms, Out, Tgl};
use blance_money::Micros;
use serde::{Deserialize, Serialize};

use crate::{CapPeriod, Notice};

/// `GET /internal/ready`. During a deploy the bot talks to the server that is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub active: bool,
}

/// `POST /internal/telegram/links/check`: looks at a code without using it up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCheck {
    pub code: String,
    pub telegram_user_id: i64,
}

/// The answer: which account the code belongs to, so that nobody is linked to a stranger's account unnoticed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkOffer {
    /// `b***i@example.com`
    pub email_masked: String,
    pub cap_idr_micro: Micros,
    pub cap_period: CapPeriod,
}

/// `POST /internal/telegram/links`: uses the code. The link works only after the customer has pressed Allow on the website.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkClaim {
    pub code: String,
    pub telegram_user_id: i64,
    /// Shown once on the website, then forgotten.
    pub name: String,
    pub language: String,
}

/// `GET /internal/telegram/users/{telegram_user_id}`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramUser {
    pub link_id: Id<Tgl>,
    /// `false`: claimed, but not allowed on the website yet.
    pub linked: bool,
    /// The account is active, not on hold.
    pub active: bool,
    pub language: String,
    pub time_zone: String,
    pub model: Option<String>,
    pub key_id: Option<Id<Key>>,
    pub cap_idr_micro: Micros,
    pub cap_period: CapPeriod,
    pub spent_idr_micro: Micros,
    pub notices: TelegramSettings,
}

/// Which notices come to Telegram.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramSettings {
    pub low_balance: bool,
    pub key_near_cap: bool,
    pub key_at_cap: bool,
    pub payment_credited: bool,
}

impl Default for TelegramSettings {
    fn default() -> Self {
        Self { low_balance: true, key_near_cap: true, key_at_cap: true, payment_credited: true }
    }
}

/// A notice for the bot to send, leased for 60 seconds. `GET /internal/telegram/outbox?bot=customer|ops`
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    pub id: Id<Out>,
    /// `None`: the operators' group.
    pub telegram_user_id: Option<i64>,
    pub language: String,
    pub notice: Notice,
    /// Without sound: between 22:00 and 07:00 of the account.
    pub silent: bool,
    pub at: Ms,
}

/// `POST /internal/telegram/outbox/ack`
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ack {
    pub done: Vec<Id<Out>>,
    /// The person has blocked the bot: stop sending to them.
    pub gone: Vec<Id<Out>>,
}
