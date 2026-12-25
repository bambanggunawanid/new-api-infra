//! Who is acting. Every function that reads or changes something of a customer takes one of these types, never a bare id,
//! so a missing check does not compile.

use std::fmt;

use blance_common::{Country, Id, Ms, Network, OperatorId, UserId, Usr, Zone};
pub use blance_store::names::{AccountState, Language, Role, Theme};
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
        let mut statement = c.prepare_cached(
            "SELECT public_id, username, display_name, time_zone, language, theme, country, state, internal,
                    email_key IS NOT NULL AND email_verified_at IS NOT NULL
             FROM users WHERE id = ?1",
        )?;
        let read = |r: &rusqlite::Row<'_>| {
            let customer = Self {
                user,
                id: r.get(0)?,
                username: r.get(1)?,
                display_name: r.get(2)?,
                zone: Zone::jakarta(),
                language: r.get(4)?,
                theme: r.get(5)?,
                country: r.get(6)?,
                state: r.get(7)?,
                internal: r.get(8)?,
                has_email: r.get(9)?,
            };
            Ok((customer, r.get::<_, String>(3)?))
        };
        let Some((customer, zone)) = statement.query_row([user], read).optional()? else { return Ok(None) };
        let zone = Zone::parse(&zone).map_err(|_| StoreError::Unreadable("users.time_zone".to_owned()))?;
        Ok(Some(Self { zone, ..customer }))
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
        Ok(statement.query_row([row], |r| Ok(Self { row, name: r.get(0)?, role: r.get(1)? })).optional()?)
    }

    /// Whoever sits at the machine, for the commands of the server and its own jobs, like [`By::host`](crate::operators::By::host).
    /// It only reads: every change by an operator needs an [`OpsVisit`]. Never make one for a request.
    pub fn at_the_machine() -> Self {
        Self { row: OperatorId(0), name: "host".to_owned(), role: Role::Owner }
    }

    /// How the ledger and the audit log name them.
    pub fn actor(&self) -> String {
        format!("operator:{}", self.name)
    }

    pub fn is_owner(&self) -> bool {
        self.role == Role::Owner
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
    fn the_ledger_names_an_operator_by_name() {
        let rina = Operator { row: OperatorId(1), name: "rina".to_owned(), role: Role::Staff };
        assert_eq!((rina.actor().as_str(), rina.is_owner()), ("operator:rina", false));
    }
}
