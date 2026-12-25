//! Notices from the server to customers. One that Telegram did not take comes again later; whoever has blocked the bot
//! gets nothing more.

use blance_common::{Out, Zone};
use blance_shapes::{Notice, Outgoing};
use futures_util::StreamExt as _;

use super::*;
use crate::home::zone_of;
use crate::post::{Fate, LONGEST, PATIENCE, Post};

/// Different people do not wait for each other.
const AT_ONCE: usize = 8;

pub(super) async fn run(bot: Arc<Bot>, mut post: Post) {
    let stop = bot.home.stop.clone();
    loop {
        let new = tokio::select! {
            new = post.next(25) => new,
            // What the server has just lent comes again after a minute, for the next bot.
            () = stop.stopping() => return,
        };
        let mut sent = futures_util::stream::iter(new).map(|notice| bot.deliver(notice)).buffer_unordered(AT_ONCE);
        // The server hears of each at once: one slow person must not keep back what is known about another.
        while let Some((id, fate, blocked_by)) = sent.next().await {
            post.settle(id, fate);
            post.tell().await;
            // They have let the bot write again, and the server may have heard the two in the wrong order.
            if let Some((person, then)) = blocked_by
                && bot.is_heard_since(person, then)
            {
                bot.tell_is_back(person);
            }
        }
        post.confirm().await;
    }
}

/// A person who has blocked the bot, and when the refused message was begun.
type BlockedBy = Option<(i64, Instant)>;

impl Bot {
    async fn deliver(&self, outgoing: Outgoing) -> (Id<Out>, Fate, BlockedBy) {
        let kind = outgoing.notice.kind().as_str();
        let Some(person) = outgoing.telegram_user_id else { return (outgoing.id, Fate::Done, None) };
        let lang = if outgoing.language == "id" { Lang::Id } else { Lang::En };
        let zone = match outgoing.notice {
            Notice::NewSignIn { .. } | Notice::NewDevice { .. } => self.zone(person).await,
            _ => Zone::jakarta(),
        };
        let Some(words) = words::notice(lang, &outgoing.notice, &zone) else {
            tracing::error!(kind, "there are no words for this notice");
            return (outgoing.id, Fate::Done, None);
        };
        let text = Text::plain(words).silent(outgoing.silent);
        let began = Instant::now();
        let sent = tokio::time::timeout(LONGEST, self.telegram.send_within(person, &text, PATIENCE)).await;
        let fate = sent.as_ref().map_or(Fate::Later, Fate::of);
        match sent {
            Ok(Ok(_)) => tracing::info!(kind, "a notice was sent"),
            Ok(Err(trouble)) => tracing::warn!(kind, error = %trouble, "a notice was not sent"),
            Err(_) => tracing::warn!(kind, "a notice took too long"),
        }
        if fate != Fate::Gone {
            return (outgoing.id, fate, None);
        }
        // Whoever has done something since then can be written to, and gets this one a little later.
        let fate = if self.is_heard_since(person, began) { Fate::Later } else { fate };
        (outgoing.id, fate, Some((person, began)))
    }

    async fn zone(&self, person: i64) -> Zone {
        let user = self.home.server.ask(|server| async move { server.user(person).await }).await;
        user.map_or_else(|_| Zone::jakarta(), |user| zone_of(&user))
    }
}
