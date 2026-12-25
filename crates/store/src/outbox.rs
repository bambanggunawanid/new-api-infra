//! Notices on their way out: the table `outbox`.
//!
//! The transaction that causes a notice also writes its row, so there is never a notice without its cause or the other
//! way round. A sender takes rows for a minute, sends them and says what came of it; when it dies in between, somebody
//! else takes them again. Contents are sealed, and emptied as soon as they are sent, too old or undeliverable.

use std::collections::HashMap;
use std::time::Duration;

use blance_common::{Id, Ms, Out, Secret, UserId, Zone};
use blance_shapes::{Notice, NoticeKind, Sender};
use blance_vault::Purpose;
use rusqlite::{OptionalExtension as _, Row};
use serde::Deserialize;

use crate::names::{Channel, Word};
use crate::{Conn, StoreError, Tx, places};

/// How long a sender has for what it took.
pub const LEASE: Duration = Duration::from_secs(60);
/// The pauses after a failed try. The last one repeats until the notice is too old.
const PAUSES: [Duration; 5] = [
    Duration::from_secs(30),
    Duration::from_secs(2 * 60),
    Duration::from_secs(10 * 60),
    Duration::from_secs(60 * 60),
    Duration::from_secs(6 * 60 * 60),
];

/// The longest pause on the ways to Telegram. The bot cannot see whether one message was refused or whether Telegram is away
/// for all, and after an outage nobody may wait for hours for "a payment needs a decision" or "a new sign-in".
const TELEGRAM_PAUSE: Duration = Duration::from_secs(5 * 60);

/// How long a message rests that this server cannot read.
const UNREADABLE: Duration = Duration::from_secs(10 * 60);

/// Who a notice is for.
#[derive(Clone, Copy, Debug)]
pub enum To<'a> {
    /// The customer, on the ways that this kind of notice takes and that they have chosen.
    Customer(UserId),
    /// By mail to this address, whether it belongs to a customer already or not: codes, and the word to an old address.
    Address { user: Option<UserId>, email: &'a str },
    /// The operators.
    Operators,
}

/// Queues a notice. The same `dedupe` text never goes out twice on the same way. Returns how many messages were queued:
/// 0 when it was queued before, or when the customer has no address and no Telegram, or wants to hear nothing of it.
pub fn push(tx: &Tx, to: To<'_>, notice: &Notice, dedupe: &str) -> Result<u32, StoreError> {
    match to {
        To::Operators => insert(tx, Channel::TelegramOps, None, None, notice, dedupe, false),
        To::Address { user, email } => {
            insert(tx, Channel::Email, user, Some(email), notice, &format!("{dedupe}|mail"), false)
        }
        To::Customer(user) => push_to_customer(tx, user, notice, dedupe),
    }
}

/// `users.notices`: `{"low_balance":{"mail":true,"telegram":false}}`. What is not named is on.
#[derive(Clone, Copy, Deserialize)]
#[serde(default)]
struct Wish {
    mail: bool,
    telegram: bool,
}

impl Default for Wish {
    fn default() -> Self {
        Self { mail: true, telegram: true }
    }
}

