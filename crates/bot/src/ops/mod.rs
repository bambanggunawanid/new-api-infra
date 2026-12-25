//! The operators' bot. It tells facts to one group and decides nothing: a Telegram account is easier to steal than a place
//! in our private network. Whatever comes from any other chat is ignored without a word.

mod alerts;
mod words;

use std::sync::Arc;

use blance_shapes::{NoticeKind, Outgoing};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::home::Home;
use crate::post::{Fate, LONGEST, PATIENCE, Post};
use crate::setup;
use crate::telegram::{Button, Press, Telegram, Text, Trouble, Update, button, poll};
use alerts::{Merger, Mutes};

const KINDS: &[&str] = &["callback_query", "my_chat_member"];

struct Bot {
    home: Arc<Home>,
    telegram: Telegram,
    /// The only chat it knows.
    group: i64,
    mutes: Mutes,
}

/// Starts the bot's tasks.
pub fn start(home: Arc<Home>, telegram: Telegram, group: i64) {
    let stop = home.stop.clone();
    stop.spawn(async move {
        let Some(name) = setup::name_of(&telegram, &home, "ops").await else { return };
        setup::introduce_operators(&telegram).await;
        let bot = Arc::new(Bot { home: home.clone(), telegram, group, mutes: Mutes::default() });
        home.hello("ops", &name).await;
        let (stop, pressed) = (home.stop.clone(), bot.clone());
        stop.spawn_to_the_end(async move {
            let (telegram, stop) = (pressed.telegram.clone(), pressed.home.stop.clone());
            poll(&telegram, &stop, KINDS, |update| {
                let bot = pressed.clone();
                async move { bot.handle(update).await }
            })
            .await;
        });
        stop.spawn_to_the_end(bot.tell(Post::new(home.clone(), "ops")));
        home.keep_in_touch("ops", name).await;
    });
}

fn seen() -> Button {
    button("Seen", "seen")
}

/// Summaries and good news need no answer.
fn buttons(kind: NoticeKind) -> Vec<Vec<Button>> {
    match kind {
        NoticeKind::DailySummary | NoticeKind::TestMail | NoticeKind::ProviderBack => Vec::new(),
        _ => vec![vec![seen(), button("Mute 4 hours", format!("mute:{}", kind.as_str()))]],
    }
}

impl Bot {
    /// Brings the alerts of the server to the group.
    async fn tell(self: Arc<Self>, mut post: Post) {
        let mut merger = Merger::new(self.home.times.merge);
        loop {
            // Whole seconds, rounded up: a little late is fine, asking again and again is not.
            let wait = merger.wait(Instant::now()).map_or(25, |wait| wait.as_secs().saturating_add(1).min(25));
            let new = tokio::select! {
                new = post.next(u8::try_from(wait).unwrap_or(25)) => new,
                // What was not confirmed comes again after a minute, for the next bot.
                () = self.home.stop.stopping() => return,
            };
            for (kind, missed) in self.mutes.ended(self.home.now()) {
                if missed > 0 {
                    self.say(&Text::plain(words::mute_is_over(kind, missed))).await;
                }
            }
            for group in merger.take(new, Instant::now()) {
                let fate = self.send(&group).await;
                for alert in &group {
                    post.settle(alert.id, fate);
                }
            }
            post.confirm().await;
        }
    }

    /// Sends alerts of one kind as one message.
    async fn send(&self, group: &[Outgoing]) -> Fate {
        let Some(kind) = group.first().map(|alert| alert.notice.kind()) else { return Fate::Done };
        let now = self.home.now();
        if group.iter().filter(|_| self.mutes.takes(kind, now)).count() > 0 {
            return Fate::Done;
        }
        let facts = self.home.facts();
        let texts = group.iter().map(|alert| words::alert(&alert.notice, &facts)).collect::<Result<Vec<_>, _>>();
        let (title, text) = match texts {
            Ok(texts) if texts.len() == 1 => texts.into_iter().next().unwrap_or_default(),
            Ok(texts) => words::merged(kind, &texts, &facts),
            Err(error) => {
                tracing::error!(kind = kind.as_str(), %error, "the text of an alert is broken");
                // Something went wrong and nobody may miss that, even without its words.
                (words::name(kind), format!("Look at the console: {}", facts.ops_url))
            }
        };
        let silent = group.iter().all(|alert| alert.silent);
        let text = Text::titled(&title, &text).with(buttons(kind)).silent(silent);
        match self.say(&text).await {
            // The group cannot be left out of anything: a wrong number in the settings must not empty the outbox.
            Fate::Gone => Fate::Later,
            fate => fate,
        }
    }

    async fn say(&self, text: &Text) -> Fate {
        let sent = tokio::time::timeout(LONGEST, self.telegram.send_within(self.group, text, PATIENCE)).await;
        match &sent {
            Ok(Ok(_)) => {}
            Ok(Err(Trouble::Closed)) => {
                tracing::error!("the operators' group cannot be reached: add the bot to it and check TG_OPS_CHAT_ID");
            }
            Ok(Err(trouble)) => tracing::error!(error = %trouble, "an alert was not sent"),
            Err(_) => tracing::error!("an alert took too long"),
        }
        sent.as_ref().map_or(Fate::Later, Fate::of)
    }

    async fn handle(&self, update: Update) {
        if let Some(press) = update.callback_query {
            self.press(press).await;
        } else if let Some(change) = update.my_chat_member
            && change.chat.id != self.group
            && !change.chat.is_private()
            && !matches!(change.new_chat_member.status.as_str(), "left" | "kicked")
        {
            // Somebody took the bot into a group of their own.
            let left = self.telegram.call::<Value>("leaveChat", &json!({"chat_id": change.chat.id})).await;
            tracing::warn!(worked = left.is_ok(), "left a group that is not the operators'");
        }
    }

    async fn press(&self, press: Press) {
        let Some(message) = press.message.filter(|message| message.chat.id == self.group) else { return };
        let (who, now) = (press.from.full_name(), self.home.now());
        let (action, kind) = press.data.split_once(':').unwrap_or((&press.data, ""));
        let kind = NoticeKind::parse(kind);
        let (note, rows) = match (action, kind) {
            ("seen", _) => (format!("Seen by {who}, {}", words::clock(now)), Vec::new()),
            ("mute", Some(kind)) => {
                let until = words::clock(self.mutes.mute(kind, now));
                let again = button("Unmute", format!("unmute:{}", kind.as_str()));
                (format!("Muted until {until} by {who}: {}", words::name(kind)), vec![vec![seen(), again]])
            }
            ("unmute", Some(kind)) => {
                let missed = self.mutes.unmute(kind);
                (format!("Unmuted by {who}, {}. Left out meanwhile: {missed}", words::clock(now)), buttons(kind))
            }
            _ => return self.telegram.answer(&press.id, None).await,
        };
        self.telegram.answer(&press.id, None).await;
        // Telegram sends the message along, so nothing has to be remembered for it.
        let words = format!("{}\n\n{note}", message.text.unwrap_or_default());
        let text = Text { text: words, entities: message.entities, ..Text::default() }.with(rows);
        if let Err(trouble) = self.telegram.edit(self.group, message.message_id, &text).await {
            tracing::warn!(error = %trouble, "a message was not changed");
        }
    }
}
