//! Programs that act for a customer: the command line, the desktop app, scripts (60-clients.md 7, 35-security.md 5).
//!
//! ```text
//! browser flow   /authorize ─ approve ─► code in the loopback address ─► POST /oauth/token ─► device, token, key
//! code flow      /oauth/device/code ─► the person types the code on /device ─ approve ─► POST /oauth/token ─► the same
//! ```
//!
//! A token opens account data and never pays: spending uses the device's own key, which has a cap.

mod browser;
mod code;
mod device;
mod end;
mod exchange;
mod personal;

use std::collections::HashMap;
use std::time::Duration;

use blance_common::{Dev, Id, Key, Ms, Network, Secret, Tok, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Code, OAuthCode, OAuthError, Scope};
use blance_store::names::{ClientProgram, KeyStatus, Word};
use blance_store::{Conn, StoreError};
use blance_vault::Domain;
use rusqlite::{OptionalExtension as _, ToSql};

pub use browser::{Authorize, AuthorizeAsk, AuthorizeProblem};
pub use code::{CodeAsk, CodeProblem};
pub use device::{Allow, DeviceView, WaitingProgram};
pub(crate) use end::{end_all, end_for_everybody, withdraw};
pub use exchange::TokenForm;
pub use personal::{NewToken, TokenMade, TokenView};

use super::KeyError;
use crate::text::one_line;
use crate::{Accounts, Customer, TokenKind, token_kind};

/// A device is signed out when neither its token nor its own key was used for this long.
const IDLE: Duration = Duration::from_secs(90 * 24 * 60 * 60);
/// … and after this long in any case.
const DEVICE_LIFE: Duration = Duration::from_secs(365 * 24 * 60 * 60);
/// When a row of `devices` was used last. Its own key counts too: an editor may use nothing else for months.
const SEEN: &str = "max(devices.last_seen_at, coalesce((SELECT max(k.last_used_at) FROM api_keys k
                    WHERE k.device_id = devices.id AND k.kind = 'device'), 0))";
/// Ended ones stay in the lists for this long, with the keys they made.
const LISTED: Duration = Duration::from_secs(90 * 24 * 60 * 60);
/// Devices, and personal tokens, that one account can have at once.
const MOST: u32 = 50;

/// A token that was checked: for whom it acts and what it may do.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Grant {
    pub customer: Customer,
    pub holder: Holder,
    pub scopes: Vec<Scope>,
    /// The most that all keys made with this token may spend together, for each period.
    pub allowance: Micros,
    pub allowance_period: CapPeriod,
}

/// What holds the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Device {
        row: i64,
        id: Id<Dev>,
        name: String,
    },
    /// A personal token, made by hand for a script.
    Token {
        row: i64,
        id: Id<Tok>,
        name: String,
    },
}

impl Holder {
    pub fn name(&self) -> &str {
        match self {
            Self::Device { name, .. } | Self::Token { name, .. } => name,
        }
    }

    /// `dev_…` or `tok_…`
    pub fn id(&self) -> String {
        match self {
            Self::Device { id, .. } => id.to_string(),
            Self::Token { id, .. } => id.to_string(),
        }
    }

    /// The columns `device_id` and `token_id` of a key it makes.
    pub(crate) const fn rows(&self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::Device { row, .. } => (Some(*row), None),
            Self::Token { row, .. } => (None, Some(*row)),
        }
    }
}

/// When and why a device or a token ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    pub at: Ms,
    /// Its time was over. Then the keys it made for something else go on. `false`: somebody ended it, and they stopped.
    pub by_time: bool,
}

/// A key that a device or a token made, for the lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeKey {
    pub id: Id<Key>,
    pub name: String,
    pub status: KeyStatus,
    /// The key a device spends with itself. It goes with the device in any case.
    pub is_own: bool,
}

