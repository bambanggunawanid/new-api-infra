//! Takes what is due out of the outbox and sends it. Runs once a second on the active server.

use std::collections::HashMap;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Duration;

use blance_common::{Ms, UserId, Zone};
use blance_money::Micros;
use blance_shapes::Notice;
use blance_store::names::Channel;
use blance_store::outbox::{self, Message, To};
use blance_store::{Conn, StoreError, Tx, jobs};
use futures_util::{StreamExt as _, stream};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::text::{self, Around};
use super::{FAILING_AFTER, FAILING_FOR, Fate, MailState, Post, REFUSED_IN_A_ROW, ROW};
use crate::config::MailWay;
use crate::{Accounts, Language};

/// Taken together, and sent four at a time. Every one of them is done long before the lease of the outbox ends.
const PORTION: u32 = 8;
const AT_ONCE: usize = 4;
/// How often a success is written down.
const NOTE_EVERY: Duration = Duration::from_secs(60);

impl Accounts {
    /// Whether mail goes out. Both servers of a deploy say the same.
    pub async fn mail_state(&self) -> Result<MailState, StoreError> {
        if matches!(self.people.mailing.post, Post::Off) {
            return Ok(MailState::Off);
        }
        self.store.read(failing).await.map(|why| why.map_or(MailState::Working, MailState::Failing))
    }

    /// Whether the messages for operators leave as mails, because no bot tells them.
    pub const fn has_ops_email(&self) -> bool {
        self.config.ops_email.is_some()
    }

    /// Sends what is due, and says how many mails were tried.
    pub async fn send_mail(&self) -> Result<usize, StoreError> {
        let mut tried = 0;
        let mut channels = vec![Channel::Email];
        // Without a bot the notices to operators go by mail, when somebody is named.
        channels.extend(self.config.ops_email.is_some().then_some(Channel::TelegramOps));
        let is_off = matches!(self.people.mailing.post, Post::Off);
        for channel in channels {
            loop {
                let is_due = self.store.read(move |c| is_due(c, channel, is_off)).await?;
                if !is_due {
                    break;
                }
                // Without mail nothing is taken, but what is too old goes, with the codes and links in it.
                let most = if is_off { 0 } else { PORTION };
                let messages = self.store.write(move |tx| outbox::take(tx, channel, most)).await?;
                if messages.is_empty() {
                    break;
                }
                tried += messages.len();
                self.send_all(messages).await?;
            }
        }
        Ok(tried)
    }

    async fn send_all(&self, messages: Vec<Message>) -> Result<(), StoreError> {
        let users: Vec<UserId> = messages.iter().filter_map(|message| message.user).collect();
        let readers = self.store.read(move |c| readers(c, &users)).await?;
        let results = stream::iter(messages).map(|message| self.send_one(message, &readers)).buffer_unordered(AT_ONCE);
        let mut results = std::pin::pin!(results);
        while let Some((message, fate)) = results.next().await {
            self.write_down(&message, fate).await?;
        }
        Ok(())
    }

    async fn send_one(&self, message: Message, readers: &HashMap<UserId, Reader>) -> (Message, Fate) {
        let settings = self.store.settings();
        let config = &self.config;
        let to = match &message.target {
            Some(target) => target.expose().clone(),
            None => config.ops_email.as_ref().map(|to| to.email.to_string()).unwrap_or_default(),
        };
        let reader = message.user.and_then(|user| readers.get(&user)).cloned();
        let Reader { language, zone, low_below } = reader.unwrap_or_default();
        let site = config.site.to_string();
        let support = match (settings.brand.support_email.as_str(), &config.mail) {
            ("", MailWay::Smtp { from, .. } | MailWay::Http { from, .. }) => {
                from.reply_to.as_ref().unwrap_or(&from.from).email.to_string()
            }
            (support, _) => support.to_owned(),
        };
        let company = [settings.operator.company.as_str(), settings.operator.address.as_str()];
        let company = company.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
        let around = Around {
            company: &company,
            brand: &settings.brand.name,
            site: &site,
            support: &support,
            ops: &config.ops.to_string(),
            language,
            zone: &zone,
            low_below,
        };
        let fate = match text::letter(message.id, &to, &message.notice, &around) {
            Ok(letter) => self.people.mailing.post.send(&letter, self.store.now()).await,
            Err(error) => {
                tracing::error!(kind = message.notice.kind().as_str(), %error, "a mail has no text");
                Fate::Later("the text could not be written".to_owned())
            }
        };
        (message, fate)
    }