fn push_to_customer(tx: &Tx, user: UserId, notice: &Notice, dedupe: &str) -> Result<u32, StoreError> {
    let (sealed, notices, zone): (Option<Vec<u8>>, String, String) = tx
        .prepare_cached(
            "SELECT CASE WHEN email_verified_at IS NULL THEN NULL ELSE email_enc END, notices, time_zone
             FROM users WHERE id = ?1",
        )?
        .query_row([user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?
        .ok_or(StoreError::NotFound("the customer"))?;
    let wish = match notice.kind().sender() {
        Sender::CustomerMail => Wish { mail: true, telegram: false },
        Sender::CustomerAlways => Wish::default(),
        Sender::CustomerChoice => {
            let wishes: HashMap<String, Wish> = serde_json::from_str(&notices).unwrap_or_default();
            wishes.get(notice.kind().as_str()).copied().unwrap_or_default()
        }
        Sender::Operators => return Err(StoreError::NotFound("a customer's notice of this kind")),
    };
    let silent = is_night(&zone, tx.now());
    let mut queued = 0;
    if wish.mail
        && let Some(sealed) = sealed
    {
        let email = tx.open_sealed_text(Purpose::Customer, &places::user_email(user), &sealed)?;
        let dedupe = format!("{dedupe}|mail");
        queued += insert(tx, Channel::Email, Some(user), Some(email.expose()), notice, &dedupe, silent)?;
    }
    if wish.telegram {
        let mut links = tx.prepare_cached(
            "SELECT public_id, telegram_user_id FROM telegram_links
             WHERE user_id = ?1 AND state = 'linked' AND blocked_at IS NULL AND telegram_user_id IS NOT NULL",
        )?;
        let links = links
            .query_map([user], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (link, person) in links {
            let (person, dedupe) = (person.to_string(), format!("{dedupe}|{link}"));
            queued += insert(tx, Channel::Telegram, Some(user), Some(&person), notice, &dedupe, silent)?;
        }
    }
    Ok(queued)
}

/// Between 22:00 and 07:00 of the account a message arrives without a sound.
fn is_night(zone: &str, now: Ms) -> bool {
    let hour = Zone::parse(zone).unwrap_or_else(|_| Zone::jakarta()).civil(now).hour;
    !(7..22).contains(&hour)
}

fn insert(
    tx: &Tx,
    channel: Channel,
    user: Option<UserId>,
    target: Option<&str>,
    notice: &Notice,
    dedupe: &str,
    silent: bool,
) -> Result<u32, StoreError> {
    let known = tx
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM outbox WHERE dedupe_key = ?1)")?
        .query_row([dedupe], |r| r.get::<_, bool>(0))?;
    if known {
        return Ok(0);
    }
    let id = Id::<Out>::random();
    let facts = serde_json::to_vec(notice).map_err(|e| StoreError::Unreadable(format!("a notice: {e}")))?;
    let facts = tx.seal(Purpose::Customer, &places::outbox_facts(id), &facts)?;
    let target =
        target.map(|target| tx.seal(Purpose::Customer, &places::outbox_target(id), target.as_bytes())).transpose()?;
    let valid = Duration::from_secs(u64::from(notice.kind().valid_hours()) * 3_600);
    tx.prepare_cached(
        "INSERT INTO outbox (public_id, channel, user_id, target_enc, kind, facts_enc, dedupe_key, silent, state,
                             next_at, not_after, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'queued', ?9, ?10, ?9)",
    )?
    .execute((
        id,
        channel,
        user,
        target,
        Word(notice.kind()),
        facts,
        dedupe,
        silent,
        tx.now(),
        tx.now().plus(valid),
    ))?;
    Ok(1)
}

/// A message to send now.
#[derive(Clone, Debug)]
pub struct Message {
    pub id: Id<Out>,
    pub user: Option<UserId>,
    /// An address or a Telegram user id. `None`: the operators.
    pub target: Option<Secret<String>>,
    pub notice: Notice,
    /// Deliver without a sound.
    pub silent: bool,
    pub created_at: Ms,
    /// How often it was taken, this time included.
    pub tries: u32,
}

/// Takes up to `most` messages that are due, for [`LEASE`]. Send them after the commit and then call [`done`], [`retry`]
/// or [`gone`]. What is older than its kind allows is not given out any more.
pub fn take(tx: &Tx, channel: Channel, most: u32) -> Result<Vec<Message>, StoreError> {
    tx.prepare_cached(
        "UPDATE outbox SET state = 'expired', target_enc = NULL, facts_enc = NULL
         WHERE channel = ?1 AND state IN ('queued', 'sending') AND not_after <= ?2",
    )?
    .execute((channel, tx.now()))?;
    // A time further ahead than any lease or pause was written while the clock was wrong, and a message that was never
    // tried is always due. Whoever waits for a code must not wait until the clock has caught up.
    let mut statement = tx.prepare_cached(
        "SELECT id, public_id, user_id, target_enc, facts_enc, silent, created_at, tries,
                (SELECT time_zone FROM users WHERE users.id = outbox.user_id) FROM outbox
         WHERE id IN (SELECT id FROM outbox
                      WHERE channel = ?1 AND state IN ('queued', 'sending') AND
                            (next_at <= ?2 OR tries = 0 OR next_at > ?4 OR (state = 'sending' AND next_at > ?5))
                      ORDER BY next_at, id LIMIT ?3)
         ORDER BY next_at, id",
    )?;
    // All rows are read before the first one changes: the search runs along `next_at`.
    let now = tx.now();
    let due = statement
        .query_map((channel, now, most.min(500), now.plus(PAUSES[4]), now.plus(UNREADABLE)), Due::read)?
        .collect::<Result<Vec<_>, _>>()?;
    let mut messages = Vec::with_capacity(due.len());
    for due in due {
        let opened = open(tx, &due);
        let lease = tx.now().plus(if opened.is_ok() { LEASE } else { UNREADABLE });
        tx.prepare_cached("UPDATE outbox SET state = 'sending', tries = tries + 1, next_at = ?2 WHERE id = ?1")?
            .execute((due.row, lease))?;
        match opened {
            Ok((target, notice)) => messages.push(Message {
                id: due.id,
                user: due.user,
                target,
                notice,
                // It may have waited: the hour in which it goes out counts, not the one in which it was written.
                silent: due.zone.as_deref().map_or(due.silent, |zone| is_night(zone, now)),
                created_at: due.created_at,
                tries: due.tries + 1,
            }),
            // Written by a newer server, perhaps. That one can send it.
            Err(error) => tracing::warn!(id = %due.id, %error, "a notice cannot be read here"),
        }
    }
    Ok(messages)
}

/// A row that is due, still sealed.
struct Due {
    row: i64,
    id: Id<Out>,
    user: Option<UserId>,
    target: Option<Vec<u8>>,
    facts: Option<Vec<u8>>,
    silent: bool,
    created_at: Ms,
    tries: u32,
    /// Of the customer. `None`: it is for an operator or for an address without an account.
    zone: Option<String>,
}

impl Due {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            row: r.get(0)?,
            id: r.get(1)?,
            user: r.get(2)?,
            target: r.get(3)?,
            facts: r.get(4)?,
            silent: r.get(5)?,
            created_at: r.get(6)?,
            tries: r.get(7)?,
            zone: r.get(8)?,
        })
    }
}

