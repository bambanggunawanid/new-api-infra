//! What a linked Telegram user can do through the bot. The bot names the user by the number that Telegram gave; the text of
//! a button is never trusted.

use std::time::Duration;

use blance_common::{Country, Id, Key as KeyRef, KeyId, Ms, Tgl};
use blance_money::Micros;
pub use blance_shapes::GuestChange;
use blance_shapes::{CapPeriod, Key, PausedKey, TelegramSettings, TelegramUser};
use blance_store::names::{KeyStatus, Language, LinkState, StateBy, Word};
use blance_store::{Conn, StoreError, Tx, ledger};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::{Linked, end, fresh_country, is_linked};
use crate::house::KeyError;
use crate::house::events::{event, kind};
use crate::house::keys::{FROM_TELEGRAM, Row, pause, show};
use crate::house::standing::account_state;
use crate::{AccountState, Accounts, Customer};

/// Undo works this long after a pause.
const UNDO: Duration = Duration::from_secs(10 * 60);

/// A Telegram user with a link that works, and the customer behind it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Guest {
    pub customer: Customer,
    pub link: Id<Tgl>,
    /// The key that pays for the chat. `None`: the customer has deleted it.
    pub key: Option<(KeyId, Id<KeyRef>)>,
    /// The country for the rules of a provider. It counts for 90 days after Allow was pressed.
    pub country: Option<Country>,
    pub model: Option<String>,
    row: i64,
}

impl Accounts {
    /// The customer behind a Telegram user. Nothing works before the link is `linked`, or while the account is on hold.
    pub async fn telegram_guest(&self, telegram_user_id: i64) -> Result<Guest, KeyError> {
        self.store()
            .read(move |c| {
                let guest = find(c, telegram_user_id)?.ok_or(KeyError::NotFound)?;
                match guest.customer.state {
                    AccountState::Active => Ok(guest),
                    _ => Err(KeyError::OnHold),
                }
            })
            .await
    }

    /// How a Telegram user stands: linked, claimed only, or unknown (`None`).
    pub async fn telegram_user(&self, telegram_user_id: i64) -> Result<Option<TelegramUser>, StoreError> {
        self.store().read(move |c| describe(c, telegram_user_id, None)).await
    }

    /// Changes language, model and which notices come to Telegram.
    pub async fn change_guest(&self, guest: &Guest, change: GuestChange) -> Result<(), KeyError> {
        let guest = guest.clone();
        self.store()
            .write(move |tx| {
                still_linked(tx, &guest)?;
                if let Some(language) = &change.language {
                    let language = Language::parse(language)
                        .ok_or_else(|| KeyError::wrong("language", "The languages are en and id."))?;
                    tx.prepare_cached("UPDATE telegram_links SET language = ?2 WHERE id = ?1")?
                        .execute((guest.row, language))?;
                }
                if let Some(model) = &change.model {
                    if tx.catalogue().model(model).is_none() {
                        return Err(KeyError::wrong("model", "This model does not exist here."));
                    }
                    tx.prepare_cached("UPDATE telegram_links SET model = ?2 WHERE id = ?1")?
                        .execute((guest.row, model))?;
                }
                if let Some(wishes) = change.notices {
                    let sql = "SELECT notices FROM users WHERE id = ?1";
                    let old: String = tx.prepare_cached(sql)?.query_row([guest.customer.user], |r| r.get(0))?;
                    tx.prepare_cached("UPDATE users SET notices = ?2 WHERE id = ?1")?
                        .execute((guest.customer.user, with_wishes(&old, wishes)))?;
                }
                Ok(())
            })
            .await
    }

    /// Pauses any key of the account from the bot. [`Accounts::undo_pause`] takes it back for 10 minutes, unless the key was
    /// paused already by somebody else.
    pub async fn pause_from_telegram(&self, guest: &Guest, id: Id<KeyRef>) -> Result<PausedKey, KeyError> {
        let guest = guest.clone();
        self.store()
            .write(move |tx| {
                still_linked(tx, &guest)?;
                let user = guest.customer.user;
                let key = Row::of(tx, user, id)?;
                if pause(tx, key.row, id, StateBy::Customer, Some(&by(&guest)))? {
                    let detail = json!({"key_id": id, "key_name": key.name, "by": "Telegram"});
                    event(tx, user, kind::KEY_PAUSED, None, &detail)?;
                }
                let sql =
                    "SELECT state = 'paused' AND state_reason IS ?2 AND state_at > ?3 FROM api_keys WHERE id = ?1";
                let since = tx.now().minus(UNDO);
                let can_undo = tx.prepare_cached(sql)?.query_row((key.row, by(&guest), since), |r| r.get(0))?;
                Ok(PausedKey { key: show(tx, user, key.row)?, can_undo })
            })
            .await
    }

