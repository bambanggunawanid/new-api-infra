//! Emergency stops as the operators set and lift them (accounts.md 15). Setting one is fast: a reason, and nothing else.
//! Lifting one needs a fresh code; staff lift only what they have set (30-accounts.md 12).

use blance_shapes::Notice;
use blance_store::outbox::{self, To};
use blance_store::switches::{self, NewSwitch, Switch, Target};
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::OpsError;
use super::operators::{By, Told, needed_note};
use crate::Accounts;

fn facts(switch: &Switch) -> Value {
    json!({"stop_running": switch.stop_running, "until": switch.until, "set_by": switch.set_by})
}

/// Whether the thing exists. A stop for something that is not there would only look like one.
pub(crate) fn exists(c: &Conn, target: &Target) -> Result<bool, StoreError> {
    let has = |sql: &str, id: &dyn rusqlite::ToSql| -> Result<bool, StoreError> {
        Ok(c.prepare_cached(sql)?.query_row([id], |_| Ok(())).optional()?.is_some())
    };
    Ok(match target {
        Target::All | Target::Signup | Target::DeviceFlow | Target::Country(_) => true,
        Target::Customer(user) => has("SELECT 1 FROM users WHERE public_id = ?1", user)?,
        Target::Key(key) => has("SELECT 1 FROM api_keys WHERE public_id = ?1", key)?,
        Target::Model(model) => has("SELECT 1 FROM models WHERE id = ?1", model)?,
        Target::Provider(provider) => has("SELECT 1 FROM providers WHERE id = ?1", provider)?,
        Target::CustomerProvider(user, provider) => {
            has("SELECT 1 FROM users WHERE public_id = ?1", user)?
                && has("SELECT 1 FROM providers WHERE id = ?1", provider)?
        }
    })
}

impl Accounts {
    /// Sets a stop, or replaces the one with the same target. It holds from the next request on; with `stop_running` every
    /// server also ends what runs, within a second. Everybody who runs the service is told.
    pub async fn set_switch(&self, by: By, switch: NewSwitch) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let switch = NewSwitch { reason: switch.reason.trim().to_owned(), ..switch };
            if switch.reason.chars().count() < 3 || switch.reason.chars().count() > 500 {
                return Err(OpsError::wrong("reason", "Write the reason, 3 to 500 characters."));
            }
            if switch.public_text.as_ref().is_some_and(|text| text.chars().count() > 300) {
                return Err(OpsError::wrong("public_text", "Use at most 300 characters. Customers read this."));
            }
            if switch.until.is_some_and(|until| until <= tx.now()) {
                return Err(OpsError::wrong("until", "Choose a time in the future, or leave it empty."));
            }
            if !exists(tx, &switch.target)? {
                return Err(OpsError::NotFound("The thing to stop"));
            }
            let before = switches::get(tx, &switch.target)?;
            // Otherwise staff could replace the stop of somebody else and lift it as their own.
            if before.as_ref().is_some_and(|old| old.set_by != acting.name() && old.is_in_force(tx.now())) {
                acting.owner()?;
            }
            switches::set(tx, &switch, &acting.name())?;
            let (scope, target) = (switch.target.scope().to_string(), switch.target.text());
            let note = needed_note(tx, None, &switch.reason)?;
            let after = switches::get(tx, &switch.target)?.as_ref().map(facts);
            let told = Told { before: before.as_ref().map(facts), after, note: Some(note), amount: None };
            acting.log(tx, "switch.set", ("switch", &format!("{scope}|{target}")), told)?;
            let dedupe = format!("switch:{scope}|{target}:{}", tx.now().get());
            let notice = Notice::SwitchSet { scope, target, by: acting.name(), reason: switch.reason };
            outbox::push(tx, To::Operators, &notice, &dedupe)?;
            Ok(())
        })
        .await
    }

    /// Lifts a stop. `false`: it was not set.
    pub async fn lift_switch(&self, by: By, target: Target, note: String) -> Result<bool, OpsError> {
        self.act(by, move |tx, acting| {
            let Some(before) = switches::get(tx, &target)? else { return Ok(false) };
            if before.set_by != acting.name() {
                acting.owner()?;
            }
            let note = needed_note(tx, None, &note)?;
            acting.stepped()?;
            switches::lift(tx, &target)?;
            let id = format!("{}|{}", target.scope(), target.text());
            let told = Told { before: Some(facts(&before)), note: Some(note), ..Told::default() };
            acting.log(tx, "switch.lifted", ("switch", &id), told)?;
            Ok(true)
        })
        .await
    }
}
