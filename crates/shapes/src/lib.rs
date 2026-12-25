//! Everything that crosses a border between two of our programs: the account API, sign-in for programs, live events,
//! receipts, notices, the bot's own door; and the ONE list of error codes.
//!
//! Rules: amounts are whole micro-rupiah in fields that end in `_idr_micro`; prices are whole rupiah per 1 000 000
//! tokens in fields that end in `_idr_per_mtok`; times are RFC 3339 in UTC; only public ids; unknown fields are ignored
//! when read, so a newer server never breaks an older client.

mod account;
pub mod codes;
mod error;
mod floor;
mod keys;
mod live;
mod notice;
mod oauth;
mod requests;
mod site;
mod telegram;

pub use account::{Balance, DeviceRef, Me, ModelCard, Page, Price, Usage, UsageGroup, UsageReport};
pub use codes::Code;
pub use error::{ApiError, ErrorBody, ErrorDetail};
pub use floor::{Floor, FloorCredit, FloorDay, FloorKey, FloorSpend};
pub use keys::{CapPeriod, Key, KeyChange, KeyCreated, KeyKind, KeyState, KeySwitch, MadeBy, NewKey};
pub use live::{Live, OrderState};
pub use notice::{KeyEvent, Notice, NoticeKind, Private, Sender};
pub use oauth::{DeviceStart, OAuthCode, OAuthError, Scope, TokenAnswer};
pub use requests::{Endpoint, Line, LineKind, Receipt, RequestRow, RequestState, StreamReceipt};
pub use site::{ClientVersions, OAuthPaths, SiteInfo, Versions};
pub use telegram::{
    Ack, BotFacts, BotHere, GuestChange, LinkCheck, LinkClaim, LinkOffer, Outgoing, PausedKey, Ready, TelegramSettings,
    TelegramUser,
};

#[cfg(test)]
mod tests;