/// The keys of a customer that are not deleted, by the row of the device or token that made them, newest first.
fn made_keys(c: &Conn, user: UserId, of: TokenKind) -> Result<HashMap<i64, Vec<MadeKey>>, StoreError> {
    let column = if of == TokenKind::Device { "device_id" } else { "token_id" };
    let sql = format!(
        "SELECT {column}, public_id, name, state, kind = 'device' FROM api_keys
         WHERE user_id = ?1 AND {column} IS NOT NULL AND state <> 'deleted' ORDER BY id DESC"
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map([user], |r| {
        Ok((r.get(0)?, MadeKey { id: r.get(1)?, name: r.get(2)?, status: r.get(3)?, is_own: r.get(4)? }))
    })?;
    let mut all: HashMap<i64, Vec<MadeKey>> = HashMap::new();
    for row in rows {
        let (made_by, key) = row?;
        all.entry(made_by).or_default().push(key);
    }
    Ok(all)
}

impl Grant {
    /// Whether the token has a scope.
    pub fn need(&self, scope: Scope) -> Result<(), KeyError> {
        if self.scopes.contains(&scope) { Ok(()) } else { Err(KeyError::ScopeMissing(scope)) }
    }

    /// The same grant as its rows stand now. An error: the device or token has ended since, or the account is on hold.
    pub(crate) fn checked(&self, c: &Conn) -> Result<Self, TokenError> {
        let (kind, row) = match &self.holder {
            Holder::Device { row, .. } => (TokenKind::Device, row),
            Holder::Token { row, .. } => (TokenKind::Personal, row),
        };
        read(c, kind, "id", row)?.ok_or(TokenError::Invalid)?.standing()
    }

    /// Only an account that is not on hold and not erased lets its programs do anything.
    fn standing(self) -> Result<Self, TokenError> {
        match self.customer.state {
            crate::AccountState::Active | crate::AccountState::Closing => Ok(self),
            crate::AccountState::Frozen => Err(TokenError::OnHold),
            crate::AccountState::Erased => Err(TokenError::Invalid),
        }
    }
}

/// Why a token opens nothing.
#[derive(Clone, Debug, thiserror::Error)]
pub enum TokenError {
    /// Unknown, ended, too old, or not a token of this door at all: an API key is refused here too.
    #[error("You are signed out.")]
    Invalid,
    #[error("This token does not have the scope {}.", .0.as_str())]
    ScopeMissing(Scope),
    #[error("This account is on hold. Contact support.")]
    OnHold,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl TokenError {
    /// The code for `/api/v1`.
    pub const fn code(&self) -> Code {
        match self {
            Self::Invalid => Code::TokenInvalid,
            Self::ScopeMissing(_) => Code::ScopeMissing,
            Self::OnHold => Code::AccountOnHold,
            Self::Store(StoreError::Busy | StoreError::Closed) => Code::Busy,
            Self::Store(_) => Code::Internal,
        }
    }
}

impl From<TokenError> for KeyError {
    fn from(error: TokenError) -> Self {
        match error {
            TokenError::Invalid => Self::SignedOut,
            TokenError::ScopeMissing(scope) => Self::ScopeMissing(scope),
            TokenError::OnHold => Self::OnHold,
            TokenError::Store(error) => Self::Store(error),
        }
    }
}

impl From<rusqlite::Error> for TokenError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

impl Accounts {
    /// Checks the token of a call to `/api/v1`: what stands after `Bearer`. Only tokens of devices and personal tokens
    /// pass; an API key never does.
    pub async fn token(&self, bearer: &str, need: Scope, network: &Network) -> Result<Grant, TokenError> {
        let kind = match token_kind(bearer) {
            Some(kind @ (TokenKind::Device | TokenKind::Personal)) => kind,
            _ => return Err(TokenError::Invalid),
        };
        let token = Secret::new(bearer.to_owned());
        let grant = self.store().read(move |c| find(c, kind, &token)?.standing()).await?;
        if !grant.scopes.contains(&need) {
            return Err(TokenError::ScopeMissing(need));
        }
        self.house.seen.note(&grant.holder, self.store().now(), Some(network.ip.to_string()));
        Ok(grant)
    }

    /// Whether the token behind a live stream still opens it. Asked with every keep-alive (35-security.md 5).
    pub async fn token_lives(&self, grant: &Grant) -> Result<bool, StoreError> {
        let grant = grant.clone();
        self.store()
            .read(move |c| match grant.checked(c) {
                Ok(_) => Ok(true),
                Err(TokenError::Store(error)) => Err(error),
                Err(_) => Ok(false),
            })
            .await
    }
}

/// Looks a token up by its hash. As with API keys, the data keys are loaded once more before "not found".
fn find(c: &Conn, kind: TokenKind, token: &Secret<String>) -> Result<Grant, TokenError> {
    let vault = c.vault();
    if let Some(grant) = look(c, kind, &vault, token)? {
        return Ok(grant);
    }
    let again = c.newer_vault(&vault)?;
    let grant = again.map(|vault| look(c, kind, &vault, token)).transpose()?.flatten();
    grant.ok_or(TokenError::Invalid)
}

fn look(
    c: &Conn,
    kind: TokenKind,
    vault: &blance_vault::Vault,
    token: &Secret<String>,
) -> Result<Option<Grant>, TokenError> {
    for hash in vault.macs(Domain::Token, token.expose().as_bytes()) {
        if let Some(grant) = read(c, kind, "token_hash", hash)? {
            return Ok(Some(grant));
        }
    }
    Ok(None)
}

/// The one place that says when a device or a token is good. `column` finds the row.
fn read(c: &Conn, kind: TokenKind, column: &str, value: impl ToSql) -> Result<Option<Grant>, StoreError> {
    let (table, seen) = match kind {
        TokenKind::Device => ("devices", SEEN),
        _ => ("personal_tokens", "?2"),
    };
    let sql = format!(
        "SELECT id, public_id, name, user_id, scopes, allowance, allowance_period FROM {table}
         WHERE {column} = ?1 AND ended_at IS NULL AND expires_at > ?2 AND {seen} > ?3"
    );
    let found = c
        .prepare_cached(&sql)?
        .query_row((value, c.now(), c.now().minus(IDLE)), |r| {
            let (row, name) = (r.get(0)?, r.get(2)?);
            let holder = match kind {
                TokenKind::Device => Holder::Device { row, id: r.get(1)?, name },
                _ => Holder::Token { row, id: r.get(1)?, name },
            };
            let period: Word<CapPeriod> = r.get(6)?;
            Ok((holder, r.get(3)?, r.get::<_, String>(4)?, r.get(5)?, period.0))
        })
        .optional()?;
    let Some((holder, user, scopes, allowance, allowance_period)) = found else { return Ok(None) };
    let Some(customer) = Customer::load(c, user)? else { return Ok(None) };
    Ok(Some(Grant { customer, holder, scopes: read_scopes(&scopes), allowance, allowance_period }))
}

/// A scope that this version does not know gives nothing.
fn read_scopes(json: &str) -> Vec<Scope> {
    let names: Vec<String> = serde_json::from_str(json).unwrap_or_default();
    names.iter().filter_map(|name| Scope::parse(name)).collect()
}

fn write_scopes(scopes: &[Scope]) -> String {
    serde_json::json!(scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>()).to_string()
}

/// `POST /oauth/…` was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthRefusal {
    pub status: u16,
    pub body: OAuthError,
}

impl OAuthRefusal {
    pub(crate) fn new(error: OAuthCode, says: impl Into<String>) -> Self {
        let status = if error == OAuthCode::InvalidClient { 401 } else { 400 };
        Self { status, body: OAuthError { error, error_description: says.into() } }
    }
}

impl From<StoreError> for OAuthRefusal {
    /// The RFC has no name for "our fault". With `slow_down` a program waits a little longer and asks again.
    fn from(error: StoreError) -> Self {
        tracing::error!(%error, "a sign-in of a program failed");
        let says = "Something went wrong on our side. Try again.";
        Self { status: 503, ..Self::new(OAuthCode::SlowDown, says) }
    }
}

impl From<rusqlite::Error> for OAuthRefusal {
    fn from(error: rusqlite::Error) -> Self {
        StoreError::from(error).into()
    }
}

/// The name of a device as the program gave it, without anything that could disturb a page. 1 to 60 characters.
fn device_name(name: &str, client: ClientProgram) -> String {
    let name = one_line(name, 60);
    if !name.is_empty() {
        return name;
    }
    match client {
        ClientProgram::Cli => "Command line".to_owned(),
        ClientProgram::Desktop => "Desktop app".to_owned(),
    }
}

fn client_program(id: &str) -> Result<ClientProgram, OAuthRefusal> {
    ClientProgram::parse(id).ok_or_else(|| {
        OAuthRefusal::new(OAuthCode::InvalidClient, "Only blance-cli and blance-desktop can sign in here.")
    })
}

/// The scopes a program asks for. Nothing named: everything that only reads.
fn wanted_scopes(text: &str) -> Result<Vec<Scope>, OAuthRefusal> {
    let scopes = Scope::parse_list(text).ok_or_else(|| {
        OAuthRefusal::new(OAuthCode::InvalidScope, "The scopes are account:read, keys:read and keys:write.")
    })?;
    Ok(if scopes.is_empty() { vec![Scope::AccountRead, Scope::KeysRead] } else { scopes })
}
