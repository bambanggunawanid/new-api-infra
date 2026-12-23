//! Tokens that a customer makes by hand for a script.

use std::time::Duration;

use blance_common::{Id, Ms, Secret, Tok};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::{CapPeriod, Scope};
use blance_store::names::Word;
use blance_store::once::{self, Once, Wish};
use blance_vault::Domain;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::{Ended, LISTED, MOST, MadeKey, made_keys, read_scopes, write_scopes};
use crate::house::events::{event, kind};
use crate::house::keys::CONFIRMED_FOR_SECRETS;
use crate::house::standing::may_open;
use crate::house::{Field, KeyError};
use crate::text::plain;
use crate::{Accounts, Customer, TokenKind, Visit, new_token, shown_parts};

/// A token to be made.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct NewToken {
    pub name: String,
    pub scopes: Vec<Scope>,
    /// What all keys made with it may spend together. 0: it can make none.
    pub allowance: Micros,
    pub allowance_period: CapPeriod,
    /// 90 unless another number is chosen, at most 365.
    pub days: u32,
}

impl Default for NewToken {
    /// `keys:write` is a box that is not ticked (35-security.md 5).
    fn default() -> Self {
        Self {
            name: String::new(),
            scopes: vec![Scope::AccountRead, Scope::KeysRead],
            allowance: Micros::ZERO,
            allowance_period: CapPeriod::Month,
            days: 90,
        }
    }
}

/// A new token. Its secret is shown once and never again: only its hash is kept.
#[derive(Clone, Debug)]
pub struct TokenMade {
    pub id: Id<Tok>,
    pub secret: Secret<String>,
    pub expires_at: Ms,
}

/// A token in the list of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenView {
    pub id: Id<Tok>,
    pub name: String,
    pub last4: String,
    pub scopes: Vec<Scope>,
    pub allowance: Micros,
    pub allowance_period: CapPeriod,
    pub created_at: Ms,
    pub expires_at: Ms,
    pub last_used_at: Option<Ms>,
    /// `None`: it works. Ended ones are listed for 90 days.
    pub ended: Option<Ended>,
    /// What it made and what is not deleted. [`Accounts::stop_token_keys`] pauses all of them.
    pub keys: Vec<MadeKey>,
}

impl NewToken {
    fn check(&self) -> Result<(), KeyError> {
        let mut wrong = Vec::new();
        let name = &self.name;
        if name.is_empty() || name.chars().count() > 50 || name.chars().any(char::is_control) {
            wrong.push(Field::new("name", "Give the token a name of up to 50 characters."));
        }
        if self.scopes.is_empty() {
            wrong.push(Field::new("scopes", "Choose at least one thing the token may do."));
        }
        if self.allowance.is_negative() || self.allowance > MAX_AMOUNT {
            wrong.push(Field::new("allowance", "Enter an amount from 0 to Rp 1.000.000.000."));
        }
        if !(1..=365).contains(&self.days) {
            wrong.push(Field::new("days", "A token lasts 1 to 365 days."));
        }
        if wrong.is_empty() { Ok(()) } else { Err(KeyError::Wrong(wrong)) }
    }
}

impl Accounts {
    /// Makes a personal token. Needs a confirmation younger than 15 minutes. `once` is the hidden field of the form.
    pub async fn create_token(
        &self,
        visit: &Visit,
        new: NewToken,
        once: Option<String>,
    ) -> Result<TokenMade, KeyError> {
        let new = NewToken { name: plain(&new.name), ..new };
        new.check()?;
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let user = visit.customer.user;
                may_open(tx, &visit, CONFIRMED_FOR_SECRETS)?;
                let id = Id::<Tok>::random();
                if let Some(once) = &once {
                    let wish = Wish {
                        scope: "form:token",
                        actor: &visit.customer.id.to_string(),
                        token: &tx.vault().mac(Domain::FormToken, once.as_bytes()),
                        body_hash: &Sha256::digest(json!(new).to_string().as_bytes()).into(),
                    };
                    match once::first(tx, &wish, &id.to_string())? {
                        Once::First => {}
                        // Nobody can show it again: only its hash is there.
                        Once::Again { .. } => return Err(KeyError::AlreadyCreated(None)),
                        Once::Conflict => return Err(KeyError::IdempotencyConflict),
                    }
                }
                let sql =
                    "SELECT count(*) FROM personal_tokens WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2";
                let count: u32 = tx.prepare_cached(sql)?.query_row((user, tx.now()), |r| r.get(0))?;
                if count >= MOST {
                    return Err(KeyError::TooMany("This account has 50 tokens. Remove one that is not used any more."));
                }
                let secret = new_token(TokenKind::Personal);
                let expires_at = tx.now().plus(Duration::from_secs(u64::from(new.days) * 24 * 60 * 60));
                tx.prepare_cached(
                    "INSERT INTO personal_tokens (public_id, user_id, name, token_hash, shown_last4, scopes, allowance,
                                                  allowance_period, created_at, expires_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                )?
                .execute((
                    id,
                    user,
                    &new.name,
                    tx.vault().mac(Domain::Token, secret.expose().as_bytes()),
                    shown_parts(secret.expose()).1,
                    write_scopes(&new.scopes),
                    new.allowance,
                    Word(new.allowance_period),
                    tx.now(),
                    expires_at,
                ))?;
                let detail = json!({"id": id, "name": new.name});
                event(tx, user, kind::TOKEN_MADE, Some(&visit.network), &detail)?;
                Ok(TokenMade { id, secret, expires_at })
            })
            .await
    }

    /// Personal tokens that still work, newest first; then those that ended in the last 90 days.
    pub async fn tokens(&self, who: &Customer) -> Result<Vec<TokenView>, KeyError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = "SELECT public_id, name, shown_last4, scopes, allowance, allowance_period, created_at,
                                  expires_at, last_used_at, coalesce(ended_at, iif(expires_at <= ?2, expires_at, NULL)) AS ended,
                                  id
                           FROM personal_tokens WHERE user_id = ?1 AND (ended IS NULL OR ended > ?3)
                           ORDER BY ended IS NOT NULL, ended DESC, id DESC LIMIT 200";
                let mut keys = made_keys(c, user, TokenKind::Personal)?;
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map((user, c.now(), c.now().minus(LISTED)), |r| {
                    let (scopes, end, ended): (String, Ms, Option<Ms>) = (r.get(3)?, r.get(7)?, r.get(9)?);
                    Ok(TokenView {
                        // Whoever ends one does it before its time.
                        ended: ended.map(|at| Ended { at, by_time: at >= end }),
                        keys: keys.remove(&r.get(10)?).unwrap_or_default(),
                        id: r.get(0)?,
                        name: r.get(1)?,
                        last4: r.get(2)?,
                        scopes: read_scopes(&scopes),
                        allowance: r.get(4)?,
                        allowance_period: r.get::<_, Word<_>>(5)?.0,
                        created_at: r.get(6)?,
                        expires_at: r.get(7)?,
                        last_used_at: r.get(8)?,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }
}
