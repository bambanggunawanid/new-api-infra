//! The mail about changed keys, made of security events that ask for one.

use std::time::Duration;

use blance_common::{Id, Key, Ms, Network, UserId};
use blance_shapes::{KeyEvent, Notice};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

pub(crate) use crate::people::events::{event, kind};

/// The mail about changed keys goes out at most this often; it lists everything since the last one.
const PAUSE: Duration = Duration::from_secs(60 * 60);
/// What is older than this is not told any more, for example because the customer had no address until now.
const OLDEST: Duration = Duration::from_secs(24 * 60 * 60);
const MOST_IN_ONE_MAIL: u32 = 50;

/// Remembers that more can be spent with a key than before, or that it stops without anybody having asked for it, and tells
/// the customer by mail. The mail cannot be switched off (35-security.md 5 and 6). `what`: see [`KeyEvent::what`].
pub(crate) fn tell_key(
    tx: &Tx,
    user: UserId,
    kind: &str,
    from: Option<&Network>,
    key: (Id<Key>, &str),
    what: &str,
    by: Option<&str>,
) -> Result<(), StoreError> {
    let detail = json!({"key_id": key.0, "key_name": key.1, "what": what, "by": by, "mail": true});
    event(tx, user, kind, from, &detail)?;
    tell_changes(tx, user)
}

/// Sends the mail with all changes that were not told yet, unless the last one is less than an hour old.
pub(crate) fn tell_changes(tx: &Tx, user: UserId) -> Result<(), StoreError> {
    let last: Option<(Ms, String)> = tx
        .prepare_cached(
            "SELECT created_at, dedupe_key FROM outbox WHERE user_id = ?1 AND kind = 'keys_changed'
             ORDER BY id DESC LIMIT 1",
        )?
        .query_row([user], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if last.as_ref().is_some_and(|(at, _)| at.plus(PAUSE) > tx.now()) {
        return Ok(());
    }
    // The key of the mail says up to which event it told: `keys:<event>|mail`.
    let told: i64 =
        last.and_then(|(_, dedupe)| dedupe.strip_prefix("keys:")?.split('|').next()?.parse().ok()).unwrap_or(0);
    let mut statement = tx.prepare_cached(
        "SELECT id, at, detail FROM security_events
         WHERE user_id = ?1 AND id > ?2 AND at > ?3 AND detail ->> 'mail' = 1 ORDER BY id DESC LIMIT ?4",
    )?;
    let since = tx.now().minus(OLDEST);
    let rows = statement
        .query_map((user, told, since, MOST_IN_ONE_MAIL), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<(i64, Ms, String)>, _>>()?;
    let Some(newest) = rows.first().map(|row| row.0) else { return Ok(()) };
    let mut events: Vec<KeyEvent> = rows.iter().filter_map(|(_, at, detail)| read(*at, detail)).collect();
    events.reverse();
    outbox::push(tx, To::Customer(user), &Notice::KeysChanged { events }, &format!("keys:{newest}"))?;
    Ok(())
}

fn read(at: Ms, detail: &str) -> Option<KeyEvent> {
    let detail: Value = serde_json::from_str(detail).ok()?;
    let text = |name: &str| detail.get(name).and_then(Value::as_str).map(str::to_owned);
    Some(KeyEvent {
        at,
        key_id: text("key_id")?.parse().ok()?,
        key_name: text("key_name")?,
        what: text("what")?,
        by: text("by"),
    })
}

/// Customers with changes that no mail has told yet, for the job that sends what had to wait.
pub(crate) fn untold(c: &Conn) -> Result<Vec<UserId>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT DISTINCT e.user_id FROM security_events e INDEXED BY security_events_mail
         WHERE e.at > ?1 AND e.detail ->> 'mail' = 1 AND NOT EXISTS
               (SELECT 1 FROM outbox o WHERE o.user_id = e.user_id AND o.kind = 'keys_changed'
                AND CAST(substr(o.dedupe_key, 6) AS INTEGER) >= e.id)
         LIMIT 500",
    )?;
    let users = statement.query_map([c.now().minus(OLDEST)], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(users)
}
