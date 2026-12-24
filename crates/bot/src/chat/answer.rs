//! One question and its answer: a view of the text about once a second, then the finished text as a message.
//!
//! Reading the model and the Stop button never wait for Telegram. At most one view is on its way, and it always shows the
//! newest text; there is never a queue of old ones.

use std::pin::Pin;

use blance_client::ask::{Answer, Lost, Part, Question, Stop as End, Turn, Why};
use blance_client::{Error, Inside};
use blance_common::{Id, Req};
use blance_money::Micros;
use futures_util::future::BoxFuture;
use tokio::time::{Instant, MissedTickBehavior};

use super::memory::{Answered, with_question};
use super::reasons::{AFTER_STOP, AT_THE_END};
use super::{Ask, Chat, Lang, TelegramUser, words};
use crate::server::{Server, has_moved};
use crate::telegram::{Incoming, Text, Trouble, button};

/// The longest answer. The server holds money for the longest one, so a small number keeps small balances usable.
const LONGEST: u64 = 4_096;
/// Telegram shows a view for 30 seconds. Before that it comes again, also when nothing is new.
const VIEW_LASTS: std::time::Duration = std::time::Duration::from_secs(20);

/// How the writing ended.
enum Ending {
    /// With what the receipt says that it cost.
    Finished(End, Option<Micros>),
    Stopped,
    Restarting,
    Lost(Box<Lost>),
}

/// The answer: first the question on its way, then the words.
enum Source {
    Opening(BoxFuture<'static, Result<Answer, Box<Lost>>>),
    Reading(Box<Answer>),
}

impl Source {
    /// The next part. Dropping the future loses nothing.
    async fn next(&mut self) -> Result<Option<Part>, Box<Lost>> {
        loop {
            match self {
                Self::Opening(opening) => *self = Self::Reading(Box::new(opening.await?)),
                Self::Reading(answer) => return answer.next().await,
            }
        }
    }

