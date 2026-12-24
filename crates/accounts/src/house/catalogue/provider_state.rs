//! On, off, approved, deleted: what decides whether a provider serves anybody.

use blance_common::{Ms, ProviderId};
use blance_store::Conn;
use blance_store::names::{ProviderKeyState, ProviderState};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::provider::Row;
use crate::Accounts;
use crate::house::OpsError;
use crate::house::operators::{By, Told, needed_note};

/// What must be there before a provider may serve anybody.
pub(super) fn may_serve(c: &Conn, id: ProviderId) -> Result<(), OpsError> {
    let row = Row::find(c, id)?;
    if row.countries == "[]" {
        return Err(OpsError::refused("Say which countries may use this provider first."));
    }
    if row.countries != r#"["*"]"# && row.policy_date.is_none() {
        return Err(OpsError::refused("Write the date of the policy that the list of countries comes from first."));
    }
    let sql = "SELECT EXISTS (SELECT 1 FROM provider_keys WHERE provider_id = ?1 AND state = 'on')";
    if c.prepare_cached(sql)?.query_row([id], |r| r.get(0))? {
        return Ok(());
    }
    Err(OpsError::refused("Add a key first."))
}

impl Accounts {
    /// Records where the provider has allowed resale, or takes the record back (`None`). Until it is there only internal
    /// accounts are served. Needs a fresh code and a note.
    pub async fn approve_provider(
        &self,
        by: By,
        id: ProviderId,
        seen: Ms,
        reference: Option<String>,
        note: String,
    ) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?.seen(seen)?;
            let reference = reference.map(|text| text.trim().to_owned());
            if reference.as_ref().is_some_and(|text| !(3..=300).contains(&text.chars().count())) {
                return Err(OpsError::wrong("approval", "Write where the approval is kept, 3 to 300 characters."));
            }
            let note = needed_note(tx, None, &note)?;
            acting.stepped()?;
            let who = reference.as_ref().map(|_| (tx.now(), acting.name()));
            tx.prepare_cached(
                "UPDATE providers SET approval_ref = ?2, approval_at = ?3, approval_by = ?4 WHERE id = ?1",
            )?
            .execute((id, &reference, who.as_ref().map(|w| w.0), who.as_ref().map(|w| &w.1)))?;
            row.touch(tx)?;
            let told = Told::change(json!({"approval": row.approval_ref}), json!({"approval": reference})).noted(note);
            acting.log(tx, "provider.approval", ("provider", &row.target()), told)
        })
        .await
    }

    /// Switches a provider on. It needs a key, countries and the date of their policy.
    /// Staff may do it when they have switched it off themselves.
    pub async fn switch_provider_on(&self, by: By, id: ProviderId) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let row = Row::find(tx, id)?;
            acting.may_undo(tx, "provider.off", ("provider", &row.target()), ProviderState::On.as_str())?;
            // Without another key those that were refused get a new chance: this is also the button "Reset" after a repair
            // (PAR-153). Beside a new key that works an old one stays refused.
            let sql =
                "UPDATE provider_keys SET state = 'on', last_error = NULL WHERE provider_id = ?1 AND state = 'failed'
                       AND NOT EXISTS (SELECT 1 FROM provider_keys WHERE provider_id = ?1 AND state = 'on')";
            let retried = tx.prepare_cached(sql)?.execute([id])?;
            acting.is_a_change(row.state != ProviderState::On || retried > 0)?;
            may_serve(tx, id)?;
            row.set_state(tx, ProviderState::On, None)?;
            let told = Told::change(json!({"state": row.state}), json!({"state": "on"}));
            acting.log(tx, "provider.on", ("provider", &row.target()), told)
        })
        .await
    }

    /// Switches a provider off (PAR-150). Everybody who runs the service may do that; running requests finish. To end those
    /// too, set a stop.
    pub async fn switch_provider_off(&self, by: By, id: ProviderId, reason: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let row = Row::find(tx, id)?;
            acting.is_a_change(row.state != ProviderState::Off)?;
            let note = needed_note(tx, None, &reason)?;
            let reason: String = reason.trim().chars().take(300).collect();
            row.set_state(tx, ProviderState::Off, Some(&reason))?;
            let told = Told::change(json!({"state": row.state}), json!({"state": "off"})).noted(note);
            acting.log(tx, "provider.off", ("provider", &row.target()), told)
        })
        .await
    }

    /// Deletes a provider (PAR-150): keys wiped, routes gone. The row stays, because old requests name it. `typed` is its name
    /// as the operator typed it.
    pub async fn delete_provider(&self, by: By, id: ProviderId, typed: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?;
            if typed.trim() != row.name {
                return Err(OpsError::wrong("typed", "Type the name of the provider exactly."));
            }
            acting.stepped()?;
            let keys = tx.prepare_cached("DELETE FROM provider_keys WHERE provider_id = ?1")?.execute([id])?;
            let routes = tx.prepare_cached("DELETE FROM routes WHERE provider_id = ?1")?.execute([id])?;
            row.set_state(tx, ProviderState::Deleted, None)?;
            let told =
                Told::change(json!({"name": row.name, "keys": keys, "routes": routes}), json!({"state": "deleted"}));
            acting.log(tx, "provider.deleted", ("provider", &row.target()), told)
        })
        .await
    }

    /// What a test of a provider's key has found: the relay asks the provider, this writes the answer down (PAR-147).
    /// Owners only: a refused key serves nobody any more. The log gets a line when the key works from now on, or does not.
    pub async fn provider_key_answered(&self, by: By, key: i64, problem: Option<String>) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let sql = "SELECT provider_id, shown_last4, state FROM provider_keys WHERE id = ?1";
            let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
            let found: Option<(ProviderId, String, ProviderKeyState)> =
                tx.prepare_cached(sql)?.query_row([key], read).optional()?;
            let (provider, last4, old) = found.ok_or(OpsError::NotFound("The key"))?;
            let new = match (old, &problem) {
                (ProviderKeyState::Off, _) => ProviderKeyState::Off,
                (_, None) => ProviderKeyState::On,
                (_, Some(_)) => ProviderKeyState::Failed,
            };
            let problem: Option<String> = problem.map(|text| text.chars().take(300).collect());
            tx.prepare_cached(
                "UPDATE provider_keys SET state = ?2, last_ok_at = CASE WHEN ?3 IS NULL THEN ?4 ELSE last_ok_at END,
                        last_error = ?3 WHERE id = ?1",
            )?
            .execute((key, new, &problem, tx.now()))?;
            if new == old {
                return Ok(());
            }
            let told = Told::change(json!({"ends_in": last4, "state": old}), json!({"state": new, "error": problem}));
            acting.log(tx, "provider_key.tested", ("provider", &provider.0.to_string()), told)
        })
        .await
    }
}
