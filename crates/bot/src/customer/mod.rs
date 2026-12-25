//! The customers' bot. It writes only in private chats and only to people who have written to it or connected it.

mod back;
mod desk;
mod keys;
mod link;
mod models;
mod money;
mod notices;
mod settings;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blance_client::Error;
use blance_common::{Id, Key as KeyRef, Ms};
use blance_shapes::{Code, TelegramUser};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::bounded::{Count, Counter, Recent};
use crate::chat::Chat;
use crate::home::Home;
use crate::queue::{Queues, Worker};
use crate::server::is_unknown;
use crate::telegram::{Incoming, Person, Press, Telegram, Text, Update, poll};
use crate::words::{self, Lang};
use crate::{post, setup};

const KINDS: &[&str] = &["message", "callback_query", "my_chat_member", "stopped_message_generation"];
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);
/// A message of this length may be the beginning of a longer text: Telegram cuts between 2,048 and 4,096 characters.
const CUT: usize = 2_048;
/// A question put together from several messages, in bytes. What comes after that is a message of its own.
const LONGEST_TEXT: usize = 64 << 10;

/// Words alone, and no command.
fn is_piece(update: &Update) -> bool {
    let text = update.message.as_ref().and_then(|message| message.text.as_deref());
    text.is_some_and(|text| !text.starts_with('/'))
}

/// The bot and what it counts.
pub struct Bot {
    home: Arc<Home>,
    telegram: Telegram,
    /// Its own name, without the @.
    name: String,
    queues: Queues,
    counters: Mutex<Counters>,
    memory: Mutex<Memory>,
    /// `None`: `BOT_CHAT` is off.
    chat: Option<Arc<Chat>>,
    /// Pictures that are drawn at the same moment.
    pencils: Semaphore,
    /// People for whom the bot looks whether they have pressed Allow, or tells the server that they are back.
    waiting: Arc<Semaphore>,
}

struct Counters {
    messages: Counter,
    presses: Counter,
    /// Answers to people who are not connected.
    strangers: Counter,
    wrong_codes: Counter,
}

/// What the bot remembers about people for a while.
struct Memory {
    /// The language in which they were answered last.
    languages: Recent<Lang>,
    /// When they did something last. Whoever does something has not blocked the bot.
    heard: Recent<Instant>,
    /// Keys that they paused here, and until when they can take that back.
    pauses: Recent<Vec<(Id<KeyRef>, Ms)>>,
    /// Ends the look for Allow. A person has one: a new link takes the place of the one before.
    looks: Recent<CancellationToken>,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            languages: Recent::new(10_000, HOUR * 24),
            heard: Recent::new(10_000, MINUTE * 10),
            pauses: Recent::new(10_000, keys::UNDO),
            looks: Recent::new(1_000, link::PATIENCE * 2),
        }
    }
}

/// Whom an answer goes to.
struct Reader {
    /// In a private chat both are the same number.
    id: i64,
    lang: Lang,
    /// `None`: not connected.
    user: Option<TelegramUser>,
}

/// Starts the bot's tasks.
pub fn start(home: Arc<Home>, telegram: Telegram, chat: bool) {
    let stop = home.stop.clone();
    stop.spawn(async move {
        let Some(name) = setup::name_of(&telegram, &home, "customer").await else { return };
        let chat = chat.then(|| Arc::new(Chat::new(home.clone(), telegram.clone())));
        let has_chat = chat.is_some();
        let bot = Arc::new(Bot {
            home: home.clone(),
            telegram: telegram.clone(),
            name: name.clone(),
            queues: Queues::default(),
            counters: Mutex::new(Counters {
                messages: Counter::new(20, MINUTE),
                presses: Counter::new(40, MINUTE),
                strangers: Counter::new(1, MINUTE),
                wrong_codes: Counter::new(5, HOUR),
            }),
            memory: Mutex::default(),
            chat,
            pencils: Semaphore::new(2),
            waiting: Arc::new(Semaphore::new(200)),
        });
        // It answers people also while our server is away: then it says so.
        let (stop, people) = (home.stop.clone(), bot.clone());
        stop.spawn_to_the_end(async move {
            let (telegram, stop) = (people.telegram.clone(), people.home.stop.clone());
            poll(&telegram, &stop, KINDS, |update| {
                people.take(update);
                std::future::ready(())
            })
            .await;
        });
        home.hello("customer", &name).await;
        setup::introduce(&telegram, &home, has_chat).await;
        stop.spawn_to_the_end(notices::run(bot, post::Post::new(home.clone(), "customer")));
        home.keep_in_touch("customer", name).await;
    });
}

