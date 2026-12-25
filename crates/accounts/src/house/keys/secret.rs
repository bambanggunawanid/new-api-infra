use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blance_common::{Id, Key as KeyRef, KeyId, Ms, Secret, UserId};
use blance_store::throttles::{self, Rule};
use blance_store::{Conn, StoreError, places};
use blance_vault::Purpose;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::{CONFIRMED_FOR_MORE, CONFIRMED_FOR_SECRETS, FRESH, KeyError, Row};
use crate::house::events::{event, kind};
use crate::house::standing::signed_in;
use crate::{Accounts, SessionId, Visit, key_hashes};

/// 20 keys an hour can be looked at in one account.
const REVEALS: Rule = Rule { most: 20, window: Duration::from_secs(3_600), block: Duration::from_secs(3_600) };

impl Accounts {
    /// Shows a key again (PAR-055, accounts.md 5.5). Needs a confirmation younger than 15 minutes, and is remembered. No
    /// token and no operator can do this.
    pub async fn reveal_key(&self, visit: &Visit, id: Id<KeyRef>) -> Result<Secret<String>, KeyError> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let user = visit.customer.user;
                signed_in(tx, &visit)?;
                let key = Row::of(tx, user, id)?;
                if !visit.confirmed(tx.now(), CONFIRMED_FOR_SECRETS) {
                    return Err(KeyError::ConfirmFirst);
                }
                let bucket = format!("reveal:{}", visit.customer.id);
                if let Some(wait) = throttles::get(tx, &bucket)?.and_then(|t| t.wait(tx.now())) {
                    return Err(KeyError::Wait(wait));
                }
                throttles::fail(tx, &bucket, REVEALS)?;
                tx.prepare_cached("UPDATE api_keys SET revealed_at = ?2 WHERE id = ?1")?
                    .execute((key.row, tx.now()))?;
                let detail = json!({"key_id": id, "key_name": key.name});
                event(tx, user, kind::KEY_REVEALED, Some(&visit.network), &detail)?;
                Ok(open(tx, key.row, user)?)
            })
            .await
    }

    /// The secret of a key that this session made on the website in the last 10 minutes, for the page that follows the form
    /// (50-web.md 0.4). Another session of the same account has to confirm like for every key. `None`: ask for a confirmation and call [`Accounts::reveal_key`].
    pub async fn fresh_key(&self, visit: &Visit, id: Id<KeyRef>) -> Result<Option<Secret<String>>, KeyError> {
        let is_own = self.house.fresh.is_of(id, &visit.session, self.store().now());
        let visit = visit.clone();
        self.store()
            .read(move |c| {
                let user = visit.customer.user;
                let key = Row::of(c, user, id)?;
                let sql = "SELECT created_at, kind = 'normal' FROM api_keys WHERE id = ?1";
                let (made, is_normal): (Ms, bool) =
                    c.prepare_cached(sql)?.query_row([key.row], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let from_the_website = is_normal && key.device.is_none() && key.token.is_none();
                let is_fresh = c.now().since(made) < FRESH && visit.confirmed(c.now(), CONFIRMED_FOR_MORE);
                if is_own && from_the_website && is_fresh { Ok(Some(open(c, key.row, user)?)) } else { Ok(None) }
            })
            .await
    }
}

/// Which session made which key a moment ago. In memory: when another server answers the next page, it asks for a
/// confirmation, like for every other key.
#[derive(Default)]
pub(crate) struct FreshKeys(Mutex<HashMap<Id<KeyRef>, (SessionId, Ms)>>);

impl FreshKeys {
    /// More new keys at once than that, and the oldest are forgotten.
    const MOST: usize = 10_000;

    pub fn add(&self, key: Id<KeyRef>, session: SessionId, now: Ms) {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.retain(|_, (_, at)| now.since(*at) < FRESH);
        if keys.len() >= Self::MOST
            && let Some(oldest) = keys.iter().min_by_key(|(_, (_, at))| *at).map(|(key, _)| *key)
        {
            keys.remove(&oldest);
        }
        // A form that is sent twice makes one key, and the first session keeps it.
        keys.entry(key).or_insert((session, now));
    }

    fn is_of(&self, key: Id<KeyRef>, session: &SessionId, now: Ms) -> bool {
        let keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        keys.get(&key).is_some_and(|(of, at)| of == session && now.since(*at) < FRESH)
    }
}

/// Opens the sealed secret of a key.
pub(super) fn open(c: &Conn, key: KeyId, user: UserId) -> Result<Secret<String>, StoreError> {
    let sql = "SELECT secret_enc FROM api_keys WHERE id = ?1 AND secret_enc IS NOT NULL";
    let sealed: Option<Vec<u8>> = c.prepare_cached(sql)?.query_row([key], |r| r.get(0)).optional()?;
    let sealed = sealed.ok_or(StoreError::NotFound("the key"))?;
    c.open_sealed_text(Purpose::Customer, &places::api_key(key, user), &sealed)
}

/// The row of the key that stands in a request. When it is not found, the data keys are loaded once more: another server
/// may have made a new one a moment ago (35-security.md 7).
pub fn find_key(c: &Conn, key: &Secret<String>) -> Result<Option<KeyId>, StoreError> {
    let vault = c.vault();
    let look = |hashes: Vec<[u8; 32]>| -> Result<Option<KeyId>, StoreError> {
        for hash in hashes {
            let sql = "SELECT id FROM api_keys WHERE lookup_hash = ?1";
            if let Some(row) = c.prepare_cached(sql)?.query_row([hash], |r| r.get(0)).optional()? {
                return Ok(Some(row));
            }
        }
        Ok(None)
    };
    if let Some(row) = look(key_hashes(&vault, key))? {
        return Ok(Some(row));
    }
    match c.newer_vault(&vault)? {
        Some(vault) => look(key_hashes(&vault, key)),
        None => Ok(None),
    }
}