    /// Resumes a key, but only one that this Telegram user has paused in the last 10 minutes. Everything else is resumed on
    /// the website. A key that works stays as it is.
    pub async fn undo_pause(&self, guest: &Guest, id: Id<KeyRef>) -> Result<Key, KeyError> {
        let guest = guest.clone();
        self.store()
            .write(move |tx| {
                still_linked(tx, &guest)?;
                let user = guest.customer.user;
                let key = Row::of(tx, user, id)?;
                let sql = "UPDATE api_keys SET state = 'active', state_reason = NULL, state_at = ?2, updated_at = ?2,
                                  version = version + 1
                           WHERE id = ?1 AND state = 'paused' AND state_reason = ?3 AND state_at > ?4";
                let since = tx.now().minus(UNDO);
                let is_done = tx.prepare_cached(sql)?.execute((key.row, tx.now(), by(&guest), since))? == 1;
                // It may work already: somebody pressed Undo twice, or the answer to the first time was lost.
                if !is_done && key.status != KeyStatus::Active {
                    return Err(KeyError::ConfirmInBrowser(Some(id)));
                }
                Ok(show(tx, user, key.row)?)
            })
            .await
    }

    /// Disconnects from the bot's side: the link and its key end at once.
    pub async fn leave_telegram(&self, guest: &Guest) -> Result<(), StoreError> {
        let guest = guest.clone();
        self.store()
            .write(move |tx| {
                if !is_linked(tx, guest.row)? {
                    return Ok(());
                }
                let link = Linked { row: guest.row, id: guest.link, user: guest.customer.user, key: guest.key };
                end(tx, &link, "left_in_telegram", None)
            })
            .await
    }

    /// The person writes to the bot again after having blocked it: notices may come again.
    pub async fn telegram_is_back(&self, telegram_user_id: i64) -> Result<(), StoreError> {
        self.store()
            .write(move |tx| {
                let sql = "UPDATE telegram_links SET blocked_at = NULL
                           WHERE telegram_user_id = ?1 AND state = 'linked' AND blocked_at IS NOT NULL";
                tx.prepare_cached(sql)?.execute([telegram_user_id])?;
                Ok(())
            })
            .await
    }
}

/// Stands in `api_keys.state_reason`, so that the bot can take back its own pause and no other.
fn by(guest: &Guest) -> String {
    format!("{FROM_TELEGRAM}{}", guest.link)
}

/// A guest was read a moment ago. Since then the customer may have disconnected them.
fn still_linked(tx: &Tx, guest: &Guest) -> Result<(), KeyError> {
    if !is_linked(tx, guest.row)? {
        return Err(KeyError::NotFound);
    }
    if account_state(tx, guest.customer.user)? == blance_store::names::AccountState::Active {
        Ok(())
    } else {
        Err(KeyError::OnHold)
    }
}

fn find(c: &Conn, telegram_user_id: i64) -> Result<Option<Guest>, KeyError> {
    let sql = "SELECT l.id, l.public_id, l.user_id, l.country, l.linked_at, l.model, k.id, k.public_id
               FROM telegram_links l LEFT JOIN api_keys k ON k.id = l.api_key_id AND k.state <> 'deleted'
               WHERE l.telegram_user_id = ?1 AND l.state = 'linked'";
    type Found = (i64, Id<Tgl>, blance_common::UserId, Option<Country>, Option<Ms>, Option<String>);
    let found = c
        .prepare_cached(sql)?
        .query_row([telegram_user_id], |r| {
            let link: Found = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?);
            let key: (Option<KeyId>, Option<Id<KeyRef>>) = (r.get(6)?, r.get(7)?);
            Ok((link, key.0.zip(key.1)))
        })
        .optional()?;
    let Some(((row, link, user, country, linked_at, model), key)) = found else { return Ok(None) };
    let customer = Customer::load(c, user)?.ok_or(KeyError::NotFound)?;
    let country = fresh_country(country, linked_at, c.now());
    Ok(Some(Guest { customer, link, key, country, model, row }))
}