fn open(tx: &Tx, due: &Due) -> Result<(Option<Secret<String>>, Notice), StoreError> {
    let target = due
        .target
        .as_deref()
        .map(|sealed| tx.open_sealed_text(Purpose::Customer, &places::outbox_target(due.id), sealed))
        .transpose()?;
    let facts = due.facts.as_deref().ok_or(StoreError::NotFound("the contents"))?;
    let facts = tx.open_sealed(Purpose::Customer, &places::outbox_facts(due.id), facts)?;
    let notice = serde_json::from_slice(facts.expose()).map_err(|_| StoreError::Unreadable("a notice".to_owned()))?;
    Ok((target, notice))
}

/// It was accepted. Its contents are wiped.
pub fn done(tx: &Tx, id: Id<Out>) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE outbox SET state = 'sent', sent_at = ?2, target_enc = NULL, facts_enc = NULL, reply = NULL
         WHERE public_id = ?1 AND state <> 'sent'",
    )?
    .execute((id, tx.now()))?;
    Ok(())
}

/// It did not work this time: again after 30 s, 2 min, 10 min, 1 h and then every 6 h, until it is too old. To Telegram
/// again after 30 s, 2 min and then every 5 min.
pub fn retry(tx: &Tx, id: Id<Out>, why: &str) -> Result<(), StoreError> {
    let sql = "SELECT tries, channel FROM outbox WHERE public_id = ?1 AND state IN ('queued', 'sending')";
    let found = tx.prepare_cached(sql)?.query_row([id], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, Channel>(1)?)));
    let Some((tries, channel)) = found.optional()? else {
        return Ok(());
    };
    let step = usize::try_from(tries.saturating_sub(1)).unwrap_or(usize::MAX).min(PAUSES.len() - 1);
    let pause = match channel {
        Channel::Email => PAUSES[step],
        Channel::Telegram | Channel::TelegramOps => PAUSES[step].min(TELEGRAM_PAUSE),
    };
    tx.prepare_cached("UPDATE outbox SET state = 'queued', next_at = ?2, reply = ?3 WHERE public_id = ?1")?
        .execute((id, tx.now().plus(pause), without_addresses(why)))?;
    Ok(())
}