    /// Says in the outbox what came of a mail, and tells everybody when mail begins to fail or works again.
    async fn write_down(&self, message: &Message, fate: Fate) -> Result<(), StoreError> {
        let mailing = &self.people.mailing;
        let (id, kind) = (message.id, message.notice.kind().as_str());
        let now = self.store.now();
        if fate == Fate::Accepted {
            mailing.refusals.store(0, Ordering::Relaxed);
            let failed_before = mailing.failures.swap(0, Ordering::Relaxed) > 0;
            let is_time = {
                let mut noted = mailing.noted.lock().unwrap_or_else(PoisonError::into_inner);
                let is_time = failed_before || noted.is_none_or(|at| now.since(at) >= NOTE_EVERY);
                if is_time {
                    *noted = Some(now);
                }
                is_time
            };
            return self
                .store
                .write(move |tx| {
                    outbox::done(tx, id)?;
                    if is_time { note(tx, 0, None) } else { Ok(()) }
                })
                .await;
        }
        // What a mail server says about one address says nothing about our mail. It must not count, or a stranger who signs
        // up with addresses that do not exist closes sign-up and reset for everybody.
        let is_ours = matches!(fate, Fate::Later(_));
        let counter = if is_ours { &mailing.failures } else { &mailing.refusals };
        let count = counter.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        tracing::warn!(mail = %id, kind, is_ours, count, "a mail did not go out");
        self.store
            .write(move |tx| {
                let why = match &fate {
                    Fate::Never(why) => outbox::gone(tx, id, why).map(|()| why),
                    Fate::Later(why) | Fate::NotThere(why) => outbox::retry(tx, id, why).map(|()| why),
                    Fate::Accepted => return Ok(()),
                }?;
                let why = without_addresses(why);
                if is_ours {
                    note(tx, count, Some(&why))?;
                }
                let hour = tx.now().get().div_euclid(3_600_000);
                if is_ours && count == FAILING_AFTER {
                    let waiting = outbox::waiting(tx, Channel::Email)?.messages;
                    let notice = Notice::MailFailing { waiting, error: why };
                    outbox::push(tx, To::Operators, &notice, &format!("mail_failing:{hour}"))?;
                } else if !is_ours && count == REFUSED_IN_A_ROW {
                    let what =
                        format!("{count} addresses in a row were refused by the mail server. The last answer: {why}");
                    outbox::push(tx, To::Operators, &Notice::Oddity { what }, &format!("mail_refused:{hour}"))?;
                }
                Ok(())
            })
            .await
    }
}

/// Whether anything is to be sent, or to be thrown away. Asked first, because nothing is due most of the time.
fn is_due(c: &Conn, channel: Channel, only_old: bool) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM outbox WHERE channel = ?1 AND state IN ('queued', 'sending')
               AND (not_after <= ?2 OR (?3 = 0 AND next_at <= ?2)))";
    Ok(c.prepare_cached(sql)?.query_row((channel, c.now(), only_old), |r| r.get(0))?)
}

/// What a text needs to know about the person who is written to.
#[derive(Clone, Debug)]
struct Reader {
    language: Language,
    zone: Zone,
    /// Below which balance they want to be told.
    low_below: Micros,
}

impl Default for Reader {
    fn default() -> Self {
        Self { language: Language::default(), zone: Zone::jakarta(), low_below: Micros::ZERO }
    }
}

fn readers(c: &Conn, users: &[UserId]) -> Result<HashMap<UserId, Reader>, StoreError> {
    let mut readers = HashMap::new();
    let mut statement = c.prepare_cached(
        "SELECT u.language, u.time_zone, coalesce(w.low_below, 0) FROM users u LEFT JOIN wallets w ON w.user_id = u.id
         WHERE u.id = ?1",
    )?;
    for user in users {
        let read = |r: &rusqlite::Row<'_>| {
            let zone = Zone::parse(&r.get::<_, String>(1)?).unwrap_or_else(|_| Zone::jakarta());
            Ok(Reader { language: r.get(0)?, zone, low_below: r.get(2)? })
        };
        if let Some(reader) = statement.query_row([user], read).optional()? {
            readers.insert(*user, reader);
        }
    }
    Ok(readers)
}

fn note(tx: &Tx, failures: u32, error: Option<&str>) -> Result<(), StoreError> {
    jobs::finished(tx, ROW, error, Some(&json!({ "failures": failures })))
}

/// The answer of the mail server when it has refused several times and just now.
pub(super) fn failing(c: &Conn) -> Result<Option<String>, StoreError> {
    let Some(run) = jobs::last(c, ROW)? else { return Ok(None) };
    let failures = run.data["failures"].as_u64().unwrap_or(0);
    // After a while somebody has to try again, or a site without visitors would never find out that mail works.
    let is_recent = run.finished_at.is_some_and(|at: Ms| c.now().since(at) < FAILING_FOR);
    Ok((failures >= u64::from(FAILING_AFTER) && is_recent).then(|| run.error.unwrap_or_default()))
}

/// Mail servers repeat the address in their answer.
fn without_addresses(text: &str) -> String {
    let words = text.split_whitespace().map(|word| if word.contains('@') { "[address]" } else { word });
    words.collect::<Vec<_>>().join(" ").chars().take(300).collect()
}