/// `only`: this link and no other. Somebody who is moving to another account has two for a while.
pub(super) fn describe(c: &Conn, telegram_user_id: i64, only: Option<i64>) -> Result<Option<TelegramUser>, StoreError> {
    let sql = "SELECT l.public_id, l.state, u.state, l.language, u.time_zone, l.model, k.id, k.public_id, l.cap,
                      l.cap_period, u.notices, l.blocked_at IS NOT NULL
               FROM telegram_links l JOIN users u ON u.id = l.user_id
               LEFT JOIN api_keys k ON k.id = l.api_key_id AND k.state <> 'deleted'
               WHERE l.telegram_user_id = ?1 AND (l.state = 'linked' OR (l.state = 'claimed' AND l.code_expires_at > ?2))
                     AND (?3 IS NULL OR l.id = ?3)
               ORDER BY l.state = 'linked' DESC, l.id DESC LIMIT 1";
    let found = c
        .prepare_cached(sql)?
        .query_row((telegram_user_id, c.now(), only), |r| {
            let (state, account): (LinkState, blance_store::names::AccountState) = (r.get(1)?, r.get(2)?);
            let notices: String = r.get(10)?;
            let user = TelegramUser {
                link_id: r.get(0)?,
                linked: state == LinkState::Linked,
                active: account == blance_store::names::AccountState::Active,
                language: r.get(3)?,
                time_zone: r.get(4)?,
                model: r.get(5)?,
                key_id: r.get(7)?,
                cap_idr_micro: r.get(8)?,
                cap_period: r.get::<_, Word<CapPeriod>>(9)?.0,
                spent_idr_micro: Micros::ZERO,
                notices: wishes(&notices),
                blocked: r.get(11)?,
                waiting: Vec::new(),
            };
            Ok((user, r.get::<_, Option<KeyId>>(6)?))
        })
        .optional()?;
    let Some((mut user, key)) = found else { return Ok(None) };
    let sql = "SELECT public_id FROM telegram_links
               WHERE telegram_user_id = ?1 AND state = 'claimed' AND code_expires_at > ?2 ORDER BY id DESC LIMIT 10";
    let mut waiting = c.prepare_cached(sql)?;
    let waiting = waiting.query_map((telegram_user_id, c.now()), |r| r.get(0))?;
    user.waiting = waiting.collect::<Result<_, _>>()?;
    if let Some(key) = key {
        // The customer may have changed the key on the website since.
        let money = ledger::key_money(c, key, c.now())?;
        (user.cap_idr_micro, user.cap_period, user.spent_idr_micro) = (money.cap, money.period, money.spent);
    }
    Ok(Some(user))
}

const KINDS: [&str; 4] = ["low_balance", "key_near_cap", "key_at_cap", "payment_credited"];

/// `users.notices` for the bot: what is not named is on.
fn wishes(json: &str) -> TelegramSettings {
    let all: Value = serde_json::from_str(json).unwrap_or_default();
    let is_on = |kind: &str| all.get(kind).and_then(|w| w.get("telegram")).and_then(Value::as_bool).unwrap_or(true);
    let [low_balance, key_near_cap, key_at_cap, payment_credited] = KINDS.map(is_on);
    TelegramSettings { low_balance, key_near_cap, key_at_cap, payment_credited }
}

/// The same row with other wishes for Telegram. What the customer chose for mail stays.
fn with_wishes(json: &str, wishes: TelegramSettings) -> String {
    let mut all: Value = serde_json::from_str(json).unwrap_or_default();
    if !all.is_object() {
        all = json!({});
    }
    let new = [wishes.low_balance, wishes.key_near_cap, wishes.key_at_cap, wishes.payment_credited];
    for (kind, is_on) in KINDS.into_iter().zip(new) {
        let mail = all[kind].get("mail").and_then(Value::as_bool).unwrap_or(true);
        all[kind] = json!({"mail": mail, "telegram": is_on});
    }
    all.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wishes_for_telegram_leave_those_for_mail_alone() {
        let old = r#"{"low_balance":{"mail":false,"telegram":true},"key_at_cap":{"telegram":false}}"#;
        let read = wishes(old);
        assert!(read.low_balance && !read.key_at_cap && read.payment_credited);
        let new = with_wishes(old, TelegramSettings { low_balance: false, ..read });
        assert!(!wishes(&new).low_balance);
        let new: Value = serde_json::from_str(&new).unwrap();
        assert_eq!(new["low_balance"], json!({"mail": false, "telegram": false}));
        assert_eq!(new["key_at_cap"], json!({"mail": true, "telegram": false}));
        assert_eq!(wishes(&with_wishes("nonsense", TelegramSettings::default())), TelegramSettings::default());
    }
}
