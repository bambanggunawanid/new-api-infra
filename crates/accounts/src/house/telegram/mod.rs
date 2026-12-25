//! Links between an account and a Telegram user (30-accounts.md 17).
//!
//! ```text
//! offered  the website shows a link with a code: 22 characters, 10 minutes, once
//! claimed  the bot showed the masked address of the account, the person pressed Connect
//! linked   the website showed the Telegram name, the customer pressed Allow. Only now the key is made
//! ended
//! ```
//!
//! So a forwarded link links nothing, and a stranger's link does not catch anybody unnoticed.

mod guest;
mod link;

use std::time::Duration;

use blance_common::{Country, Id, Key, KeyId, Ms, Network, Tgl, UserId};
use blance_store::names::StateBy;
use blance_store::{StoreError, Tx};
use serde_json::json;

pub use guest::{Guest, GuestChange};
pub use link::{LinkError, LinkView, Offer};

use super::events::{event, kind};
use super::keys::close;

/// How long an offer waits for the bot, and a claimed link for the website.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// Telegram users that one account can have.
const MOST: u32 = 3;
/// The country of the browser that pressed Allow counts for this long.
const COUNTRY_LIFE: Duration = Duration::from_secs(90 * 24 * 60 * 60);
/// A person who has blocked the bot for this long is unlinked.
const BLOCKED: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Row in `settings`: the bot's user name, told by the bot itself.
const BOT_NAME: &str = "telegram.bot_name";

/// A linked row, as far as ending it needs it.
struct Linked {
    row: i64,
    id: Id<Tgl>,
    user: UserId,
    key: Option<(KeyId, Id<Key>)>,
}

/// Every link that `filter` finds; `?1` in it is `value`.
fn links(tx: &Tx, filter: &str, value: i64) -> Result<Vec<Linked>, StoreError> {
    let sql = format!(
        "SELECT l.id, l.public_id, l.user_id, k.id, k.public_id FROM telegram_links l
         LEFT JOIN api_keys k ON k.id = l.api_key_id AND k.state <> 'deleted' WHERE {filter} LIMIT 500"
    );
    let mut statement = tx.prepare_cached(&sql)?;
    let rows = statement.query_map([value], |r| {
        let (key, id): (Option<KeyId>, Option<Id<Key>>) = (r.get(3)?, r.get(4)?);
        Ok(Linked { row: r.get(0)?, id: r.get(1)?, user: r.get(2)?, key: key.zip(id) })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn is_linked(tx: &Tx, row: i64) -> Result<bool, StoreError> {
    let sql = "SELECT state = 'linked' FROM telegram_links WHERE id = ?1";
    Ok(tx.prepare_cached(sql)?.query_row([row], |r| r.get(0))?)
}

/// Ends a link and deletes the bot's key.
fn end(tx: &Tx, link: &Linked, why: &str, from: Option<&Network>) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE telegram_links SET state = 'ended', ended_at = ?2, code_hash = NULL, claimed_name = NULL,
                claimed_username = NULL, country = NULL
         WHERE id = ?1",
    )?
    .execute((link.row, tx.now()))?;
    if let Some((row, id)) = link.key {
        close(tx, row, id, StateBy::System, Some("Telegram was disconnected"))?;
    }
    event(tx, link.user, kind::TELEGRAM_REMOVED, from, &json!({"id": link.id, "why": why}))
}

/// Ends every link of a customer, offers and claims too, and deletes the bot's keys.
pub(crate) fn end_all(tx: &Tx, user: UserId, why: &str) -> Result<(), StoreError> {
    for link in links(tx, "l.user_id = ?1 AND l.state <> 'ended'", user.0)? {
        end(tx, &link, why, None)?;
    }
    Ok(())
}

/// After a restore: ends every link of everybody. Returns how many.
pub(crate) fn end_for_everybody(tx: &Tx, why: &str) -> Result<usize, StoreError> {
    let mut count = 0;
    loop {
        let found = links(tx, "l.state <> 'ended' AND l.id > ?1", 0)?;
        if found.is_empty() {
            return Ok(count);
        }
        for link in &found {
            end(tx, link, why, None)?;
        }
        count += found.len();
    }
}

/// The job: offers and claims that nobody answered, and people who have blocked the bot for 30 days.
pub(crate) fn tidy(tx: &Tx) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE telegram_links SET state = 'ended', ended_at = ?1, code_hash = NULL, claimed_name = NULL,
                claimed_username = NULL
         WHERE state IN ('offered', 'claimed') AND code_expires_at <= ?1",
    )?
    .execute([tx.now()])?;
    for link in links(tx, "l.state = 'linked' AND l.blocked_at < ?1", tx.now().minus(BLOCKED).get())? {
        end(tx, &link, "blocked", None)?;
    }
    Ok(())
}

/// The country that counts for requests through the bot. `None`: it is too old, press Allow again.
fn fresh_country(country: Option<Country>, linked_at: Option<Ms>, now: Ms) -> Option<Country> {
    country.filter(|_| linked_at.is_some_and(|at| now.since(at) < COUNTRY_LIFE))
}
