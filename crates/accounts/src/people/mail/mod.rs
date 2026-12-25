//! Mail: the notices in the outbox become letters and leave the server.

mod post;
mod text;
mod worker;

use std::sync::Mutex;
use std::sync::atomic::AtomicU32;

use blance_common::{Id, Ms, Out};
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;

pub(crate) use post::Post;

use super::Config;

/// After so many failures in a row, and for a while after the last one, pages say that mail does not work.
const FAILING_AFTER: u32 = 3;
const FAILING_FOR: std::time::Duration = std::time::Duration::from_secs(600);
/// So many addresses refused without one accepted mail in between: perhaps the fault is ours after all.
const REFUSED_IN_A_ROW: u32 = 20;
/// How long a mail usually takes to the mail server.
const USUAL: std::time::Duration = std::time::Duration::from_secs(3);
/// The name of the row in `job_runs` that both servers read during a deploy. Not the name of the job that sends: whoever
/// runs the jobs writes that one.
const ROW: &str = "mail_server";

/// A finished mail.
#[derive(Clone, Debug)]
pub(crate) struct Letter {
    pub id: Id<Out>,
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    Accepted,
    /// Not now: the server is busy, away, or does not let us in. The fault is ours or theirs.
    Later(String),
    /// Not now, because of this address: no such domain, a full mailbox.
    NotThere(String),
    /// This address does not take our mail.
    Never(String),
}

/// Whether mail goes out, for the pages that depend on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MailState {
    /// Nothing is configured.
    Off,
    Working,
    /// The last mails did not go out. The text is the server's answer, for operators.
    Failing(String),
}

/// How far one certain mail has come. "Sent" is only said when the mail server has accepted it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LetterState {
    Sending,
    Sent,
    /// Tried without success, and tried again.
    Waiting,
    /// The mail server refuses this address.
    Refused,
}

/// The mail half of [`People`](super::People).
pub(crate) struct Mailing {
    pub post: Post,
    /// Failures in a row, as this server has seen them.
    failures: AtomicU32,
    /// Refused addresses in a row.
    refusals: AtomicU32,
    /// When the last success was written down. It need not be written for every mail.
    noted: Mutex<Option<Ms>>,
}

impl Mailing {
    pub(crate) fn new(config: &Config) -> Self {
        let missing = text::missing();
        if !missing.is_empty() {
            tracing::error!(?missing, "mails without a text");
        }
        Self {
            post: Post::new(config),
            failures: AtomicU32::default(),
            refusals: AtomicU32::default(),
            noted: Mutex::default(),
        }
    }
}

/// How far the mail with this `dedupe` text has come, which was asked for at `since`. For an address that is barred there is
/// no mail. The page must not tell, so it says what it says about other mails after that time.
pub(crate) fn letter_state(c: &Conn, dedupe: &str, since: Ms) -> Result<LetterState, StoreError> {
    use blance_store::names::OutboxState;
    let sql = "SELECT state, tries, reply FROM outbox WHERE dedupe_key = ?1 || '|mail'";
    let row: Option<(OutboxState, u32, Option<String>)> =
        c.prepare_cached(sql)?.query_row([dedupe], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    Ok(match row {
        Some((OutboxState::Sent, ..)) => LetterState::Sent,
        Some((OutboxState::Failed, ..)) => LetterState::Refused,
        Some((OutboxState::Queued | OutboxState::Sending, _, None)) => LetterState::Sending,
        Some(_) => LetterState::Waiting,
        None if worker::failing(c)?.is_some() => LetterState::Waiting,
        None if c.now().since(since) < USUAL => LetterState::Sending,
        None => LetterState::Sent,
    })
}