impl Bot {
    /// Stop works at once; everything else waits for what the same chat did before.
    fn take(self: &Arc<Self>, update: Update) {
        tracing::debug!(kind = update.kind(), "an update");
        if let (Some(stopped), Some(chat)) = (&update.stopped_message_generation, &self.chat) {
            chat.stop(stopped.chat.id, Some(stopped.draft_id));
            return;
        }
        self.has_heard(&update);
        if let Some(mut worker) = self.queues.put(update) {
            let bot = self.clone();
            self.home.stop.spawn_to_the_end(async move {
                while let Some(update) = worker.next() {
                    bot.handle(update, &mut worker).await;
                }
            });
        }
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn handle(self: &Arc<Self>, update: Update, worker: &mut Worker) {
        if let Some(message) = update.message {
            self.message(message, worker).await;
        } else if let Some(press) = update.callback_query {
            self.press(press).await;
        } else if let Some(change) = update.my_chat_member {
            let chat = change.chat;
            match change.new_chat_member.status.as_str() {
                // Blocked. The next notice gets a refusal, and the server hears of it.
                "left" | "kicked" => self.forget(chat.id),
                _ if !chat.is_private() => self.leave(chat.id).await,
                _ => self.tell_is_back(chat.id),
            }
        }
    }

    async fn leave(&self, group: i64) {
        if let Err(trouble) = self.telegram.call::<Value>("leaveChat", &json!({"chat_id": group})).await {
            tracing::warn!(error = %trouble, "a group could not be left");
        }
    }

    fn forget(&self, person: i64) {
        if let Some(chat) = &self.chat {
            chat.stop(person, None);
            chat.forget(person);
        }
    }

    fn count(&self, which: impl FnOnce(&mut Counters) -> &mut Counter, person: i64) -> Count {
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        which(&mut counters).add(person, self.home.now())
    }

    async fn message(self: &Arc<Self>, message: Incoming, worker: &mut Worker) {
        if !message.chat.is_private() {
            return self.leave(message.chat.id).await;
        }
        let Some(from) = message.from.as_ref().filter(|from| !from.is_bot) else { return };
        let is_said = message.text.is_some() || !message.photo.is_empty() || message.document.is_some();
        // What Telegram itself reports, such as a pinned message, is nobody's question.
        if !is_said && !message.is_unreadable() {
            return;
        }
        match self.count(|counters| &mut counters.messages, from.id) {
            Count::Fine => {}
            Count::Full => {
                let known = self.memory().languages.get(from.id, self.home.now()).copied();
                let lang = known.unwrap_or_else(|| Lang::of_app(&from.language_code));
                return self.say(from.id, words::too_fast(lang)).await;
            }
            Count::Over => return,
        }
        let Some(reader) = self.reader(from).await else { return };
        let command = message.text.as_deref().and_then(|text| self.command(text));
        let Some((command, rest)) = command else {
            return self.question(&reader, message, worker).await;
        };
        let support = self.home.facts().support_email;
        match command.as_str() {
            // Everybody may read these.
            "privacy" => self.say(reader.id, words::privacy(reader.lang, self.chat.is_some(), &support)).await,
            "paysupport" => self.say(reader.id, words::paysupport(reader.lang, &support)).await,
            "help" => self.say(reader.id, words::help(reader.lang, self.chat.is_some())).await,
            "start" if !rest.is_empty() => self.offer(&reader, &rest).await,
            command => {
                let Some(user) = self.guest(&reader).await else { return };
                match command {
                    "start" => {
                        let (cap, period) = (user.cap_idr_micro, user.cap_period);
                        self.say(reader.id, words::connected(reader.lang, self.chat.is_some(), cap, period)).await;
                    }
                    "balance" => self.balance(&reader, user, None).await,
                    "usage" => self.usage(&reader, user).await,
                    "keys" => self.keys(&reader, None, 1, None).await,
                    "settings" => self.settings(&reader, user, None).await,
                    "unlink" => self.ask_to_unlink(&reader).await,
                    "new" if self.chat.is_some() => {
                        self.forget(reader.id);
                        self.say(reader.id, words::new_conversation(reader.lang)).await;
                    }
                    "model" if self.chat.is_some() => self.models(&reader, user, None, None).await,
                    _ => self.say(reader.id, words::unknown_command(reader.lang)).await,
                }
            }
        }
    }

    /// `/balance@our_bot now` is `("balance", "now")`. A command for another bot is none.
    fn command(&self, text: &str) -> Option<(String, String)> {
        let line = text.strip_prefix('/')?;
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let (word, bot) = word.split_once('@').unwrap_or((word, &self.name));
        (bot.eq_ignore_ascii_case(&self.name) && !word.is_empty())
            .then(|| (word.to_ascii_lowercase(), rest.trim().to_owned()))
    }

    async fn question(&self, reader: &Reader, mut message: Incoming, worker: &mut Worker) {
        let Some(user) = self.guest(reader).await else { return };
        let Some(chat) = &self.chat else {
            return self.say(reader.id, words::chat_is_off(reader.lang)).await;
        };
        if user.model.is_none() {
            return self.models(reader, user, None, Some(words::choose_model(reader.lang))).await;
        }
        if let Some(text) = &mut message.text {
            self.add_the_rest(text, worker).await;
        }
        if let Some(words) = chat.take(reader.id, reader.lang, user, message) {
            self.say(reader.id, words).await;
        }
    }

    /// Telegram cuts a text above 4,096 characters into several messages, at a space in the second half. Without this the
    /// first piece would be answered, and paid, and the question at the end would be refused.
    async fn add_the_rest(&self, text: &mut String, worker: &mut Worker) {
        let is_cut = |piece: &str| piece.encode_utf16().count() >= CUT;
        let mut may_go_on = is_cut(text);
        while may_go_on {
            tokio::time::sleep(self.home.times.next_piece).await;
            may_go_on = false;
            while text.len() < LONGEST_TEXT
                && let Some(update) = worker.next_if(is_piece)
                && let Some(piece) = update.message.and_then(|message| message.text)
            {
                may_go_on = is_cut(&piece);
                text.push('\n');
                text.push_str(&piece);
                if !may_go_on {
                    break;
                }
            }
        }
    }

    async fn press(self: &Arc<Self>, press: Press) {
        let person = press.from.id;
        if self.count(|counters| &mut counters.presses, person) != Count::Fine {
            return self.telegram.answer(&press.id, None).await;
        }
        let place = press.message.as_ref().filter(|message| message.chat.is_private() && message.chat.id == person);
        let Some(message) = place.map(|message| message.message_id) else {
            return self.telegram.answer(&press.id, None).await;
        };
        let Some(reader) = self.reader(&press.from).await else {
            return self.telegram.answer(&press.id, None).await;
        };
        // The words of a button come from the person's telephone. They choose what is asked; the server decides.
        let parts: Vec<&str> = press.data.splitn(4, ':').collect();
        match parts.as_slice() {
            ["l", "yes", code] => {
                self.telegram.answer(&press.id, None).await;
                self.claim(&reader, &press.from, code, message).await;
            }
            ["l", "no"] => {
                self.telegram.answer(&press.id, None).await;
                self.change(reader.id, message, Text::plain(words::not_connected(reader.lang))).await;
            }
            parts => {
                let Some(user) = &reader.user.clone().filter(|user| user.linked && user.active) else {
                    self.telegram.answer(&press.id, None).await;
                    let _ = self.guest(&reader).await;
                    return;
                };
                self.pressed(&reader, user, &press.id, message, parts).await;
            }
        }
    }

    async fn pressed(&self, reader: &Reader, user: &TelegramUser, press: &str, message: i64, parts: &[&str]) {
        match *parts {
            ["b"] => {
                self.telegram.answer(press, Some(&words::up_to_date(reader.lang))).await;
                self.balance(reader, user, Some(message)).await;
            }
            ["k", what, page, key] => {
                self.telegram.answer(press, None).await;
                self.press_key(reader, message, what, page.parse().unwrap_or(1), key).await;
            }
            ["k", page] => {
                self.telegram.answer(press, None).await;
                self.keys(reader, Some(message), page.parse().unwrap_or(1), None).await;
            }
            ["s", what, value] => self.press_setting(reader, user, press, message, what, value).await,
            ["m", "page", page] if self.chat.is_some() => {
                self.telegram.answer(press, None).await;
                self.models(reader, user, Some((message, page.parse().unwrap_or(1))), None).await;
            }
            ["m", "set", ref model @ ..] if self.chat.is_some() => {
                self.telegram.answer(press, None).await;
                self.choose(reader, message, &model.join(":")).await;
            }
            ["a", draft] => {
                self.telegram.answer(press, None).await;
                if let (Some(chat), Ok(draft)) = (&self.chat, draft.parse()) {
                    // The button has done its work. When the answer gets lost again, there will be a new one.
                    let answer = chat.answer(reader.id, user, draft);
                    let words = match &answer {
                        Some(_) => words::is_sent_again(reader.lang),
                        None => words::answer_is_forgotten(reader.lang),
                    };
                    self.change(reader.id, message, Text::plain(words)).await;
                    if let Some(answer) = answer {
                        chat.send_again(reader.id, reader.lang, draft, &answer).await;
                    }
                }
            }
            ["u", answer] => {
                self.telegram.answer(press, None).await;
                self.unlink(reader, message, answer == "yes").await;
            }
            _ => self.telegram.answer(press, None).await,
        }
    }
}
