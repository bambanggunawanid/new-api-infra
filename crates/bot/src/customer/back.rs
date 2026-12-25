//! Who can be written to. Telegram says once that somebody has let the bot write again, and that word can get lost. So
//! everything that a person does counts too: whoever writes or presses has not blocked the bot.

use super::*;

impl Bot {
    /// Remembers that a person has done something, unless it was blocking the bot.
    pub(super) fn has_heard(&self, update: &Update) {
        let change = update.my_chat_member.as_ref().map(|change| change.new_chat_member.status.as_str());
        if !matches!(change, Some("left" | "kicked")) {
            self.memory().heard.put(update.chat(), Instant::now(), self.home.now());
        }
    }

    /// Whether a person has done something since then.
    pub(super) fn is_heard_since(&self, person: i64, then: Instant) -> bool {
        self.memory().heard.get(person, self.home.now()).is_some_and(|at| *at >= then)
    }

    /// Tells the server that a person gets notices again, until it has heard that.
    pub(super) fn tell_is_back(self: &Arc<Self>, person: i64) {
        // With too many waiting, the next message of the person does it.
        let Ok(place) = self.waiting.clone().try_acquire_owned() else { return };
        let bot = self.clone();
        self.home.stop.spawn(async move {
            let _place = place;
            let mut failures = 0_u32;
            while let Err(error) = bot.home.server.ask(|server| async move { server.came_back(person).await }).await {
                if failures == 0 {
                    tracing::warn!(error = error.code(), "nobody heard that somebody is back");
                }
                failures += 1;
                tokio::time::sleep(bot.home.times.pause * (1 << failures.min(4))).await;
            }
        });
    }
}
