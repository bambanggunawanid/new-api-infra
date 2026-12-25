//! What a customer does with API keys (accounts.md 5, 35-security.md 5 and 6).
//!
//! Two doors lead here. On the website everything that lets more be spent asks for a sign-in or a confirmation younger
//! than 12 hours. A token of a program can always make less possible; more only for keys it made itself, and only within
//! the allowance the customer gave it.

mod allowance;
mod change;
mod create;
mod limits;
mod secret;

use std::time::Duration;

use blance_common::{Id, Key as KeyRef, KeyId, Ms, UserId};
use blance_shapes::{Key, Scope};
use blance_store::names::{AccountState, KeyStatus};
use blance_store::{Conn, StoreError, Tx, facts};
use rusqlite::OptionalExtension as _;

use allowance::check as check_allowance;
pub(crate) use change::{FROM_TELEGRAM, close, pause};
pub use create::{KeyMade, PlaygroundKey};
pub(crate) use create::{Recipe, make};
pub(crate) use limits::check_cap;
pub use limits::{expiry, network};
pub(crate) use secret::FreshKeys;
pub use secret::find_key;

use super::programs::Grant;
use super::standing::{account_state, signed_in};
use super::{Field, KeyError};
use crate::Visit;

/// A sign-in or a confirmation must be younger than this for everything that lets more be spent.
const CONFIRMED_FOR_MORE: u64 = 12 * 60;
/// … and younger than this for looking at a secret, and for new programs, tokens and Telegram links.
pub(crate) const CONFIRMED_FOR_SECRETS: u64 = 15;
/// How long a new secret is shown again without asking.
pub(crate) const FRESH: Duration = Duration::from_secs(10 * 60);

/// Who wants something: a signed-in customer on a page, or a program with a token.
#[derive(Clone, Debug)]
pub enum Door {
    /// The website.
    Page(Visit),
    /// `/api/v1`, with the token of a device or a personal token.
    Program(Grant),
}

impl From<&Visit> for Door {
    fn from(visit: &Visit) -> Self {
        Self::Page(visit.clone())
    }
}

impl From<&Grant> for Door {
    fn from(grant: &Grant) -> Self {
        Self::Program(grant.clone())
    }
}

impl Door {
    pub(crate) const fn user(&self) -> UserId {
        match self {
            Self::Page(visit) => visit.customer.user,
            Self::Program(grant) => grant.customer.user,
        }
    }

    /// Who asks, in the table `once`: another token never sees the answer.
    fn actor(&self) -> String {
        match self {
            Self::Page(visit) => visit.customer.id.to_string(),
            Self::Program(grant) => grant.holder.id(),
        }
    }

    /// The name of the program in a mail; `None` for the website.
    fn name(&self) -> Option<&str> {
        match self {
            Self::Page(_) => None,
            Self::Program(grant) => Some(grant.holder.name()),
        }
    }

    const fn network(&self) -> Option<&blance_common::Network> {
        match self {
            Self::Page(visit) => Some(&visit.network),
            Self::Program(_) => None,
        }
    }

    /// This door as it stands now, inside the transaction that changes a key: a session, device or token that ended a moment
    /// ago opens nothing any more, and a token has the scopes and the allowance of its row.
    fn checked(&self, tx: &Tx) -> Result<Self, KeyError> {
        match self {
            Self::Page(visit) => signed_in(tx, visit)?,
            Self::Program(grant) => {
                let grant = grant.checked(tx)?;
                grant.need(Scope::KeysWrite)?;
                return Ok(Self::Program(grant));
            }
        }
        Ok(self.clone())
    }

    /// Whether this door may let more be spent with `key`; `None`: with a new one. The caller makes the change first and
    /// asks then: a refusal takes everything back.
    fn may_widen(&self, tx: &Tx, key: Option<&Row>) -> Result<(), KeyError> {
        if account_state(tx, self.user())? != AccountState::Active {
            return Err(KeyError::OnHold);
        }
        match self {
            Self::Page(visit) if visit.confirmed(tx.now(), CONFIRMED_FOR_MORE) => Ok(()),
            Self::Page(_) => Err(KeyError::ConfirmFirst),
            Self::Program(grant) => {
                let is_own = key.is_none_or(|key| (key.device, key.token) == grant.holder.rows());
                if is_own && check_allowance(tx, grant)? {
                    Ok(())
                } else {
                    Err(KeyError::ConfirmInBrowser(key.map(|key| key.id)))
                }
            }
        }
    }
}

/// What the rules have to know about a key.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub row: KeyId,
    pub id: Id<KeyRef>,
    pub name: String,
    pub status: KeyStatus,
    pub version: i64,
    pub models: Option<Vec<String>>,
    pub addresses: Option<Vec<String>>,
    pub expires_at: Option<Ms>,
    pub device: Option<i64>,
    pub token: Option<i64>,
}

impl Row {
    /// A key of this customer that is not deleted.
    pub(crate) fn of(c: &Conn, user: UserId, id: Id<KeyRef>) -> Result<Self, KeyError> {
        let sql = "SELECT id, public_id, name, state, version, models, ip_nets, expires_at, device_id, token_id
                   FROM api_keys WHERE public_id = ?1 AND user_id = ?2 AND state <> 'deleted'";
        let list = |json: Option<String>| json.map(|json| serde_json::from_str(&json).unwrap_or_default());
        c.prepare_cached(sql)?
            .query_row((id, user), |r| {
                Ok(Self {
                    row: r.get(0)?,
                    id: r.get(1)?,
                    name: r.get(2)?,
                    status: r.get(3)?,
                    version: r.get(4)?,
                    models: list(r.get(5)?),
                    addresses: list(r.get(6)?),
                    expires_at: r.get(7)?,
                    device: r.get(8)?,
                    token: r.get(9)?,
                })
            })
            .optional()?
            .ok_or(KeyError::NotFound)
    }
}

/// Sends the key as it is now to whoever watches, and returns it.
pub(crate) fn show(tx: &Tx, user: UserId, key: KeyId) -> Result<Key, StoreError> {
    let key = facts::key(tx, key)?;
    tx.emit(user, blance_shapes::Live::KeyState { key: key.clone() });
    Ok(key)
}
