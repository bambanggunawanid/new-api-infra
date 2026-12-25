//! Emergency stops: the table `switches`.
//!
//! Everybody sets, lifts and reads them through this module. The text in `switches.target` is written in one place only,
//! because a stop that is written one way and looked up in another stops nothing. A model and a provider are named by
//! their row number: when an operator renames one, its stop stays in force.

use blance_common::{Country, Id, Key, ModelId, Ms, ProviderId, Usr};
use blance_shapes::Code;
use rusqlite::{Connection, OptionalExtension as _, Row};

use crate::journal::ClosedKind;
use crate::names::Scope;
use crate::signals::{self, Stop};
use crate::{Conn, StoreError, Tx};

/// What a stop covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// Every model request of everybody.
    All,
    /// Making new accounts.
    Signup,
    /// Signing in with a code typed by hand.
    DeviceFlow,
    Customer(Id<Usr>),
    Key(Id<Key>),
    Model(ModelId),
    Provider(ProviderId),
    /// One customer at one provider, after the provider has banned them.
    CustomerProvider(Id<Usr>, ProviderId),
    Country(Country),
}

impl Target {
    pub const fn scope(&self) -> Scope {
        match self {
            Self::All => Scope::All,
            Self::Signup => Scope::Signup,
            Self::DeviceFlow => Scope::DeviceFlow,
            Self::Customer(_) => Scope::Customer,
            Self::Key(_) => Scope::Key,
            Self::Model(_) => Scope::Model,
            Self::Provider(_) => Scope::Provider,
            Self::CustomerProvider(..) => Scope::CustomerProvider,
            Self::Country(_) => Scope::Country,
        }
    }

    /// `switches.target`
    pub fn text(&self) -> String {
        match self {
            Self::All | Self::Signup | Self::DeviceFlow => String::new(),
            Self::Customer(user) => user.to_string(),
            Self::Key(key) => key.to_string(),
            Self::Model(model) => model.0.to_string(),
            Self::Provider(provider) => provider.0.to_string(),
            Self::CustomerProvider(user, provider) => format!("{user}|{}", provider.0),
            Self::Country(country) => country.to_string(),
        }
    }

    /// `None`: not a target of this scope.
    pub fn parse(scope: Scope, text: &str) -> Option<Self> {
        let provider = |text: &str| text.parse().ok().map(ProviderId);
        match scope {
            Scope::All => text.is_empty().then_some(Self::All),
            Scope::Signup => text.is_empty().then_some(Self::Signup),
            Scope::DeviceFlow => text.is_empty().then_some(Self::DeviceFlow),
            Scope::Customer => text.parse().ok().map(Self::Customer),
            Scope::Key => text.parse().ok().map(Self::Key),
            Scope::Model => text.parse().ok().map(ModelId).map(Self::Model),
            Scope::Provider => provider(text).map(Self::Provider),
            Scope::CustomerProvider => {
                let (user, at) = text.split_once('|')?;
                Some(Self::CustomerProvider(user.parse().ok()?, provider(at)?))
            }
            Scope::Country => Country::parse(text).map(Self::Country),
        }
    }

    /// The error a request gets. With `model_unavailable` another provider may still serve it.
    pub const fn code(&self) -> Code {
        match self {
            Self::All | Self::Signup | Self::DeviceFlow => Code::ServicePaused,
            Self::Customer(_) => Code::AccountOnHold,
            Self::Key(_) => Code::KeyBlocked,
            Self::Model(_) => Code::ModelPaused,
            Self::Provider(_) | Self::CustomerProvider(..) => Code::ModelUnavailable,
            Self::Country(_) => Code::CountryNotSupported,
        }
    }

    /// The running work it can stop.
    const fn stop(&self) -> Option<Stop> {
        match self {
            Self::All => Some(Stop::All),
            Self::Signup | Self::DeviceFlow => None,
            Self::Customer(user) => Some(Stop::User(*user)),
            Self::Key(key) => Some(Stop::Key(*key)),
            Self::Model(model) => Some(Stop::Model(*model)),
            Self::Provider(provider) => Some(Stop::Provider(*provider)),
            Self::CustomerProvider(user, provider) => Some(Stop::CustomerProvider(*user, *provider)),
            Self::Country(country) => Some(Stop::Country(*country)),
        }
    }
}

/// A stop as an operator sets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSwitch {
    pub target: Target,
    /// For the operators, at least three characters.
    pub reason: String,
    /// For the customers it hits. `None`: the usual sentence of the error.
    pub public_text: Option<String>,
    /// Also ends what is running now.
    pub stop_running: bool,
    /// It lifts itself at this time.
    pub until: Option<Ms>,
}

/// A stop that is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    pub target: Target,
    pub reason: String,
    pub public_text: Option<String>,
    pub stop_running: bool,
    pub until: Option<Ms>,
    pub set_by: String,
    pub set_at: Ms,
}

impl Switch {
    pub fn is_in_force(&self, now: Ms) -> bool {
        self.until.is_none_or(|until| until > now)
    }
}

/// Sets a stop, or replaces the one with the same target. It holds from the next request on; with `stop_running` every
/// server also ends what is running, within a second. Writes the journal line.
pub fn set(tx: &Tx, switch: &NewSwitch, by: &str) -> Result<(), StoreError> {
    let (scope, target) = (switch.target.scope(), switch.target.text());
    tx.prepare_cached(
        "INSERT OR REPLACE INTO switches (scope, target, reason, public_text, stop_running, set_by, set_at, until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute((
        scope,
        &target,
        &switch.reason,
        &switch.public_text,
        switch.stop_running,
        by,
        tx.now(),
        switch.until,
    ))?;
    if switch.stop_running
        && let Some(stop) = switch.target.stop()
    {
        signals::send(tx, &stop)?;
    }
    tx.closed(ClosedKind::SwitchSet, format!("{scope}|{target}"));
    Ok(())
}

