//! Customers and operators: sign-in, sessions, API keys, devices, audit, mail.
//!
//! * [`people`]: how a customer signs up, signs in and stays the owner of the account; mail; privacy.
//! * [`house`]: API keys, devices, tokens, Telegram links, and everything an operator does.

use std::sync::Arc;

use blance_common::Job;
use blance_store::Store;

pub mod house;
pub mod people;
#[cfg(feature = "test-support")]
pub mod test_support;

mod audit;
mod bearer;
mod staff;
mod token;
mod who;

pub use audit::{Actor, AuditHead, AuditProblem, Entry, audit, note, verify_audit};
pub use bearer::{KeyProblem, key_hashes, read_api_key};
pub use people::AuthError;
pub use people::cookie::SetCookie;
pub use staff::{STAFF_DAILY, staff_room};
pub use token::{TokenKind, is_api_key, is_old_key, new_token, shown_parts, token_kind};
pub use who::{AccountState, Customer, Language, Operator, OpsVisit, Role, SessionId, StepUp, Theme, Visit};

/// Everything about customers and operators. One in a process, shared by all doors.
pub struct Accounts {
    store: Store,
    people: people::People,
    house: house::House,
}

impl Accounts {
    /// Puts the two halves together on one database.
    pub fn new(store: Store, people: people::Config, house: house::Config) -> Arc<Self> {
        Arc::new(Self { store, people: people::People::new(people), house: house::House::new(house) })
    }

    /// The regular work of both halves.
    pub fn jobs(self: &Arc<Self>) -> Vec<Job> {
        let mut jobs = self.people_jobs();
        jobs.extend(self.house_jobs());
        jobs
    }

    /// The database behind it.
    pub const fn store(&self) -> &Store {
        &self.store
    }
}
