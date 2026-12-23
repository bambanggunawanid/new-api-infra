//! Notices for Telegram. The bot takes some for 60 seconds, sends them, and says what came of it. What it does not
//! acknowledge comes again, so none is lost; what it acknowledges never comes twice.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::Uri;
use blance_common::{Id, Out};
use blance_shapes::{Ack, Outgoing, Page};
use blance_store::names::{Channel, Language};
use blance_store::outbox::{self, Message};
use blance_store::{StoreError, Tx};
use rusqlite::OptionalExtension as _;
use tokio::time::Instant;

use super::people::body;
use crate::Api;
use crate::answer::{Answer, Refusal, json, nothing};
use crate::read::Fields;

/// The bot waits at most this many seconds for the next notice.
const LONGEST: u32 = 25;
/// Confirmations that one call may carry.
const MOST: usize = 500;

/// `?bot=customer|ops&wait=25&limit=20`
pub(super) async fn wait(State(api): State<Arc<Api>>, address: Uri) -> Answer {
    let fields = Fields::of_query(address.query(), &["bot", "wait", "limit"])?;
    let channel = match fields.get("bot") {
        Some("customer") => Channel::Telegram,
        Some("ops") => Channel::TelegramOps,
        _ => return Err(Refusal::field("bot", "bot is customer or ops.")),
    };
    let limit = fields.number("limit", 1..=100, 20)?;
    let until = Instant::now() + std::time::Duration::from_secs(fields.number("wait", 0..=LONGEST, 0)?.into());
    loop {
        // The jobs may go to another server while the bot waits here. This one wants to end then.
        api.has_the_jobs()?;
        // Looking costs nothing. Only when something is there the writer is asked.
        if api.store.read(move |c| Ok::<_, StoreError>(outbox::waiting(c, channel)?.messages > 0)).await? {
            let found = api.store.write(move |tx| take(tx, channel, limit)).await?;
            if !found.is_empty() {
                return json(&Page::whole(found));
            }
        }
        if Instant::now() + api.config.pace.look > until {
            return json(&Page::<Outgoing>::whole(Vec::new()));
        }
        tokio::time::sleep(api.config.pace.look).await;
    }
}

fn take(tx: &Tx, channel: Channel, limit: u32) -> Result<Vec<Outgoing>, StoreError> {
    let mut found = Vec::new();
    for message in outbox::take(tx, channel, limit)? {
        let id = message.id;
        match receiver(tx, channel, &message)? {
            Some((telegram_user_id, language)) => found.push(Outgoing {
                id,
                telegram_user_id,
                language: language.as_str().to_owned(),
                notice: message.notice,
                silent: message.silent,
                at: message.created_at,
            }),
            None => outbox::withdraw(tx, id, "no longer connected")?,
        }
    }
    Ok(found)
}

/// Who gets a message, and in which language. `None`: the link has ended since it was written. The same person may be
/// connected to another account by now, and must not read about the old one.
fn receiver(tx: &Tx, channel: Channel, message: &Message) -> Result<Option<(Option<i64>, Language)>, StoreError> {
    if channel == Channel::TelegramOps {
        return Ok(Some((None, Language::English)));
    }
    let person: Option<i64> = message.target.as_ref().and_then(|target| target.expose().parse().ok());
    let sql = "SELECT language FROM telegram_links
               WHERE telegram_user_id = ?1 AND user_id = ?2 AND state = 'linked' AND blocked_at IS NULL";
    let language = tx.prepare_cached(sql)?.query_row((person, message.user), |r| r.get(0)).optional()?;
    Ok(language.map(|language| (person, language)))
}

/// `{"done":[…],"gone":[…],"later":[…]}`. Only for messages of Telegram: a mail is none of the bot's business.
pub(super) async fn acknowledge(State(api): State<Arc<Api>>, request: Request) -> Answer {
    let ack: Ack = body(request).await?;
    if ack.done.len() + ack.gone.len() + ack.later.len() > MOST {
        return Err(Refusal::field("done", "Send at most 500 at once."));
    }
    let done = api.store.write(move |tx| {
        for id in ack.done.into_iter().filter_map(|id| for_telegram(tx, id).transpose()) {
            outbox::done(tx, id?)?;
        }
        for id in ack.gone.into_iter().filter_map(|id| for_telegram(tx, id).transpose()) {
            outbox::gone(tx, id?, "the person has blocked the bot")?;
        }
        for id in ack.later.into_iter().filter_map(|id| for_telegram(tx, id).transpose()) {
            outbox::retry(tx, id?, "Telegram did not take it")?;
        }
        Ok::<_, StoreError>(())
    });
    done.await?;
    nothing()
}

fn for_telegram(tx: &Tx, id: Id<Out>) -> Result<Option<Id<Out>>, StoreError> {
    let sql = "SELECT 1 FROM outbox WHERE public_id = ?1 AND channel IN ('telegram', 'telegram_ops')";
    Ok(tx.prepare_cached(sql)?.query_row([id], |_| Ok(id)).optional()?)
}