/// Lifts a stop. `false`: it was not set.
pub fn lift(tx: &Tx, target: &Target) -> Result<bool, StoreError> {
    let lifted = tx
        .prepare_cached("DELETE FROM switches WHERE scope = ?1 AND target = ?2")?
        .execute((target.scope(), target.text()))?;
    Ok(lifted > 0)
}

/// Who wants what from whom.
#[derive(Clone, Copy, Debug)]
pub struct Asking {
    pub user: Id<Usr>,
    pub key: Id<Key>,
    pub model: ModelId,
    /// `None`: no provider was chosen yet.
    pub provider: Option<ProviderId>,
    pub country: Option<Country>,
}

/// The stop that stands in the way of a request, read from the database at this moment. `reserve` asks this itself; ask
/// again before the same request goes to another provider.
pub fn standing(c: &Conn, who: &Asking) -> Result<Option<Switch>, StoreError> {
    // Nearly always nothing is set, and then one small question is enough.
    if !c.prepare_cached("SELECT EXISTS (SELECT 1 FROM switches)")?.query_row((), |r| r.get::<_, bool>(0))? {
        return Ok(None);
    }
    let targets = [
        Some(Target::All),
        Some(Target::Customer(who.user)),
        Some(Target::Key(who.key)),
        who.country.map(Target::Country),
        Some(Target::Model(who.model)),
        who.provider.map(Target::Provider),
        who.provider.map(|provider| Target::CustomerProvider(who.user, provider)),
    ];
    for target in targets.into_iter().flatten() {
        if let Some(switch) = get(c, &target)?
            && switch.is_in_force(c.now())
        {
            return Ok(Some(switch));
        }
    }
    Ok(None)
}

/// One stop, whether it is still in force or not.
pub fn get(c: &Conn, target: &Target) -> Result<Option<Switch>, StoreError> {
    let sql = "SELECT scope, target, reason, public_text, stop_running, until, set_by, set_at FROM switches
               WHERE scope = ?1 AND target = ?2";
    let found = c.prepare_cached(sql)?.query_row((target.scope(), target.text()), read).optional()?;
    Ok(found.flatten())
}

pub(crate) fn all(c: &Connection) -> Result<Vec<Switch>, StoreError> {
    let sql = "SELECT scope, target, reason, public_text, stop_running, until, set_by, set_at FROM switches
               ORDER BY set_at DESC, scope, target";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((), read)?.collect::<Result<Vec<_>, _>>()?;
    Ok(rows.into_iter().flatten().collect())
}

/// `None`: a target that this version cannot read. It is in the log, because a stop must not be overlooked.
fn read(row: &Row<'_>) -> rusqlite::Result<Option<Switch>> {
    let (scope, text): (Scope, String) = (row.get(0)?, row.get(1)?);
    let Some(target) = Target::parse(scope, &text) else {
        tracing::error!(%scope, text, "a switch has a target that cannot be read");
        return Ok(None);
    };
    Ok(Some(Switch {
        target,
        reason: row.get(2)?,
        public_text: row.get(3)?,
        stop_running: row.get(4)?,
        until: row.get(5)?,
        set_by: row.get(6)?,
        set_at: row.get(7)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_reads_back_and_fits_its_scope_only() {
        let (user, key) = (Id::random(), Id::random());
        let country = Country::parse("ID").unwrap();
        let targets = [
            Target::All,
            Target::Signup,
            Target::DeviceFlow,
            Target::Customer(user),
            Target::Key(key),
            Target::Model(ModelId(4)),
            Target::Provider(ProviderId(3)),
            Target::CustomerProvider(user, ProviderId(3)),
            Target::Country(country),
        ];
        let scopes: std::collections::BTreeSet<Scope> = targets.iter().map(Target::scope).collect();
        assert_eq!(scopes.len(), Scope::ALL.len(), "every scope has a target");
        for target in targets {
            assert_eq!(Target::parse(target.scope(), &target.text()), Some(target));
            assert_eq!(target.stop().is_none(), matches!(target.scope(), Scope::Signup | Scope::DeviceFlow));
        }
        assert_eq!(Target::parse(Scope::Customer, &key.to_string()), None);
        assert_eq!(Target::parse(Scope::All, "x"), None);
        assert_eq!(Target::parse(Scope::CustomerProvider, &user.to_string()), None);
        assert_eq!(Target::parse(Scope::Country, "Indonesia"), None);
        assert_eq!(Target::parse(Scope::Provider, "anthropic"), None);
    }

    #[test]
    fn each_stop_has_the_error_of_its_kind() {
        let user = Id::random();
        for (target, code) in [
            (Target::All, "service_paused"),
            (Target::Customer(user), "account_on_hold"),
            (Target::Key(Id::random()), "key_blocked"),
            (Target::Model(ModelId(1)), "model_paused"),
            (Target::Provider(ProviderId(1)), "model_unavailable"),
            (Target::CustomerProvider(user, ProviderId(1)), "model_unavailable"),
            (Target::Country(Country::parse("SG").unwrap()), "country_not_supported"),
        ] {
            assert_eq!(target.code().as_str(), code);
        }
    }
}
