use blance_common::{Id, Key as KeyRef, KeyId, Ms, Secret, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Key, KeyKind, NewKey};
use blance_store::ledger::{self, AddKey};
use blance_store::names::AccountState;
use blance_store::once::{self, Once, Wish};
use blance_store::{Conn, StoreError, Tx, facts};
use blance_tiles::Slot;
use blance_vault::Domain;
use rusqlite::OptionalExtension as _;
use sha2::{Digest as _, Sha256};

use super::{Door, FRESH, Field, KeyError, limits, secret};
use crate::house::events::{self, kind};
use crate::house::standing::{account_state, signed_in};
use crate::{Accounts, TokenKind, Visit, new_token, shown_parts};

/// A new key, with its secret.
#[derive(Clone, Debug)]
pub struct KeyMade {
    pub key: Key,
    pub secret: Secret<String>,
    /// `false`: the same form or `Idempotency-Key` had made it before.
    pub is_new: bool,
}

/// The key that pays for the page "Try".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaygroundKey {
    pub row: KeyId,
    pub id: Id<KeyRef>,
}

/// Everything a key is made from, checked already.
pub(crate) struct Recipe {
    pub user: UserId,
    pub kind: KeyKind,
    pub name: String,
    pub cap: Micros,
    pub period: CapPeriod,
    pub models: Option<Vec<String>>,
    pub addresses: Option<Vec<String>>,
    pub expires_at: Option<Ms>,
    pub device: Option<i64>,
    pub token: Option<i64>,
}

impl Recipe {
    pub(crate) const fn new(user: UserId, kind: KeyKind, name: String, cap: Micros, period: CapPeriod) -> Self {
        Self {
            user,
            kind,
            name,
            cap,
            period,
            models: None,
            addresses: None,
            expires_at: None,
            device: None,
            token: None,
        }
    }
}

/// Makes a key with a new secret and the first tile that this customer's keys do not use yet.
pub(crate) fn make(tx: &Tx, recipe: Recipe, id: Id<KeyRef>) -> Result<(KeyId, Secret<String>), KeyError> {
    let sql = "SELECT tile FROM api_keys WHERE user_id = ?1 AND state <> 'deleted'";
    let mut statement = tx.prepare_cached(sql)?;
    let used = statement.query_map([recipe.user], |r| r.get(0).map(Slot))?.collect::<Result<Vec<_>, _>>()?;
    let most = tx.settings().keys.max;
    if u32::try_from(used.len()).unwrap_or(u32::MAX) >= most {
        return Err(KeyError::TooManyKeys { most });
    }
    let secret = new_token(TokenKind::ApiKey);
    let (shown_prefix, shown_last4) = shown_parts(secret.expose());
    let row = ledger::add_key(
        tx,
        &AddKey {
            id,
            user: recipe.user,
            kind: recipe.kind,
            name: recipe.name,
            tile: Slot::free(&used).0,
            secret: secret.clone(),
            shown_prefix,
            shown_last4,
            cap: recipe.cap,
            period: recipe.period,
            expires_at: recipe.expires_at,
            models: recipe.models,
            addresses: recipe.addresses,
            device: recipe.device,
            token: recipe.token,
            spent: Micros::ZERO,
        },
    )?;
    Ok((row, secret))
}

impl Accounts {
    /// Makes a key (PAR-051 to PAR-055). `once` is the hidden field `_once` or the header `Idempotency-Key`: a second
    /// call with it gives the first key again.
    pub async fn create_key(
        &self,
        door: impl Into<Door>,
        new: NewKey,
        once: Option<String>,
    ) -> Result<KeyMade, KeyError> {
        let door = door.into();
        let session = if let Door::Page(visit) = &door { Some(visit.session.clone()) } else { None };
        let made = self.store().write(move |tx| create(tx, &door, &new, once.as_deref())).await?;
        if let Some(session) = session {
            self.house.fresh.add(made.key.id, session, self.store().now());
        }
        Ok(made)
    }

    /// The key of the page "Try", made at its first use with the cap from the settings, for each month (PAR-099). It asks
    /// for no confirmation: its cap is the operators' and small.
    pub async fn playground_key(&self, visit: &Visit) -> Result<PlaygroundKey, KeyError> {
        let user = visit.customer.user;
        let find = move |c: &Conn| -> Result<Option<PlaygroundKey>, KeyError> {
            let sql = "SELECT id, public_id FROM api_keys
                       WHERE user_id = ?1 AND kind = 'playground' AND state <> 'deleted'";
            let read = |r: &rusqlite::Row<'_>| Ok(PlaygroundKey { row: r.get(0)?, id: r.get(1)? });
            Ok(c.prepare_cached(sql)?.query_row([user], read).optional()?)
        };
        if let Some(key) = self.store().read(find).await? {
            return Ok(key);
        }
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                if let Some(key) = find(tx)? {
                    return Ok(key);
                }
                signed_in(tx, &visit)?;
                if account_state(tx, user)? != AccountState::Active {
                    return Err(KeyError::OnHold);
                }
                let cap = Micros::rupiah(tx.settings().playground.cap_idr);
                let recipe = Recipe::new(user, KeyKind::Playground, "Playground".to_owned(), cap, CapPeriod::Month);
                let id = Id::random();
                let (row, _) = make(tx, recipe, id)?;
                Ok(PlaygroundKey { row, id })
            })
            .await
    }
}