    /// The number of the request, as soon as the server has given one.
    fn request(&self) -> Option<Id<Req>> {
        match self {
            Self::Opening(_) => None,
            Self::Reading(answer) => answer.request_id(),
        }
    }
}

/// What the model wrote, as messages. Those in which nobody would see anything are left out: Telegram refuses them.
pub(super) fn messages(text: &str) -> Vec<Text> {
    let all = blance_markdown::to_telegram(&blance_markdown::parse(text));
    all.into_iter().filter(|message| message.text.chars().any(is_visible)).map(Text::from).collect()
}

/// Not a space, a sign for the direction of writing or another letter without a picture.
fn is_visible(c: char) -> bool {
    let hidden =
        ['\u{ad}', '\u{34f}', '\u{61c}', '\u{115f}', '\u{1160}', '\u{2800}', '\u{3164}', '\u{feff}', '\u{ffa0}'];
    let is_format = matches!(c, '\u{180b}'..='\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0000}'..='\u{e0fff}');
    !(c.is_whitespace() || c.is_control() || is_format || hidden.contains(&c))
}

/// Asks the active server, and the other one when the first has certainly done nothing.
async fn open(server: Server, person: i64, question: Question) -> Result<Answer, Box<Lost>> {
    let nobody = |error: Error, question: &Question, at| {
        Box::new(Lost { model: question.model.clone(), sent_at: at, request: None, why: Why::NotSent(error) })
    };
    let ask = async |inside: Inside| inside.models(person).ask(&question).await;
    let at = blance_common::Ms::new(0);
    let lost = match server.active().await {
        Ok(inside) => match ask(inside).await {
            Ok(answer) => return Ok(answer),
            Err(lost) => lost,
        },
        Err(error) => return Err(nobody(error, &question, at)),
    };
    if !matches!(&lost.why, Why::NotSent(error) | Why::Refused(error) if has_moved(error)) {
        return Err(lost);
    }
    server.forget();
    match server.active().await {
        Ok(inside) => ask(inside).await,
        Err(_) => Err(lost),
    }
}

impl Ask {
    /// The whole way of one question.
    pub(super) async fn run(self, message: Incoming) {
        let (chat, person) = (self.chat.clone(), self.person);
        let loaded = tokio::select! {
            loaded = self.load(&message) => loaded,
            // No model was asked.
            () = self.stop.cancelled() => return self.say(words::stopped(self.lang, Some(Micros::ZERO), false)).await,
        };
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(words) => return self.say(words).await,
        };
        let said = message.text.or(message.caption).unwrap_or_default();
        let (number, turns) = chat.memory().open(person, self.user.link_id, chat.home.now());
        let mut turn = Turn::user(said.clone());
        let mut kept = said;
        if let Some(loaded) = &loaded {
            kept = format!("{}\n{kept}", words::file_was_here(&loaded.file.name));
            turn = turn.with(vec![loaded.file.clone()]);
        }
        let question = Question {
            model: self.user.model.clone().unwrap_or_default(),
            system: words::SYSTEM.to_owned(),
            turns: with_question(turns, turn),
            longest: LONGEST,
        };
        let (text, ending, request) = self.write(question).await;
        // The files are not needed any more, and somebody else may be waiting for the place.
        drop(loaded);
        // What was refused or never sent is no question that counts.
        if !matches!(&ending, Ending::Lost(lost) if !lost.may_be_charged()) {
            chat.count_today(person, &self.user);
        }
        let messages = messages(&text);
        let has_text = !messages.is_empty();
        let mut is_whole = true;
        if has_text {
            is_whole = chat.tell_all(person, &messages).await;
            let answered = Answered { number, draft: self.draft, question: kept, answer: text };
            chat.memory().add(person, answered, chat.home.now());
        }
        // Asking for the cost may take a while, and nobody has to wait for that.
        self.is_written();
        if !is_whole {
            chat.offer_again(person, self.lang, self.draft).await;
        }
        let note = match ending {
            Ending::Finished(End::Length, _) => Some(words::longest_reached(self.lang)),
            Ending::Finished(End::Refusal, paid) => Some(words::declined(self.lang, paid, has_text)),
            Ending::Finished(..) if has_text => None,
            Ending::Finished(_, paid) => Some(words::nothing_said(self.lang, paid)),
            Ending::Stopped => Some(words::stopped(self.lang, self.paid(request, AFTER_STOP).await, has_text)),
            Ending::Restarting => Some(words::restarting(self.lang, self.paid(request, AT_THE_END).await, has_text)),
            Ending::Lost(lost) => {
                tracing::info!(code = lost.code(), "an answer was not finished");
                Some(self.why(&lost, has_text).await)
            }
        };
        if let Some(note) = note {
            self.say(note).await;
        }
    }

    async fn say(&self, words: String) {
        if let Err(trouble) = self.chat.telegram.send_answer(self.person, &Text::plain(words)).await {
            tracing::warn!(error = %trouble, "a message was not sent");
        }
    }

    fn view(&self, text: Text) -> Pin<Box<dyn Future<Output = Result<(), Trouble>> + Send>> {
        let (telegram, person, draft) = (self.chat.telegram.clone(), self.person, self.draft);
        Box::pin(async move { telegram.draft(person, draft, &text).await })
    }

