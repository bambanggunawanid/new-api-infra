//! Customers and operators: sign-in, sessions, API keys, devices, audit, mail.
//!
//! [`Accounts`] is made once and shared by all doors. Nearly everything is a method of it; the modules hold what goes in and
//! comes out.
//!
//! | For | Look at |
//! |---|---|
//! | the website: sign-up, sign-in, second factor, sessions, the page Account, privacy | [`people`] |
//! | the website and `/api/v1`: API keys, with a page or with a token ([`keys::Door`]) | [`keys`] |
//! | command line, desktop app, personal tokens, `/oauth/…` | [`programs`] |
//! | the bot and the page Telegram | [`telegram`] |
//! | the operators' door: their own sign-in, who may do what ([`operators::By`]) | [`operators`] |
//! | what operators do | [`customers`], [`catalogue`], [`vaulting`], and the methods for stops and settings |
//! | model requests | [`read_api_key`], [`key_hashes`], [`keys::network`] |
//! | live streams, on pages and in `/api/v1/live` | [`Accounts::open_stream`], [`StreamSeat`] |
//! | the server and its commands | [`Config`], [`Accounts::jobs`], [`Accounts::finish`], [`Accounts::after_restore`], [`import`], [`verify_audit`] |
//!
//! Who acts is a type: a [`Visit`], a [`programs::Grant`], a [`telegram::Guest`] or an [`OpsVisit`]. Only this crate makes
//! them, and every change asks again, inside its own transaction, whether they still hold. What an operator changes stands
//! in the audit log when the function returns; only crates that change something themselves call [`audit()`].

use std::sync::Arc;

use blance_store::Store;

mod audit;
mod bearer;
mod house;
mod jobs;
mod restore;
mod staff;
mod streams;
mod text;
mod token;
mod who;

pub mod config;
pub mod countries;
pub mod outgoing;
pub mod people;
#[cfg(feature = "test-support")]
pub mod test_support;

pub use audit::{Actor, AuditHead, AuditProblem, Entry, audit, note, verify_audit};
pub use bearer::{KeyProblem, key_hashes, read_api_key};
pub use config::Config;
pub use house::{Field, KeyError, OpsError};
pub use house::{catalogue, customers, import, keys, operators, programs, telegram, vaulting};
pub use people::AuthError;
pub use people::cookie::SetCookie;
pub use restore::Restored;
pub use staff::{STAFF_DAILY, staff_room};
pub use streams::{StreamError, StreamSeat};
pub use token::{TokenKind, new_token, shown_parts};
pub(crate) use token::{is_api_key, is_old_key, token_kind};
pub use who::{AccountState, Customer, Language, Operator, OpsVisit, Role, SessionId, StepUp, Theme, Visit};

/// Everything about customers and operators. One in a process, shared by all doors.
pub struct Accounts {
    store: Store,
    config: Config,
    people: people::People,
    house: house::House,
    streams: streams::Streams,
}

impl Accounts {
    /// Begins with empty counters and caches: everything that counts is in the database.
    pub fn new(store: Store, config: Config) -> Arc<Self> {
        Arc::new(Self {
            store,
            people: people::People::new(&config),
            house: house::House::default(),
            streams: streams::Streams::default(),
            config,
        })
    }

    /// The database behind it.
    pub const fn store(&self) -> &Store {
        &self.store
    }
}