/// The receiver cannot be reached and never will: an address that does not exist, or a person who has blocked the bot.
/// Nothing more goes to that Telegram user until they come back.
pub fn gone(tx: &Tx, id: Id<Out>, why: &str) -> Result<(), StoreError> {
    let sql = "SELECT channel, target_enc FROM outbox WHERE public_id = ?1 AND state IN ('queued', 'sending')";
    let row = tx.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((channel, target)): Option<(Channel, Option<Vec<u8>>)> = row else { return Ok(()) };
    if channel == Channel::Telegram
        && let Some(sealed) = target
    {
        let person = tx.open_sealed_text(Purpose::Customer, &places::outbox_target(id), &sealed)?;
        if let Ok(person) = person.expose().parse::<i64>() {
            tx.prepare_cached(
                "UPDATE telegram_links SET blocked_at = ?2 WHERE telegram_user_id = ?1 AND state = 'linked'",
            )?
            .execute((person, tx.now()))?;
        }
    }
    tx.prepare_cached(
        "UPDATE outbox SET state = 'failed', target_enc = NULL, facts_enc = NULL, reply = ?2 WHERE public_id = ?1",
    )?
    .execute((id, without_addresses(why)))?;
    Ok(())
}

/// Nobody should get this any more: the Telegram user was disconnected while it waited. Unlike [`gone`] it says nothing about
/// the person, who may be connected to another account by now.
pub fn withdraw(tx: &Tx, id: Id<Out>, why: &str) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE outbox SET state = 'failed', target_enc = NULL, facts_enc = NULL, reply = ?2
         WHERE public_id = ?1 AND state IN ('queued', 'sending')",
    )?
    .execute((id, why))?;
    Ok(())
}

/// What is still to be sent on a way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    pub messages: u32,
    pub oldest: Option<Ms>,
    /// What the other side said to the last message that did not get through.
    pub reply: Option<String>,
}

pub fn waiting(c: &Conn, channel: Channel) -> Result<Waiting, StoreError> {
    let sql = "SELECT count(*), min(created_at) FROM outbox WHERE channel = ?1 AND state IN ('queued', 'sending')";
    let (messages, oldest) = c.prepare_cached(sql)?.query_row([channel], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let sql = "SELECT reply FROM outbox WHERE channel = ?1 AND state IN ('queued', 'sending') AND reply IS NOT NULL
               ORDER BY id DESC LIMIT 1";
    let reply = c.prepare_cached(sql)?.query_row([channel], |r| r.get(0)).optional()?;
    Ok(Waiting { messages, oldest, reply })
}

/// Where a notice of this kind stands. For "has not gone out yet" on the page that waits for a code.
pub fn state_of(c: &Conn, user: UserId, kind: NoticeKind) -> Result<Option<crate::names::OutboxState>, StoreError> {
    let sql = "SELECT state FROM outbox WHERE user_id = ?1 AND kind = ?2 ORDER BY id DESC LIMIT 1";
    Ok(c.prepare_cached(sql)?.query_row((user, Word(kind)), |r| r.get(0)).optional()?)
}

/// A mail server repeats the address in its answer, and an address must not stay behind.
fn without_addresses(text: &str) -> String {
    let words = text.split_whitespace().map(|word| if word.contains('@') { "[address]" } else { word });
    words.collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_mail_servers_keep_no_address() {
        let said = "550 5.1.1 <budi@example.com>: Recipient address rejected\r\n user=budi@example.com";
        assert_eq!(without_addresses(said), "550 5.1.1 [address] Recipient address rejected [address]");
        assert_eq!(without_addresses(&"x ".repeat(400)).chars().count(), 300);
    }

    #[test]
    fn the_night_is_the_customers_own() {
        let at = |text: &str| Ms::parse(text).unwrap();
        // 22:30 in Jakarta is 00:30 in Jayapura and 16:30 in Berlin.
        let late = at("2026-12-23T15:30:00Z");
        assert!(is_night("Asia/Jakarta", late) && is_night("Asia/Jayapura", late) && !is_night("Europe/Berlin", late));
        assert!(!is_night("Asia/Jakarta", at("2026-12-23T00:00:00Z")), "07:00 is day");
        assert!(is_night("Asia/Jakarta", at("2026-12-22T23:59:59Z")));
        assert!(is_night("no such zone", late), "Jakarta counts then");
    }
}