    /// Reads the answer and shows it while it grows.
    async fn write(&self, question: Question) -> (String, Ending, Option<Id<Req>>) {
        let home = &self.chat.home;
        let mut source = Source::Opening(Box::pin(open(home.server.clone(), self.person, question)));
        let began = Instant::now();
        let mut text = String::new();
        let mut on_its_way = Some(self.view(Text::plain(words::thinking(self.lang, std::time::Duration::ZERO))));
        let (mut is_new, mut shown_at, mut quiet_until) = (false, began, began);
        let mut tick = tokio::time::interval_at(began + home.times.draft, home.times.draft);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut time_is_up = Box::pin(async {
            home.stop.stopping().await;
            tokio::time::sleep(home.times.last_answers).await;
        });
        let ending = loop {
            tokio::select! {
                biased;
                () = self.stop.cancelled() => break Ending::Stopped,
                () = &mut time_is_up => break Ending::Restarting,
                part = source.next() => match part {
                    Ok(Some(Part::Text(piece))) => {
                        text.push_str(&piece);
                        is_new = true;
                    }
                    Ok(Some(Part::Thinking(_))) => {}
                    Ok(Some(Part::Done(finished))) => {
                        let paid = finished.receipt.map(|receipt| receipt.cost_idr_micro);
                        break Ending::Finished(finished.stop, paid);
                    }
                    Ok(None) => break Ending::Finished(End::End, None),
                    Err(lost) => break Ending::Lost(lost),
                },
                arrived = async { match &mut on_its_way {
                    Some(view) => view.await,
                    None => std::future::pending().await,
                }} => {
                    on_its_way = None;
                    if let Err(Trouble::TooMany(wait)) = arrived {
                        quiet_until = Instant::now() + wait;
                        is_new = true;
                    }
                }
                _ = tick.tick(), if on_its_way.is_none() => {
                    let now = Instant::now();
                    if now >= quiet_until && (is_new || now - shown_at >= VIEW_LASTS) {
                        (is_new, shown_at) = (false, now);
                        on_its_way = Some(self.view(self.newest(&text, began)));
                    }
                }
            }
        };
        // Closes the connection now, so that the server stops the model and settles.
        let request = source.request();
        drop(source);
        if let Some(view) = on_its_way {
            // A view must not appear under the finished message.
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), view).await;
        }
        (text, ending, request)
    }

    /// The end of the text so far, as far as it fits into one message.
    fn newest(&self, text: &str, began: Instant) -> Text {
        let last = messages(text).pop();
        last.unwrap_or_else(|| Text::plain(words::thinking(self.lang, began.elapsed())))
    }
}

impl Chat {
    /// Sends the messages of an answer. `false`: Telegram has not confirmed all of them.
    async fn tell_all(&self, person: i64, messages: &[Text]) -> bool {
        let mut is_whole = true;
        for message in messages {
            match self.telegram.send_answer(person, message).await {
                Ok(_) => {}
                // It may have arrived, and nobody wants to read it twice. The next part can still come.
                Err(Trouble::Unknown) => {
                    tracing::warn!("nobody knows whether a part of an answer arrived");
                    is_whole = false;
                }
                Err(trouble) => {
                    tracing::warn!(error = %trouble, "an answer was not sent");
                    return false;
                }
            }
        }
        is_whole
    }

    /// The answer is paid. Whoever has not got all of it gets it from the memory of the bot, without a new question.
    async fn offer_again(&self, person: i64, lang: Lang, draft: i64) {
        let again = button(words::send_again(lang), format!("a:{draft}"));
        let note = Text::plain(words::may_be_missing(lang)).with(vec![vec![again]]);
        if let Err(trouble) = self.telegram.send_answer(person, &note).await {
            tracing::warn!(error = %trouble, "a message was not sent");
        }
    }

    /// The last answer, if it is this one and the bot still has it.
    pub fn answer(&self, person: i64, user: &TelegramUser, draft: i64) -> Option<String> {
        self.memory().answer(person, user.link_id, draft, self.home.now())
    }

    /// Sends an answer from the memory once more.
    pub async fn send_again(&self, person: i64, lang: Lang, draft: i64, answer: &str) {
        if !self.tell_all(person, &messages(answer)).await {
            self.offer_again(person, lang, draft).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_in_which_nobody_would_see_anything_is_no_message() {
        for nothing in [
            "",
            " \n",
            "![](https://evil.example/x)",
            "[](https://evil.example)",
            "```\n```",
            "&nbsp;",
            "\u{200b}\u{202e}",
            "\u{2800}",
        ] {
            assert!(messages(nothing).is_empty(), "{nothing:?}");
        }
        for something in ["a", ".", "\u{1f44d}", "你好", "`x`", "---"] {
            assert_eq!(messages(something).len(), 1, "{something:?}");
        }
    }
}
