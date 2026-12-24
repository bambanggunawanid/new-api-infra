//! Notices from the server's outbox. The server lends each for 60 seconds; what is not confirmed by then comes again.
//! So a confirmation that got lost must not send the same words twice.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use blance_common::{Id, Out};
use blance_shapes::{Ack, Outgoing};

use crate::home::Home;
use crate::telegram::Trouble;

/// How many confirmed notices are remembered against a second delivery.
const REMEMBERED: usize = 2_000;
/// At most this many come at once.
const AT_ONCE: u8 = 20;
/// Longer than this no notice is worked on, so that its loan does not end under our hands.
pub const LONGEST: Duration = Duration::from_secs(45);
/// How much of that may be pauses that Telegram asks for.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// What became of a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Done,
    /// The person has blocked the bot.
    Gone,
    Later,
}

impl Fate {
    pub fn of<T>(result: &Result<T, Trouble>) -> Self {
        match result {
            Ok(_) => Self::Done,
            Err(Trouble::Closed) => Self::Gone,
            Err(_) => Self::Later,
        }
    }
}

/// The notices of one bot.
pub struct Post {
    home: Arc<Home>,
    bot: &'static str,
    /// Told to the server as soon as it answers.
    owed: Ack,
    done: HashSet<Id<Out>>,
    order: VecDeque<Id<Out>>,
}

impl Post {
    pub fn new(home: Arc<Home>, bot: &'static str) -> Self {
        Self { home, bot, owed: Ack::default(), done: HashSet::new(), order: VecDeque::new() }
    }

    /// Waits for new notices, `wait` seconds at most.
    pub async fn next(&mut self, wait: u8) -> Vec<Outgoing> {
        self.confirm().await;
        let bot = self.bot;
        let answer = self.home.server.ask(|server| async move { server.outbox(bot, wait, AT_ONCE).await }).await;
        let found = match answer {
            Ok(found) => found,
            Err(error) => {
                tracing::debug!(bot, error = error.code(), "no notices");
                self.home.pause(self.home.times.pause).await;
                return Vec::new();
            }
        };
        let (again, new): (Vec<_>, Vec<_>) = found.into_iter().partition(|notice| self.done.contains(&notice.id));
        self.owed.done.extend(again.iter().map(|notice| notice.id));
        new
    }

    /// Writes down what became of a notice, and tells the server with the next [`Post::confirm`].
    pub fn settle(&mut self, id: Id<Out>, fate: Fate) {
        match fate {
            Fate::Later => self.owed.later.push(id),
            Fate::Done => self.owed.done.push(id),
            Fate::Gone => self.owed.gone.push(id),
        }
        // One that was refused stays refused if it comes again, and that is asked anew.
        if fate == Fate::Done && self.done.insert(id) {
            self.order.push_back(id);
            if self.order.len() > REMEMBERED
                && let Some(oldest) = self.order.pop_front()
            {
                self.done.remove(&oldest);
            }
        }
    }

    /// Tells the server. What does not get through is told again next time, after a pause.
    pub async fn confirm(&mut self) {
        if !self.tell().await {
            self.home.pause(self.home.times.pause).await;
        }
    }

    /// Tells the server now, and says whether it has heard.
    pub async fn tell(&mut self) -> bool {
        if self.owed == Ack::default() {
            return true;
        }
        let owed = &self.owed;
        let answer = self.home.server.ask(|server| async move { server.ack(owed).await }).await;
        match answer {
            Ok(()) => {
                self.owed = Ack::default();
                true
            }
            Err(error) => {
                tracing::warn!(bot = self.bot, error = error.code(), "a confirmation did not get through");
                // Whatever was to come later comes by itself when its loan ends. So does a notice for somebody who has
                // blocked the bot: by then they may have let it write again, and an old word about it would be wrong.
                self.owed.later.clear();
                self.owed.gone.clear();
                let too_many = self.owed.done.len().saturating_sub(REMEMBERED / 4);
                self.owed.done.drain(..too_many);
                false
            }
        }
    }
}
