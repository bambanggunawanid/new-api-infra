//! Asking a model. Built whole, and off until the owner has decided about Telegram's rules (`BOT_CHAT`).
//!
//! Every question is paid by the key of the link, whose cap the server keeps. The bot sets limits of its own before that,
//! so that nobody can fill its memory or empty their own balance by a mistake.

mod answer;
mod files;
mod memory;
mod reasons;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blance_shapes::TelegramUser;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::bounded::{PerDay, Recent};
use crate::home::{Home, zone_of};
use crate::telegram::{Incoming, Telegram};
use crate::words::{self, Lang};
use memory::Memory;

/// Answers that are written at the same moment, for everybody together.
const MOST_ANSWERS: usize = 64;
/// Files in memory at the same moment, in KiB.
const MOST_FILES: usize = 32 << 10;
const MOST_A_DAY: u32 = 300;

pub struct Chat {
    home: Arc<Home>,
    telegram: Telegram,
    memory: Mutex<Memory>,
    /// The one answer that is being written for a person.
    runs: Mutex<HashMap<i64, Run>>,
    places: Arc<Semaphore>,
    files: Arc<Semaphore>,
    day: Mutex<PerDay>,
    /// The last group of pictures that somebody sent: only its first is read.
    albums: Mutex<Recent<String>>,
    next_draft: AtomicI64,
}

struct Run {
    draft: i64,
    stop: CancellationToken,
}

/// One question on its way, with its places. All of them are free again when it is dropped.
struct Ask {
    chat: Arc<Chat>,
    person: i64,
    lang: Lang,
    user: TelegramUser,
    draft: i64,
    stop: CancellationToken,
    _place: OwnedSemaphorePermit,
}

impl Ask {
    /// Nothing is written any more: the person may ask the next question.
    fn is_written(&self) {
        let mut runs = self.chat.runs();
        if runs.get(&self.person).is_some_and(|run| run.draft == self.draft) {
            runs.remove(&self.person);
        }
    }
}

impl Drop for Ask {
    fn drop(&mut self) {
        self.is_written();
    }
}

impl Chat {
    pub fn new(home: Arc<Home>, telegram: Telegram) -> Self {
        // Seconds of the clock: a restarted bot must not go on with the drafts of the one before.
        let first_draft = home.now().get().div_euclid(1_000).rem_euclid(1_000_000_000) + 1;
        Self {
            home,
            telegram,
            memory: Mutex::new(Memory::default()),
            runs: Mutex::default(),
            places: Arc::new(Semaphore::new(MOST_ANSWERS)),
            files: Arc::new(Semaphore::new(MOST_FILES)),
            day: Mutex::new(PerDay::new(MOST_A_DAY)),
            albums: Mutex::new(Recent::new(1_000, Duration::from_secs(600))),
            next_draft: AtomicI64::new(first_draft),
        }
    }

    fn runs(&self) -> MutexGuard<'_, HashMap<i64, Run>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn day(&self) -> MutexGuard<'_, PerDay> {
        self.day.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One more question that went to a model, on this day of the account's calendar.
    fn count_today(&self, person: i64, user: &TelegramUser) {
        self.day().add(person, &zone_of(user), self.home.now());
    }

    /// Ends the answer that is being written for a person; with `draft` only if it is that one.
    pub fn stop(&self, person: i64, draft: Option<i64>) {
        if let Some(run) = self.runs().get(&person).filter(|run| draft.is_none_or(|draft| draft == run.draft)) {
            run.stop.cancel();
        }
    }

    /// Forgets a conversation, also the part that is being written now.
    pub fn forget(&self, person: i64) {
        self.memory().forget(person);
    }

    /// Starts an answer. It goes on by itself; `Some` is what the person should hear instead.
    pub fn take(self: &Arc<Self>, person: i64, lang: Lang, user: &TelegramUser, message: Incoming) -> Option<String> {
        if message.is_unreadable() {
            return Some(words::unreadable(lang));
        }
        if let Some(album) = &message.media_group_id {
            let mut albums = self.albums.lock().unwrap_or_else(PoisonError::into_inner);
            let known = albums.get(person, self.home.now()).cloned();
            if known.as_deref() == Some(album) {
                // Told once: with the second picture.
                albums.put(person, format!("{album}+"), self.home.now());
                return Some(words::one_file(lang));
            }
            if known.is_some_and(|known| known.strip_suffix('+') == Some(album)) {
                return None;
            }
            albums.put(person, album.clone(), self.home.now());
        }
        match self.seat(person, lang, user) {
            Ok(ask) => {
                self.home.stop.spawn_to_the_end(ask.run(message));
                None
            }
            Err(words) => Some(words),
        }
    }

    fn seat(self: &Arc<Self>, person: i64, lang: Lang, user: &TelegramUser) -> Result<Ask, String> {
        if self.home.stop.is_stopping() {
            return Err(words::not_now(lang));
        }
        let mut runs = self.runs();
        if runs.contains_key(&person) {
            return Err(words::still_answering(lang));
        }
        let Ok(place) = self.places.clone().try_acquire_owned() else {
            return Err(words::busy(lang));
        };
        if self.day().is_full(person, &zone_of(user), self.home.now()) {
            return Err(words::enough_for_today(lang));
        }
        let (draft, stop) = (self.next_draft.fetch_add(1, Ordering::Relaxed), CancellationToken::new());
        runs.insert(person, Run { draft, stop: stop.clone() });
        drop(runs);
        Ok(Ask { chat: self.clone(), person, lang, user: user.clone(), draft, stop, _place: place })
    }
}

#[cfg(test)]
mod tests {
    use blance_client::{Http, Program};
    use blance_common::{Clock as _, Env, Stop, TestClock};

