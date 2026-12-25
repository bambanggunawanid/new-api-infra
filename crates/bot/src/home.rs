//! What both bots share: the way to our server, the time, and the facts for the texts.

use std::sync::{PoisonError, RwLock};
use std::time::Duration;

use blance_common::{Ms, SharedClock, Stop, Zone};
use blance_shapes::{BotFacts, BotHere, TelegramUser};

use crate::Times;
use crate::server::Server;

/// The zone of the account behind a person.
pub fn zone_of(user: &TelegramUser) -> Zone {
    Zone::parse(&user.time_zone).unwrap_or_else(|_| Zone::jakarta())
}

pub struct Home {
    pub server: Server,
    pub clock: SharedClock,
    pub stop: Stop,
    pub times: Times,
    facts: RwLock<BotFacts>,
}

impl Home {
    pub fn new(server: Server, clock: SharedClock, stop: Stop, times: Times) -> Self {
        Self { server, clock, stop, times, facts: RwLock::default() }
    }

    pub fn now(&self) -> Ms {
        self.clock.now()
    }

    /// Brand, support address and console, as the server last told them. Empty before that.
    pub fn facts(&self) -> BotFacts {
        self.facts.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Tells the server the name of a bot and keeps what it answers. Waits until that has worked once.
    pub async fn hello(&self, bot: &str, username: &str) {
        let here = BotHere { bot: bot.to_owned(), username: username.to_owned() };
        let mut failures = 0_u32;
        while let Err(error) = self.hello_once(&here).await {
            failures += 1;
            if failures == 1 || failures.is_multiple_of(60) {
                tracing::warn!(bot, error = error.code(), failures, "our server does not answer");
            }
            tokio::time::sleep(self.times.pause).await;
        }
        tracing::info!(bot, username, "at work");
    }

    async fn hello_once(&self, here: &BotHere) -> Result<(), blance_client::Error> {
        let facts = self.server.ask(|server| async move { server.hello(here).await }).await?;
        *self.facts.write().unwrap_or_else(PoisonError::into_inner) = facts;
        Ok(())
    }

    /// Says hello again from time to time: brand and addresses may change, and a restored database has forgotten the bot.
    pub async fn keep_in_touch(&self, bot: &'static str, username: String) {
        loop {
            tokio::time::sleep(self.times.hello).await;
            self.hello(bot, &username).await;
        }
    }

    /// Waits a moment after a failure, or less when the program stops.
    pub async fn pause(&self, time: Duration) {
        tokio::select! {
            () = tokio::time::sleep(time) => {}
            () = self.stop.stopping() => {}
        }
    }
}
