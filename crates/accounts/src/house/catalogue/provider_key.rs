use blance_common::{ProviderId, Secret};
use blance_store::names::{ProviderKeyState, ProviderState};
use blance_store::{Tx, places};
use blance_vault::Purpose;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::provider::Row;
use crate::Accounts;
use crate::house::OpsError;
use crate::house::operators::{By, Told};

/// Keys of one provider, at most.
const MOST: u32 = 20;

/// A key of a provider as the operator typed it. Nobody can read it again (PAR-145).
#[derive(Clone, Debug)]
pub struct NewProviderKey {
    pub label: String,
    pub secret: Secret<String>,
}

/// Seals a key for the provider's address and stores it.
pub(super) fn insert(tx: &Tx, provider: ProviderId, base_url: &str, key: &NewProviderKey) -> Result<i64, OpsError> {
    let secret = key.secret.expose().trim();
    let is_right = (8..=1_000).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic());
    if !is_right {
        return Err(OpsError::wrong("key", "This does not look like a key. Copy it again, without spaces."));
    }
    if key.label.chars().count() > 60 {
        return Err(OpsError::wrong("label", "Use at most 60 characters for the label."));
    }
    let sql = "SELECT count(*) FROM provider_keys WHERE provider_id = ?1";
    if tx.prepare_cached(sql)?.query_row([provider], |r| r.get::<_, u32>(0))? >= MOST {
        return Err(OpsError::refused("A provider has at most 20 keys. Remove one first."));
    }
    // The sealed value names its own row, so the number is needed first. It is larger than any that was used before for an
    // open provider; a number that comes back belongs to another provider, and its old value would not open there.
    let sql = "SELECT coalesce(max(id), 0) + 1 FROM provider_keys";
    let id: i64 = tx.prepare_cached(sql)?.query_row((), |r| r.get(0))?;
    let sealed = tx.seal(Purpose::Provider, &places::provider_key(id, base_url)?, secret.as_bytes())?;
    tx.prepare_cached(
        "INSERT INTO provider_keys (id, provider_id, label, secret_enc, shown_last4, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute((id, provider, key.label.trim(), sealed, &secret[secret.len() - 4..], tx.now()))?;
    Ok(id)
}

fn find(tx: &Tx, id: i64) -> Result<(Row, String, ProviderKeyState), OpsError> {
    let sql = "SELECT provider_id, shown_last4, state FROM provider_keys WHERE id = ?1";
    let found = tx.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    let (provider, last4, state) = found.ok_or(OpsError::NotFound("The key"))?;
    Ok((Row::find(tx, provider)?, last4, state))
}

/// A provider that is on keeps at least one key that works; otherwise it only looks as if it served.
fn keeps_a_key(tx: &Tx, row: &Row) -> Result<(), OpsError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM provider_keys WHERE provider_id = ?1 AND state = 'on')";
    let has_one: bool = tx.prepare_cached(sql)?.query_row([row.id], |r| r.get(0))?;
    if has_one || row.state != ProviderState::On {
        return Ok(());
    }
    Err(OpsError::refused("This is the last key that works. Add another one, or switch the provider off first."))
}

impl Accounts {
    /// Adds a key to a provider. Needs a fresh code.
    pub async fn add_provider_key(&self, by: By, id: ProviderId, key: NewProviderKey) -> Result<i64, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?;
            acting.stepped()?;
            let new = insert(tx, id, &row.base_url, &key)?;
            row.touch(tx)?;
            let last4: String = tx
                .prepare_cached("SELECT shown_last4 FROM provider_keys WHERE id = ?1")?
                .query_row([new], |r| r.get(0))?;
            let told = Told::new(json!({"key": format!("changed, ends in {last4}")}));
            acting.log(tx, "provider_key.added", ("provider", &row.target()), told)?;
            Ok(new)
        })
        .await
    }

    /// Uses a key or leaves it out for a while.
    pub async fn switch_provider_key(&self, by: By, key: i64, on: bool) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let (row, last4, old) = find(tx, key)?;
            let new = if on { ProviderKeyState::On } else { ProviderKeyState::Off };
            acting.is_a_change(old != new)?;
            tx.prepare_cached("UPDATE provider_keys SET state = ?2, last_error = NULL WHERE id = ?1")?
                .execute((key, new))?;
            keeps_a_key(tx, &row)?;
            row.touch(tx)?;
            let told = Told::change(json!({"ends_in": last4, "state": old}), json!({"state": new}));
            acting.log(tx, "provider_key.switched", ("provider", &row.target()), told)
        })
        .await
    }

    /// Wipes a key. Needs a fresh code.
    pub async fn remove_provider_key(&self, by: By, key: i64) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let (row, last4, _) = find(tx, key)?;
            acting.stepped()?;
            tx.prepare_cached("DELETE FROM provider_keys WHERE id = ?1")?.execute([key])?;
            keeps_a_key(tx, &row)?;
            row.touch(tx)?;
            let told = Told { before: Some(json!({"ends_in": last4})), ..Told::default() };
            acting.log(tx, "provider_key.removed", ("provider", &row.target()), told)
        })
        .await
    }
}
