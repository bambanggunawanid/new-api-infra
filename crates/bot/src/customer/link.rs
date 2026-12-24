//! Connecting needs two confirmations: Connect here, and Allow on the website (30-accounts.md 17).

use blance_common::Tgl;
use blance_shapes::{LinkCheck, LinkClaim};

use super::*;
use crate::telegram::button;

/// As long as the website waits for Allow.
pub(super) const PATIENCE: Duration = Duration::from_secs(600);

/// What the website makes: 22 letters and digits. Anything else is not asked for.
fn is_code(text: &str) -> bool {
    text.len() == 22 && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Bot {
    /// `/start <code>`: shows whose account it is. Nothing is connected by opening a link.
    pub(super) async fn offer(&self, reader: &Reader, code: &str) {
        if self.may_not_try(reader.id) {
            return;
        }
        if !is_code(code) {
            return self.wrong_code(reader, None).await;
        }
        let check = LinkCheck { code: code.to_owned(), telegram_user_id: reader.id };
        let check = &check;
        match self.home.server.ask(|server| async move { server.check_link(check).await }).await {
            Ok(offer) => {
                let is_other = reader.user.as_ref().is_some_and(|user| user.linked);
                let question = Text::plain(words::connect_question(reader.lang, &offer, is_other));
                let buttons = vec![
                    button(words::connect(reader.lang), format!("l:yes:{code}")),
                    button(words::cancel(reader.lang), "l:no"),
                ];
                self.send(reader.id, &question.with(vec![buttons])).await;
            }
            Err(error) => self.no_link(reader, None, &error).await,
        }
    }

    /// The person pressed Connect. The customer still has to press Allow on the website.
    pub(super) async fn claim(self: &Arc<Self>, reader: &Reader, person: &Person, code: &str, message: i64) {
        if self.may_not_try(reader.id) || !is_code(code) {
            return;
        }
        let claim = LinkClaim {
            code: code.to_owned(),
            telegram_user_id: reader.id,
            name: person.name(),
            username: Some(person.username.clone()).filter(|name| !name.is_empty()),
            language: reader.lang.as_str().to_owned(),
        };
        let claim = &claim;
        match self.home.server.ask(|server| async move { server.claim_link(claim).await }).await {
            Ok(claimed) => {
                self.change(reader.id, message, Text::plain(words::now_allow(reader.lang))).await;
                self.wait_for_allow(reader, claimed.link_id);
            }
            Err(error) => self.no_link(reader, Some(message), &error).await,
        }
    }

    fn may_not_try(&self, person: i64) -> bool {
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        counters.wrong_codes.is_full(person, self.home.now())
    }

    async fn no_link(&self, reader: &Reader, message: Option<i64>, error: &Error) {
        if is_unknown(error) {
            self.wrong_code(reader, message).await;
        } else if error.refused().is_some_and(|refused| refused.status == 403) {
            let support = self.home.facts().support_email;
            self.show(reader.id, message, Text::plain(words::barred(reader.lang, &support))).await;
        } else if error.is(Code::TooManyAttempts) {
            self.show(reader.id, message, Text::plain(words::too_many_codes(reader.lang))).await;
        } else {
            self.sorry(reader, error).await;
        }
    }

    /// Five in an hour, then an hour of silence.
    async fn wrong_code(&self, reader: &Reader, message: Option<i64>) {
        self.count(|counters| &mut counters.wrong_codes, reader.id);
        let words = if self.may_not_try(reader.id) {
            words::too_many_codes(reader.lang)
        } else {
            words::code_expired(reader.lang)
        };
        self.show(reader.id, message, Text::plain(words)).await;
    }

    /// Looks until the website has said Allow or Refuse to this link, and then says so.
    fn wait_for_allow(self: &Arc<Self>, reader: &Reader, claimed: Id<Tgl>) {
        let (bot, id, lang) = (self.clone(), reader.id, reader.lang);
        let newer = CancellationToken::new();
        {
            let mut memory = self.memory();
            if let Some(older) = memory.looks.remove(id) {
                older.cancel();
            }
            memory.looks.put(id, newer.clone(), self.home.now());
        }
        // With too many waiting, the person finds out by sending a command.
        let Ok(place) = self.waiting.clone().try_acquire_owned() else { return };
        self.home.stop.spawn(async move {
            let _place = place;
            // The server ends the link in time. Only when it cannot be asked, the bot ends its looking by itself.
            let end = bot.home.now().plus(PATIENCE + MINUTE);
            let words = loop {
                tokio::select! {
                    () = newer.cancelled() => return,
                    () = tokio::time::sleep(bot.home.times.allow) => {}
                }
                match bot.home.server.ask(|server| async move { server.user(id).await }).await {
                    Ok(user) if user.linked && user.link_id == claimed => {
                        break words::connected(lang, bot.chat.is_some(), user.cap_idr_micro, user.cap_period);
                    }
                    Ok(user) if user.waiting.contains(&claimed) => {}
                    Ok(user) if user.linked => break words::old_one_stays(lang),
                    Ok(_) => break words::allow_is_over(lang),
                    Err(error) if is_unknown(&error) => break words::allow_is_over(lang),
                    Err(_) => {}
                }
                if bot.home.now() > end {
                    break words::allow_is_over(lang);
                }
            };
            bot.say(id, words).await;
        });
    }

    pub(super) async fn ask_to_unlink(&self, reader: &Reader) {
        let buttons = vec![button(words::yes_disconnect(reader.lang), "u:yes"), button(words::no(reader.lang), "u:no")];
        self.send(
            reader.id,
            &Text::plain(words::unlink_question(reader.lang, self.chat.is_some())).with(vec![buttons]),
        )
        .await;
    }

    pub(super) async fn unlink(&self, reader: &Reader, message: i64, is_sure: bool) {
        if !is_sure {
            return self.change(reader.id, message, Text::plain(words::still_connected(reader.lang))).await;
        }
        let id = reader.id;
        self.forget(id);
        match self.home.server.ask(|server| async move { server.unlink(id).await }).await {
            Err(error) if !is_unknown(&error) => self.sorry(reader, &error).await,
            _ => self.change(id, message, Text::plain(words::disconnected(reader.lang))).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_the_website_makes_is_a_code() {
        assert!(is_code("7Kq2mZ0aBcDeFgHiJkLmNo"));
        for wrong in ["", "short", "7Kq2mZ0aBcDeFgHiJkLmN/", "7Kq2mZ0aBcDeFgHiJkLmNo7"] {
            assert!(!is_code(wrong), "{wrong}");
        }
    }
}