    use super::reasons::tests::user;
    use super::*;
    use crate::server::Server;
    use crate::{Config, Times};

    /// A chat whose server and Telegram are never asked.
    fn chat(clock: &TestClock) -> Arc<Chat> {
        let settings = [
            ("BOT_SERVICE_TOKEN", "0123456789abcdef0123456789abcdef"),
            ("TG_BOT_TOKEN", "123456789:AAMockCustomerBotTokenForTestsOnly"),
        ];
        let config = Config::from_env(&Env::from_pairs(settings), Some("http://127.0.0.1:1")).unwrap();
        let config = config.with_telegram("http://127.0.0.1:1");
        let http = Http::builder(Program::Bot, "1.0.0").build().unwrap();
        let home = Home::new(Server::new(&http, &config), Arc::new(clock.clone()), Stop::new(), Times::default());
        let telegram = Telegram::new(&config.telegram, config.customer_token.unwrap(), Times::default(), Stop::new());
        Arc::new(Chat::new(Arc::new(home), telegram.unwrap()))
    }

    #[tokio::test]
    async fn a_person_has_one_answer_at_a_time_and_three_hundred_a_day() {
        let clock = TestClock::default();
        let chat = chat(&clock);
        let said = |chat: &Arc<Chat>| chat.seat(7, Lang::En, &user()).err();
        let first = chat.seat(7, Lang::En, &user()).ok().unwrap();
        assert_eq!(said(&chat), Some(words::still_answering(Lang::En)));
        chat.stop(7, Some(first.draft + 1));
        assert!(!first.stop.is_cancelled(), "an old draft");
        chat.stop(7, Some(first.draft));
        assert!(first.stop.is_cancelled());
        first.is_written();
        let second = chat.seat(7, Lang::En, &user()).ok().unwrap();
        drop(first);
        assert!(said(&chat).is_some(), "the end of the first does not free the place of the second");
        drop(second);
        for _ in 0..300 {
            assert_eq!(said(&chat), None);
            chat.count_today(7, &user());
        }
        for _ in 0..2 {
            assert_eq!(said(&chat), Some(words::enough_for_today(Lang::En)));
        }
        assert!(chat.seat(8, Lang::En, &user()).is_ok(), "others go on");
        clock.set(clock.now().plus(Duration::from_secs(24 * 3_600)));
        assert_eq!(said(&chat), None);
    }

    #[tokio::test]
    async fn at_most_64_answers_are_written_at_once() {
        let chat = chat(&TestClock::default());
        let asks: Vec<_> = (0..64).map(|person| chat.seat(person, Lang::En, &user()).ok().unwrap()).collect();
        assert_eq!(chat.seat(99, Lang::Id, &user()).err(), Some(words::busy(Lang::Id)));
        drop(asks);
        assert!(chat.seat(99, Lang::En, &user()).is_ok());
        chat.home.stop.now();
        assert_eq!(chat.seat(5, Lang::En, &user()).err(), Some(words::not_now(Lang::En)));
    }
}
