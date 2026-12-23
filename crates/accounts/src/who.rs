//! Who is acting. Every function that reads or changes something of a customer takes one of these types, never a bare id,
//! so a missing check does not compile.

use std::fmt;

use blance_common::{Country, Id, Ms, Network, OperatorId, UserId, Usr, Zone};
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;

use crate::SetCookie;

/// A signed-in customer, or the customer whose token or Telegram link was checked. Only this crate can make one.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Customer {
    pub user: UserId,
    pub id: Id<Usr>,
    pub username: String,
    pub display_name: String,
    /// Whether there is a confirmed address. An imported customer is asked for one before anything else.
    pub has_email: bool,
    pub zone: Zone,
    pub language: Language,
    pub theme: Theme,
    pub country: Option<Country>,
    pub state: AccountState,
    /// The owner's own account: may use providers before their resale approval is recorded.
    pub internal: bool,
}

impl Customer {
    /// Reads the customer of a session, a token or a Telegram link that was just checked. It asks nobody whether the caller
    /// may: that is why it stays inside this crate.
    pub(crate) fn load(c: &Conn, user: UserId) -> Result<Option<Self>, StoreError> {
        let unreadable = |column: &str| StoreError::Unreadable(format!("users.{column}"));
        let mut statement = c.prepare_cached(
            "SELECT public_id, username, display_name, time_zone, language, theme, country, state, internal,
                    email_key IS NOT NULL AND email_verified_at IS NOT NULL
             FROM users WHERE id = ?1",
        )?;
        let row = statement
            .query_row([user], |r| {
                let words: (String, String, String, String) = (r.get(3)?, r.get(4)?, r.get(5)?, r.get(7)?);
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(6)?, r.get(8)?, r.get(9)?, words))
            })
            .optional()?;
        let Some((id, username, display_name, country, internal, has_email, (zone, language, theme, state))) = row
        else {
            return Ok(None);
        };
        Ok(Some(Self {
            user,
            id,
            username,
            display_name,
            has_email,
            zone: Zone::parse(&zone).map_err(|_| unreadable("time_zone"))?,
            language: Language::parse(&language).ok_or_else(|| unreadable("language"))?,
            theme: Theme::parse(&theme).ok_or_else(|| unreadable("theme"))?,
            country,
            state: AccountState::parse(&state).ok_or_else(|| unreadable("state"))?,
            internal,
        }))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Indonesian,
}

impl Language {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Indonesian => "id",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "en" => Some(Self::English),
            "id" => Some(Self::Indonesian),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::System, Self::Light, Self::Dark].into_iter().find(|t| t.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountState {
    Active,
    /// Stopped by an operator: may look, may not spend.
    Frozen,
    /// Will be erased after a waiting time.
    Closing,
    Erased,
}

impl AccountState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Frozen => "frozen",
            Self::Closing => "closing",
            Self::Erased => "erased",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Active, Self::Frozen, Self::Closing, Self::Erased].into_iter().find(|s| s.as_str() == text)
    }
}

/// One page view of a signed-in customer.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Visit {
    pub customer: Customer,
    pub session: SessionId,
    /// Password or code were given until this moment at the latest; see [`Visit::confirmed`].
    pub auth_at: Ms,
    pub network: Network,
    /// `Set-Cookie` values that the answer must carry: how a session changes its secret without signing anybody out.
    pub set_cookies: Vec<SetCookie>,
}

impl Visit {
    /// Whether the customer proved who they are less than `minutes` ago.
    pub fn confirmed(&self, now: Ms, minutes: u64) -> bool {
        now.since(self.auth_at).as_secs() < minutes * 60
    }
}

/// The row of a session. Not a secret: it cannot be used to sign in.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SessionId(pub(crate) String);

impl SessionId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SessionId({})", self.0)
    }
}

/// A person who runs the service.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Operator {
    pub row: OperatorId,
    pub name: String,
    pub role: Role,
}

impl Operator {
    /// Reads an operator whose session was just checked. `None` also for one who was invited only or is switched off.
    pub(crate) fn load(c: &Conn, row: OperatorId) -> Result<Option<Self>, StoreError> {
        let mut statement = c.prepare_cached("SELECT name, role FROM operators WHERE id = ?1 AND state = 'active'")?;
        let found: Option<(String, String)> = statement.query_row([row], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let Some((name, role)) = found else { return Ok(None) };
        let role = Role::parse(&role).ok_or_else(|| StoreError::Unreadable("operators.role".to_owned()))?;
        Ok(Some(Self { row, name, role }))
    }

    /// How the ledger and the audit log name them.
    pub fn actor(&self) -> String {
        format!("operator:{}", self.name)
    }

    pub fn is_owner(&self) -> bool {
        self.role == Role::Owner
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner,
    Staff,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Staff => "staff",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "owner" => Some(Self::Owner),
            "staff" => Some(Self::Staff),
            _ => None,
        }
    }
}

/// One page view of an operator.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct OpsVisit {
    pub operator: Operator,
    pub session: SessionId,
    pub auth_at: Ms,
    /// Where they come from inside the private network.
    pub tailnet_ip: String,
    pub tailnet_login: Option<String>,
    pub set_cookies: Vec<SetCookie>,
}

/// Proof that an operator typed a fresh code of their second factor for this one action. Dangerous functions take it by
/// value; only [`crate`] can make one, inside the transaction that uses it.
#[derive(Debug)]
#[non_exhaustive]
pub struct StepUp {
    pub operator: OperatorId,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::*;

    pub(crate) fn customer(user: i64) -> Customer {
        Customer {
            user: UserId(user),
            id: Id::random(),
            username: format!("user{user}"),
            display_name: String::new(),
            has_email: true,
            zone: Zone::jakarta(),
            language: Language::English,
            theme: Theme::System,
            country: Country::parse("ID"),
            state: AccountState::Active,
            internal: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_confirmation_grows_old() {
        let now = Ms::new(1_798_009_200_000);
        let visit = Visit {
            customer: samples::customer(1),
            session: SessionId("s1".to_owned()),
            auth_at: now,
            network: Network::local(),
            set_cookies: Vec::new(),
        };
        let later = |minutes: u64| now.plus(std::time::Duration::from_secs(minutes * 60));
        assert!(visit.confirmed(later(14), 15));
        assert!(!visit.confirmed(later(15), 15));
        assert!(visit.confirmed(later(600), 12 * 60));
    }

    #[test]
    fn words_of_the_database_read_back() {
        for state in [AccountState::Active, AccountState::Frozen, AccountState::Closing, AccountState::Erased] {
            assert_eq!(AccountState::parse(state.as_str()), Some(state));
        }
        for theme in [Theme::System, Theme::Light, Theme::Dark] {
            assert_eq!(Theme::parse(theme.as_str()), Some(theme));
        }
        assert_eq!(Language::parse("id"), Some(Language::Indonesian));
        assert_eq!((Role::parse("owner"), Role::parse("root")), (Some(Role::Owner), None));
        let rina = Operator { row: OperatorId(1), name: "rina".to_owned(), role: Role::Staff };
        assert_eq!((rina.actor().as_str(), rina.is_owner()), ("operator:rina", false));
    }
}