fn create(tx: &Tx, door: &Door, new: &NewKey, once: Option<&str>) -> Result<KeyMade, KeyError> {
    let door = &door.checked(tx)?;
    let id = Id::random();
    if let Some(token) = once {
        match remember(tx, door, new, token, id)? {
            Once::First => {}
            Once::Again { answer, at } => return again(tx, door.user(), &answer, at),
            Once::Conflict => return Err(KeyError::IdempotencyConflict),
        }
    }
    let recipe = check(tx, door, new)?;
    let name = recipe.name.clone();
    let (row, secret) = make(tx, recipe, id)?;
    door.may_widen(tx, None)?;
    events::tell_key(tx, door.user(), kind::KEY_MADE, door.network(), (id, &name), "made", door.name())?;
    Ok(KeyMade { key: facts::key(tx, row)?, secret, is_new: true })
}

/// Checks every field, so that a form shows all its errors at once.
fn check(tx: &Tx, door: &Door, new: &NewKey) -> Result<Recipe, KeyError> {
    let mut wrong: Vec<Field> = Vec::new();
    let mut note = |field: Field| wrong.push(field);
    let name = limits::name(&new.name).map_err(&mut note).unwrap_or_default();
    if let Some(cap) = new.cap_idr_micro {
        limits::check_cap(cap).unwrap_or_else(&mut note);
    }
    let models = new.models.as_ref().map(|list| limits::models(tx, list, &[])).transpose().map_err(&mut note);
    let addresses = new.addresses.as_ref().map(|list| limits::addresses(list)).transpose().map_err(&mut note);
    let expires_at = new.expires_at.map(|at| limits::expires(at, tx.now())).transpose().map_err(&mut note);
    let (Some(cap), Ok(models), Ok(addresses), Ok(expires_at), true) =
        (new.cap_idr_micro, models, addresses, expires_at, wrong.is_empty())
    else {
        return Err(if wrong.is_empty() { KeyError::CapRequired } else { KeyError::Wrong(wrong) });
    };
    let (device, token) = match door {
        Door::Page(_) => (None, None),
        Door::Program(grant) => grant.holder.rows(),
    };
    let recipe = Recipe::new(door.user(), KeyKind::Normal, name, cap, new.cap_period);
    Ok(Recipe { models, addresses, expires_at, device, token, ..recipe })
}

fn remember(tx: &Tx, door: &Door, new: &NewKey, token: &str, id: Id<KeyRef>) -> Result<Once, KeyError> {
    if token.is_empty() || token.len() > 200 {
        return Err(KeyError::wrong("Idempotency-Key", "Use 1 to 200 characters as Idempotency-Key."));
    }
    let body = serde_json::to_vec(new).map_err(|e| StoreError::Unreadable(e.to_string()))?;
    let wish = Wish {
        scope: if matches!(door, Door::Page(_)) { "form:key" } else { "api:key" },
        actor: &door.actor(),
        token: &tx.vault().mac(Domain::FormToken, token.as_bytes()),
        body_hash: &Sha256::digest(&body).into(),
    };
    Ok(once::first(tx, &wish, &id.to_string())?)
}

/// The key that the same wish made before. Its secret is opened from its own row, and only while it is fresh.
fn again(tx: &Tx, user: UserId, answer: &str, at: Ms) -> Result<KeyMade, KeyError> {
    let id: Id<KeyRef> = answer.parse().map_err(|_| StoreError::Unreadable("once.answer".to_owned()))?;
    let sql = "SELECT id FROM api_keys WHERE public_id = ?1 AND user_id = ?2 AND state <> 'deleted'";
    let row: Option<KeyId> = tx.prepare_cached(sql)?.query_row((id, user), |r| r.get(0)).optional()?;
    match row {
        Some(row) if tx.now().since(at) < FRESH => {
            Ok(KeyMade { key: facts::key(tx, row)?, secret: secret::open(tx, row, user)?, is_new: false })
        }
        row => Err(KeyError::AlreadyCreated(row.map(|_| id))),
    }
}
